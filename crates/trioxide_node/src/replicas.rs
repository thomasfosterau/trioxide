//! Servers on several threads: copies of the program that share their listeners. `trioxide_ecma`'s
//! `replicas` and `trioxide_host`'s `tcp::shared` do the same for programs that aren't typed.
//!
//! The first copy runs as the program does without others. Once it listens it starts the rest, which
//! run the program again, write nothing before their first connection, and get theirs from the
//! listeners of the first. Connections that come before all copies are there wait for them, since
//! they would all stay with the first.

use std::{
    cell::{Cell, RefCell},
    io,
    net::TcpStream,
    sync::{
        Arc, Condvar, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{
    net::TcpListener,
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};

use crate::run;

/// Sets how many copies there are when the program starts, for one that can have them.
const THREADS_VARIABLE: &str = "TRIOXIDE_THREADS";

struct Replicas {
    /// How many there are, the first included.
    count: usize,
    module: fn(),
    have_started: AtomicBool,
}

static REPLICAS: OnceLock<Replicas> = OnceLock::new();

/// A port and a host to listen on, and how many listeners the copy already had there: port 0 is
/// another port each time.
type Key = (u16, Option<String>, usize);

/// Who gets connections, for each listener.
static LISTENERS: Mutex<Vec<(Key, Arc<Takers>)>> = Mutex::new(Vec::new());

thread_local! {
    static IS_SILENT: Cell<bool> = const { Cell::new(false) };
    /// What this copy listens on.
    static OWN: RefCell<Vec<Key>> = const { RefCell::new(Vec::new()) };
}

/// The copies that get connections, and whose turn it is among those with as many open.
#[derive(Default)]
struct Takers {
    all: Mutex<(Vec<Taker>, usize)>,
    /// Says that there is another one.
    joined: Condvar,
}

struct Taker {
    sender: UnboundedSender<(TcpStream, Load)>,
    open: Arc<AtomicUsize>,
}

/// Counts as an open connection until it is dropped.
pub(crate) struct Load(Arc<AtomicUsize>);

impl Drop for Load {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A copy's share of a listener, or a listener that nobody shares.
pub(crate) enum Listener {
    Own(TcpListener),
    Shared(UnboundedReceiver<(TcpStream, Load)>),
}

/// Runs a server on so many threads, or on one for each core if `threads` is 0. See [`run`].
pub fn run_replicas(threads: usize, module: fn()) {
    let wanted = std::env::var(THREADS_VARIABLE).ok();
    let wanted = wanted.and_then(|wanted| wanted.parse().ok());
    let count = match wanted.unwrap_or(threads) {
        // What the process may use of them, not what the machine has.
        0 => std::thread::available_parallelism().map_or(1, usize::from),
        count => count,
    };
    if count > 1 {
        let _ = REPLICAS.set(Replicas {
            count,
            module,
            have_started: AtomicBool::new(false),
        });
    }
    run(module);
}

pub(crate) fn is_silent() -> bool {
    IS_SILENT.get()
}

impl Takers {
    /// Waits until every copy is there, for at most a second: some may not listen on the same.
    fn complete(&self, count: usize) {
        let own = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        let is_missing = |own: &mut (Vec<Taker>, usize)| own.0.len() < count;
        let patience = Duration::from_secs(1);
        drop(self.joined.wait_timeout_while(own, patience, is_missing));
    }

    fn give(&self, connection: TcpStream) {
        let mut own = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        let (takers, turn) = &mut *own;
        let count = takers.len();
        *turn = turn.wrapping_add(1);
        let next = (0..count)
            .map(|index| (*turn + index) % count)
            .min_by_key(|index| takers[*index].open.load(Ordering::Relaxed));
        if let Some(taker) = next.map(|index| &takers[index]) {
            taker.open.fetch_add(1, Ordering::Relaxed);
            let load = Load(taker.open.clone());
            let _ = taker.sender.send((connection, load));
        }
    }

    fn join(&self) -> UnboundedReceiver<(TcpStream, Load)> {
        let (sender, receiver) = unbounded_channel();
        let open = Arc::default();
        let mut own = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        own.0.push(Taker { sender, open });
        self.joined.notify_one();
        receiver
    }
}

/// Listens with `bind`, or gets a share of the listener that another copy has there.
pub(crate) async fn listen(
    port: u16,
    host: Option<&str>,
    bind: impl Future<Output = io::Result<TcpListener>>,
) -> io::Result<Listener> {
    let Some(replicas) = REPLICAS.get() else {
        return bind.await.map(Listener::Own);
    };
    let key = OWN.with_borrow_mut(|own| {
        let is_same = |key: &&Key| key.0 == port && key.1.as_deref() == host;
        let index = own.iter().filter(is_same).count();
        let key = (port, host.map(str::to_owned), index);
        own.push(key.clone());
        key
    });
    let known = {
        let listeners = LISTENERS.lock().unwrap_or_else(PoisonError::into_inner);
        let mut listeners = listeners.iter();
        listeners.find(|it| it.0 == key).map(|it| it.1.clone())
    };
    if let Some(takers) = known {
        return Ok(Listener::Shared(takers.join()));
    }
    let listener = bind.await?.into_std()?;
    let takers = Arc::<Takers>::default();
    let share = takers.join();
    LISTENERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((key, takers.clone()));
    // On a thread of its own, so that a copy that is busy doesn't keep others waiting.
    spawn("accept", move || {
        takers.complete(replicas.count);
        accept(&listener, &takers);
    })?;
    if !replicas.have_started.swap(true, Ordering::SeqCst) {
        for _ in 1..replicas.count {
            spawn("server", || {
                IS_SILENT.set(true);
                run(replicas.module);
            })?;
        }
    }
    Ok(Listener::Shared(share))
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    // As much stack as main threads usually have.
    let thread = std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(8 << 20);
    thread.spawn(work).map(drop)
}

fn accept(listener: &std::net::TcpListener, takers: &Takers) {
    if listener.set_nonblocking(false).is_err() {
        return;
    }
    loop {
        match listener.accept() {
            Ok((connection, _)) => takers.give(connection),
            // Out of file descriptors, say: let connections finish.
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

impl Listener {
    /// The next connection, and what to keep for as long as it is open.
    pub(crate) async fn accept(&mut self) -> io::Result<(tokio::net::TcpStream, Option<Load>)> {
        match self {
            Self::Own(listener) => Ok((listener.accept().await?.0, None)),
            Self::Shared(receiver) => {
                let Some((connection, load)) = receiver.recv().await else {
                    // Never, as listeners stay.
                    return std::future::pending().await;
                };
                IS_SILENT.set(false);
                connection.set_nonblocking(true)?;
                Ok((tokio::net::TcpStream::from_std(connection)?, Some(load)))
            }
        }
    }
}

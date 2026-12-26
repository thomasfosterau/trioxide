//! Listeners that the copies of a program share (`serverThreads`). One thread accepts the
//! connections to an address, and gives each to the copy that has the fewest open.
//!
//! The system could do that itself (`SO_REUSEPORT`), but it goes by a hash of the client's address,
//! so with few connections some copies would have several and others none.
//!
//! Copies start when the first one listens. Connections that come before all are there wait, for a
//! moment, since they would all stay with the first.

use std::{
    cell::RefCell,
    collections::HashMap,
    io,
    net::SocketAddr,
    path::PathBuf,
    pin::pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    task::Poll,
    thread::JoinHandle,
    time::Duration,
};

use tokio::sync::{
    Notify,
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};

use trioxide_ecma as js;

use super::connection::{Connection, Listener, Place};

/// How long connections wait for copies that don't listen on the same.
const PATIENCE: Duration = Duration::from_secs(1);

/// What a program asked to listen on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Wanted {
    Address(SocketAddr, bool),
    Path(PathBuf),
}

/// An address, and how many other listeners the copy already had on the same one: port 0 is another
/// port each time.
type Key = (Wanted, usize);

/// The listeners of all copies.
static LISTENERS: Mutex<Option<HashMap<Key, Acceptor>>> = Mutex::new(None);

thread_local! {
    /// Those that this copy has a share of.
    static OWN: RefCell<Vec<Key>> = const { RefCell::new(Vec::new()) };
}

struct Acceptor {
    place: Arc<Place>,
    takers: Arc<Takers>,
    stop: Arc<Notify>,
    thread: JoinHandle<()>,
}

/// A connection between two threads, neither of whose event queues has it.
enum Passed {
    Tcp(std::net::TcpStream),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
}

/// The copies that get connections, and whose turn it is among those with as many open.
#[derive(Default)]
struct Takers {
    all: Mutex<(Vec<Taker>, usize)>,
    /// Says that there is another one.
    joined: Notify,
}

struct Taker {
    sender: UnboundedSender<(Passed, Load)>,
    open: Arc<AtomicUsize>,
}

/// Counts as an open connection until it is dropped.
pub(super) struct Load(Arc<AtomicUsize>);

impl Drop for Load {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A copy's share of a listener.
pub(super) struct Share {
    key: Key,
    open: Arc<AtomicUsize>,
    receiver: RefCell<UnboundedReceiver<(Passed, Load)>>,
}

/// What a mutex guards. A panic ends the program.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Takers {
    /// Waits until every copy is there.
    async fn complete(&self) {
        let all = async {
            while lock(&self.all).0.len() < js::replica_count() {
                self.joined.notified().await;
            }
        };
        let _ = tokio::time::timeout(PATIENCE, all).await;
    }

    fn give(&self, connection: Passed) {
        let mut own = lock(&self.all);
        let (takers, turn) = &mut *own;
        let count = takers.len();
        *turn = turn.wrapping_add(1);
        let next = (0..count)
            .map(|index| (*turn + index) % count)
            .min_by_key(|index| takers[*index].open.load(Ordering::Relaxed));
        // Without a taker the listener is about to go.
        if let Some(taker) = next.map(|index| &takers[index]) {
            taker.open.fetch_add(1, Ordering::Relaxed);
            let load = Load(taker.open.clone());
            let _ = taker.sender.send((connection, load));
        }
    }
}

impl Passed {
    fn of(connection: Connection) -> io::Result<Option<Self>> {
        Ok(match connection {
            Connection::Tcp(own) => Some(Self::Tcp(own.into_std()?)),
            #[cfg(unix)]
            Connection::Unix(own) => Some(Self::Unix(own.into_std()?)),
            _ => None,
        })
    }

    fn open(self) -> io::Result<Connection> {
        match self {
            Self::Tcp(own) => tokio::net::TcpStream::from_std(own).map(Connection::Tcp),
            #[cfg(unix)]
            Self::Unix(own) => tokio::net::UnixStream::from_std(own).map(Connection::Unix),
        }
    }
}

/// Runs on a thread of its own, so that a copy that is busy doesn't keep others waiting.
fn accept(runtime: &tokio::runtime::Runtime, listener: &Listener, takers: &Takers, stop: &Notify) {
    let accepting = async {
        takers.complete().await;
        loop {
            match listener.accept().await {
                Ok((connection, _)) => {
                    if let Ok(Some(connection)) = Passed::of(connection) {
                        takers.give(connection);
                    }
                }
                // Out of file descriptors, say: let connections finish.
                Err(_) => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        }
    };
    runtime.block_on(async {
        let mut accepting = pin!(accepting);
        let mut stopped = pin!(stop.notified());
        std::future::poll_fn(|context| match stopped.as_mut().poll(context) {
            Poll::Ready(()) => Poll::Ready(()),
            Poll::Pending => accepting.as_mut().poll(context),
        })
        .await;
    });
}

impl Acceptor {
    /// `bind` runs where the runtime is that the listener will wait in.
    fn start(bind: impl FnOnce() -> io::Result<(Listener, Place)>) -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (listener, place) = {
            let _guard = runtime.enter();
            bind()?
        };
        let takers = Arc::<Takers>::default();
        let stop = Arc::<Notify>::default();
        let (own_takers, own_stop) = (takers.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("accept".into())
            .spawn(move || accept(&runtime, &listener, &own_takers, &own_stop))?;
        Ok(Self {
            place: Arc::new(place),
            takers,
            stop,
            thread,
        })
    }
}

/// Listens together with the other copies: only the first of them binds the address.
pub(super) fn listen(
    wanted: &Wanted,
    bind: impl FnOnce() -> io::Result<(Listener, Place)>,
) -> io::Result<(Listener, Arc<Place>)> {
    let key = OWN.with_borrow(|own| {
        let mut keys = (0..).map(|index| (wanted.clone(), index));
        keys.find(|key| !own.contains(key))
            .expect("there are few listeners")
    });
    let mut listeners = lock(&LISTENERS);
    let listeners = listeners.get_or_insert_default();
    if !listeners.contains_key(&key) {
        listeners.insert(key.clone(), Acceptor::start(bind)?);
    }
    let acceptor = &listeners[&key];
    let (sender, receiver) = unbounded_channel();
    let open = Arc::<AtomicUsize>::default();
    lock(&acceptor.takers.all).0.push(Taker {
        sender,
        open: open.clone(),
    });
    acceptor.takers.joined.notify_one();
    OWN.with_borrow_mut(|own| own.push(key.clone()));
    let share = Share {
        key,
        open,
        receiver: RefCell::new(receiver),
    };
    Ok((Listener::Shared(share), acceptor.place.clone()))
}

impl Share {
    pub(super) async fn accept(&self) -> io::Result<(Connection, Option<Load>)> {
        let next =
            std::future::poll_fn(|context| self.receiver.borrow_mut().poll_recv(context)).await;
        let Some((connection, load)) = next else {
            // Never, as the listener has the sender for as long as this share is there.
            return std::future::pending().await;
        };
        Ok((connection.open()?, Some(load)))
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        let _ = OWN.try_with(|own| own.borrow_mut().retain(|key| *key != self.key));
        let mut listeners = lock(&LISTENERS);
        let Some(listeners) = listeners.as_mut() else {
            return;
        };
        let Some(acceptor) = listeners.get(&self.key) else {
            return;
        };
        let is_last = {
            let mut takers = lock(&acceptor.takers.all);
            takers.0.retain(|it| !Arc::ptr_eq(&it.open, &self.open));
            takers.0.is_empty()
        };
        if is_last {
            // The address is free again before this returns.
            if let Some(acceptor) = listeners.remove(&self.key) {
                acceptor.stop.notify_one();
                let _ = acceptor.thread.join();
            }
            return;
        }
        // What this copy didn't get to goes to the others.
        while let Ok((connection, _)) = self.receiver.get_mut().try_recv() {
            acceptor.takers.give(connection);
        }
    }
}

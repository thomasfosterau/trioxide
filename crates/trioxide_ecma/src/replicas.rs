//! Servers that use several cores: copies of the program, each on a thread of its own, with objects,
//! a realm and an event loop of its own.
//!
//! The copies start once the program listens for connections, so one that never does has no others.
//! Each runs the whole program again, and shares the addresses that the others listen on
//! (`trioxide_host`'s `tcp`). Until its first connection a copy only repeats what the program did
//! already, so it writes nothing until then.

use std::{
    cell::Cell,
    io,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering},
    },
};

use crate::{Coroutine, StatementCompletion, Value, host, parallel, thread};

/// Sets how many copies there are when the program starts, for one that can have them.
const THREADS_VARIABLE: &str = "TRIOXIDE_THREADS";

struct Replicas {
    /// How many there are, the program that started first included.
    count: usize,
    /// Starts another one.
    start: Box<dyn Fn() -> io::Result<()> + Send + Sync>,
    has_started: AtomicBool,
    /// How many still run.
    running: AtomicUsize,
    /// What the process ends with, once they have ended.
    code: AtomicI32,
}

static REPLICAS: OnceLock<Replicas> = OnceLock::new();

/// Whether a signal asked the program to end, which each copy then does by itself.
static IS_ENDING: AtomicBool = AtomicBool::new(false);

thread_local! {
    static IS_SILENT: Cell<bool> = const { Cell::new(false) };
    static LEAVE: Cell<Option<fn()>> = const { Cell::new(None) };
}

/// Runs a server on so many threads, or on one for each core if `threads` is 0. See
/// [`run`](crate::run).
pub fn allow_replicas<F>(
    threads: usize,
    program: impl Fn(Coroutine) -> F + Copy + Send + Sync + 'static,
) where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    let wanted = std::env::var(THREADS_VARIABLE).ok();
    let wanted = wanted.and_then(|wanted| wanted.parse().ok());
    let count = match wanted.unwrap_or(threads) {
        // What the process may use of them, not what the machine has.
        0 => std::thread::available_parallelism().map_or(1, usize::from),
        count => count,
    };
    if count < 2 {
        return;
    }
    let start = move || {
        host::spawn::<()>(move || {
            IS_SILENT.set(true);
            host::finish(host::run_to_end(program))
        })
        .map(drop)
    };
    let _ = REPLICAS.set(Replicas {
        count,
        start: Box::new(start),
        has_started: AtomicBool::new(false),
        running: AtomicUsize::new(1),
        code: AtomicI32::new(0),
    });
}

/// Whether there are, or can be, copies of the program that this thread runs. A worker is no part
/// of that.
pub fn has_replicas() -> bool {
    REPLICAS.get().is_some() && thread::with_owner(|_| ()).is_none()
}

/// How many copies there are to be, this one included.
pub fn replica_count() -> usize {
    REPLICAS.get().map_or(1, |replicas| replicas.count)
}

/// Starts the other copies, unless they run already. `leave` has this thread get no more
/// connections, for when it ends before others do.
pub fn start_replicas(leave: fn()) {
    let Some(replicas) = REPLICAS.get().filter(|_| has_replicas()) else {
        return;
    };
    LEAVE.set(Some(leave));
    if replicas.has_started.swap(true, Ordering::SeqCst) {
        return;
    }
    // The copies use the cores already.
    parallel::use_one_thread();
    // Once the code has run that is running now, which may be the program's top level.
    host::queue_background_event(|| {
        for _ in 1..replicas.count {
            replicas.running.fetch_add(1, Ordering::SeqCst);
            if let Err(error) = (replicas.start)() {
                replicas.running.fetch_sub(1, Ordering::SeqCst);
                host::write_error(&format!(
                    "Warning: the system can't start another thread for the server: {error}"
                ));
                break;
            }
        }
        Ok(Value::Undefined)
    });
}

/// Lets a copy write from now on, as it got a connection.
pub fn hear_replica() {
    IS_SILENT.set(false);
}

pub(crate) fn is_silent() -> bool {
    IS_SILENT.get()
}

/// Has `process.exit` only end the copy that calls it, since all of them were asked to end.
pub fn end_replicas() {
    IS_ENDING.store(true, Ordering::SeqCst);
}

pub(crate) fn is_ending() -> bool {
    IS_ENDING.load(Ordering::SeqCst)
}

/// Notes that the copy on this thread has ended. Returns the exit code if it was the last one.
pub(crate) fn leave(code: i32) -> Option<i32> {
    let Some(replicas) = REPLICAS.get().filter(|_| has_replicas()) else {
        return Some(code);
    };
    if let Some(leave) = LEAVE.take() {
        leave();
    }
    if code != 0 {
        replicas.code.store(code, Ordering::SeqCst);
    }
    let is_last = replicas.running.fetch_sub(1, Ordering::SeqCst) == 1;
    is_last.then(|| replicas.code.load(Ordering::SeqCst))
}

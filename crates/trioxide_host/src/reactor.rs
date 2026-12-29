//! Tokio, as the event loop's source of events, for the modules that wait for the system.
//!
//! The program, its event loop and Tokio share one thread: when the event loop has nothing to do
//! it lets Tokio run until something happened. What happened is an event of the event loop's, so
//! the program's code never runs inside Tokio.

use std::{
    cell::{Cell, OnceCell},
    future::poll_fn,
    rc::Rc,
    task::{Poll, Waker},
    time::Duration,
};

use tokio::{
    runtime::Runtime,
    task::{LocalSet, yield_now},
};
use trioxide_ecma::{self as js, Value};

/// How many threads block for the program at once, as in Node.
#[cfg(any(feature = "codec", feature = "crypto", feature = "dns", feature = "fs"))]
const THREADS: usize = 4;

pub(crate) struct Reactor {
    pub runtime: Runtime,
    tasks: LocalSet,
    /// Number of unfinished tasks spawned onto `tasks`.
    local_tasks: Cell<usize>,
    /// Wakes the event loop's wait.
    waiter: Cell<Option<Waker>>,
    /// Operations that will call back.
    pub pending: Cell<usize>,
    /// Whether anything else keeps the program running.
    pub has_handles: Cell<fn() -> bool>,
}

/// Decrements `Reactor::local_tasks` when a spawned local task completes or is aborted.
struct TaskGuard;

impl Drop for TaskGuard {
    fn drop(&mut self) {
        let _ = REACTOR.try_with(|own| {
            if let Some(reactor) = own.get() {
                reactor.local_tasks.update(|count| count.saturating_sub(1));
            }
        });
    }
}

thread_local! {
    static REACTOR: OnceCell<Rc<Reactor>> = const { OnceCell::new() };
}

pub(crate) fn reactor() -> Rc<Reactor> {
    REACTOR.with(|own| {
        own.get_or_init(|| {
            let mut builder = tokio::runtime::Builder::new_current_thread();
            #[cfg(any(feature = "codec", feature = "crypto", feature = "dns", feature = "fs"))]
            builder.max_blocking_threads(THREADS);
            let runtime = builder
                .enable_all()
                .build()
                .expect("the system has an event queue");
            let reactor = Rc::new(Reactor {
                runtime,
                tasks: LocalSet::new(),
                local_tasks: Cell::new(0),
                waiter: Cell::default(),
                pending: Cell::new(0),
                has_handles: Cell::new(|| false),
            });
            js::set_event_source(reactor.clone());
            reactor
        })
        .clone()
    })
}

impl Reactor {
    /// Spawns a local future on the reactor's [`LocalSet`] while tracking its lifetime so idle
    /// zero-timeout polls can skip entering Tokio.
    pub(crate) fn spawn<F: Future<Output = ()> + 'static>(
        &self,
        future: F,
    ) -> tokio::task::JoinHandle<()> {
        self.local_tasks.update(|count| count + 1);
        // Construct the guard outside `async move` so aborting before the first poll still runs
        // `TaskGuard::drop`.
        let guard = TaskGuard;
        self.tasks.spawn_local(async move {
            let _guard = guard;
            future.await;
        })
    }

    /// Runs one yield cycle on the local task set to drop aborted tasks and their resources.
    pub(crate) fn yield_once(&self) {
        self.runtime.block_on(self.tasks.run_until(yield_now()));
    }
}

impl js::EventSource for Reactor {
    fn is_active(&self) -> bool {
        self.pending.get() > 0 || self.has_handles.get()()
    }

    fn wait(&self, timeout: Option<Duration>) {
        if timeout == Some(Duration::ZERO) && self.pending.get() == 0 && self.local_tasks.get() == 0
        {
            return;
        }
        self.runtime.block_on(self.tasks.run_until(async {
            match timeout {
                Some(Duration::ZERO) => {
                    // Once to look at the system and once to run the tasks that wait for it.
                    yield_now().await;
                    yield_now().await;
                }
                Some(timeout) => {
                    let event = poll_fn(|context| {
                        // Before looking for events, so that none can come from another thread in
                        // between.
                        js::set_waker(context.waker());
                        if js::has_events() {
                            return Poll::Ready(());
                        }
                        self.waiter.set(Some(context.waker().clone()));
                        Poll::Pending
                    });
                    let _ = tokio::time::timeout(timeout, event).await;
                }
                None => {
                    let event = poll_fn(|context| {
                        // Before looking for events, so that none can come from another thread in
                        // between.
                        js::set_waker(context.waker());
                        if js::has_events() {
                            return Poll::Ready(());
                        }
                        self.waiter.set(Some(context.waker().clone()));
                        Poll::Pending
                    });
                    event.await;
                }
            }
        }));
    }
}

/// Does what takes long on another thread. `finish` gets what comes of it in an event, in the
/// async context of now. `kind` is what `async_hooks` calls it.
#[cfg(any(feature = "codec", feature = "crypto", feature = "dns", feature = "fs"))]
pub(crate) fn perform<T: Send + 'static>(
    kind: &str,
    work: impl FnOnce() -> T + Send + 'static,
    finish: impl FnOnce(T) -> js::Completion + 'static,
) {
    let outcome = Rc::new(Cell::new(None));
    let filled = outcome.clone();
    let task = js::bind_task(kind, move || match outcome.take() {
        Some(outcome) => finish(outcome),
        None => Ok(Value::Undefined),
    });
    if cfg!(target_family = "wasm") {
        // There are no threads.
        js::queue_event(move || {
            filled.set(Some(work()));
            task()
        });
        return;
    }
    let reactor = reactor();
    reactor.pending.update(|count| count + 1);
    let working = reactor.runtime.spawn_blocking(work);
    reactor.spawn(async move {
        let outcome = working.await;
        let reactor = self::reactor();
        reactor.pending.update(|count| count - 1);
        // It only fails if the work panics, which ends the program.
        if let Ok(outcome) = outcome {
            filled.set(Some(outcome));
            reactor.queue(task);
        }
    });
}

impl Reactor {
    /// Queues a call of one of the program's functions.
    pub fn emit(&self, callback: &Value, arguments: impl FnOnce() -> Vec<Value> + 'static) {
        let callback = callback.clone();
        self.queue(move || js::call(&callback, &Value::Undefined, &arguments()));
    }

    /// Queues an event, and ends the wait for one.
    pub fn queue(&self, task: impl FnOnce() -> js::Completion + 'static) {
        js::queue_event(task);
        if let Some(waiter) = self.waiter.take() {
            waiter.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use trioxide_ecma::EventSource as _;

    use super::reactor;

    #[test]
    fn reactor_wait_zero_timeout_skips_when_no_tasks_and_tracks_spawned_tasks() {
        let reactor = reactor();
        let before = reactor.local_tasks.get();
        // Returns cleanly without spawning or blocking when idle.
        reactor.wait(Some(Duration::ZERO));
        assert_eq!(reactor.local_tasks.get(), before);

        let ran = Rc::new(Cell::new(false));
        let ran_flag = Rc::clone(&ran);
        let _handle = reactor.spawn(async move {
            ran_flag.set(true);
        });
        assert_eq!(reactor.local_tasks.get(), before + 1);
        reactor.wait(Some(Duration::ZERO));
        assert!(ran.get());
        assert_eq!(reactor.local_tasks.get(), before);

        // Aborting a pending spawned task decrements local_tasks via TaskGuard drop.
        let aborted = reactor.spawn(std::future::pending::<()>());
        assert_eq!(reactor.local_tasks.get(), before + 1);
        aborted.abort();
        reactor.wait(Some(Duration::ZERO));
        assert_eq!(reactor.local_tasks.get(), before);
    }
}

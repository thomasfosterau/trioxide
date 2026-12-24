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
#[cfg(feature = "fs")]
const THREADS: usize = 4;

pub(crate) struct Reactor {
    pub runtime: Runtime,
    pub tasks: LocalSet,
    /// Wakes the event loop's wait.
    waiter: Cell<Option<Waker>>,
    /// Operations that will call back.
    pub pending: Cell<usize>,
    /// Whether anything else keeps the program running.
    pub has_handles: Cell<fn() -> bool>,
}

thread_local! {
    static REACTOR: OnceCell<Rc<Reactor>> = const { OnceCell::new() };
}

pub(crate) fn reactor() -> Rc<Reactor> {
    REACTOR.with(|own| {
        own.get_or_init(|| {
            let mut builder = tokio::runtime::Builder::new_current_thread();
            #[cfg(feature = "fs")]
            builder.max_blocking_threads(THREADS);
            let runtime = builder
                .enable_all()
                .build()
                .expect("the system has an event queue");
            let reactor = Rc::new(Reactor {
                runtime,
                tasks: LocalSet::new(),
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

impl js::EventSource for Reactor {
    fn is_active(&self) -> bool {
        self.pending.get() > 0 || self.has_handles.get()()
    }

    fn wait(&self, timeout: Option<Duration>) {
        let event = poll_fn(|context| {
            if js::has_events() {
                return Poll::Ready(());
            }
            self.waiter.set(Some(context.waker().clone()));
            Poll::Pending
        });
        self.runtime.block_on(self.tasks.run_until(async {
            match timeout {
                Some(Duration::ZERO) => {
                    // Once to look at the system and once to run the tasks that wait for it.
                    yield_now().await;
                    yield_now().await;
                }
                Some(timeout) => {
                    let _ = tokio::time::timeout(timeout, event).await;
                }
                None => event.await,
            }
        }));
    }
}

impl Reactor {
    /// Queues a call of one of the program's functions.
    pub fn emit(&self, callback: &Value, arguments: impl FnOnce() -> Vec<Value> + 'static) {
        let callback = callback.clone();
        js::queue_event(move || js::call(&callback, &Value::Undefined, &arguments()));
        if let Some(waiter) = self.waiter.take() {
            waiter.wake();
        }
    }
}

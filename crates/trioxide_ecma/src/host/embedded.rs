//! Programs that run inside another one, whose event loop calls them: a WebAssembly module in a
//! JavaScript engine, say. Nothing here waits. Whenever the embedder has something to tell the
//! program it does so in [`enter`], or calls [`run_timer`]. These return once the program has
//! nothing left to do for now.

use std::{
    cell::{Cell, OnceCell},
    future::Future,
    rc::Rc,
};

use super::{
    LOOP, START, call_of, elapsed, flush, has_events, run_microtasks, run_task, run_waiting_tasks,
};
use crate::{Completion, Coroutine, StatementCompletion, Value};

/// What runs a program and does what the operating system does for others.
pub trait Embedder {
    /// Writes what the program writes to its standard output, or to that for errors.
    fn write(&self, is_error: bool, text: &[u8]);
    /// Hears of an error that nothing caught. The program goes on.
    fn report(&self, error: &Value);
    /// Calls [`run_timer`] with this id after so many milliseconds.
    fn set_timer(&self, id: u64, delay: u64);
    /// Doesn't, after all.
    fn clear_timer(&self, id: u64);
    /// A random number from 0 to 1, which `Math.random` starts from.
    fn random(&self) -> f64;
}

thread_local! {
    static EMBEDDER: OnceCell<Rc<dyn Embedder>> = const { OnceCell::new() };
    /// Whether the program is running, so that the embedder is something it called.
    static IS_RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// Does something with the embedder, if there is one.
pub(crate) fn embedded<T>(action: impl FnOnce(&dyn Embedder) -> T) -> Option<T> {
    let embedder = EMBEDDER.with(|own| own.get().cloned());
    embedder.map(|embedder| action(&*embedder))
}

/// Starts a program: evaluates its modules, up to where they wait for something. Returns the
/// promise for the end of that.
pub fn embed<F>(
    embedder: Rc<dyn Embedder>,
    program: impl FnOnce(Coroutine) -> F + 'static,
) -> Completion
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    assert!(
        EMBEDDER.with(|own| own.set(embedder)).is_ok(),
        "only one program runs in a module"
    );
    START.with(|_| ());
    crate::heap::set_stack_start();
    enter(|| crate::async_function_start(program))
}

/// Does something in the program, and then what waits for that. Where the program itself called
/// the embedder, what waits has to go on doing so.
pub fn enter<T>(action: impl FnOnce() -> T) -> T {
    if IS_RUNNING.replace(true) {
        return action();
    }
    LOOP.with(|own| own.now.set(elapsed()));
    let result = action();
    settle();
    IS_RUNNING.set(false);
    result
}

/// Runs a timer that is due.
pub fn run_timer(id: u64) {
    enter(|| {
        let timer = LOOP.with(|own| own.timers.borrow_mut().take(id));
        if let Some(timer) = timer {
            run_task(call_of(timer));
        }
    });
}

/// Runs everything that waits, except for timers.
fn settle() {
    run_microtasks();
    while has_events()
        || LOOP.with(|own| !own.immediates.borrow().is_empty() || !own.closing.borrow().is_empty())
    {
        run_waiting_tasks();
    }
    flush();
}

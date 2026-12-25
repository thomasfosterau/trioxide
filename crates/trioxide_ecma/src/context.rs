//! The async context: what `AsyncLocalStorage` keeps for everything that some code causes.
//!
//! As in V8, it is one value that nothing changes in place. A function that will be called later
//! is bound to the one that is current when it is given (`AsyncContext.Snapshot` in the TC39
//! proposal). Jobs and the event loop's tasks start with none, so a function given while there is
//! none needs nothing.

use std::cell::RefCell;

use crate::{Value, call, function::closure};

thread_local! {
    static CURRENT: RefCell<Value> = const { RefCell::new(Value::Undefined) };
    /// The context that the last function of [`bind_async_context`] threw in, if it had one.
    static THREW_IN: RefCell<Value> = const { RefCell::new(Value::Undefined) };
}

/// The current context, or `undefined`.
pub fn async_context() -> Value {
    CURRENT.with_borrow(Clone::clone)
}

/// Makes another context the current one, and returns the one before.
pub fn set_async_context(context: Value) -> Value {
    CURRENT.replace(context)
}

/// Leaves whatever context a job or task ended in.
#[inline]
pub(crate) fn clear() {
    if has_context() {
        drop(set_async_context(Value::Undefined));
    }
}

/// Goes back to a context that code was in before.
#[inline]
pub(crate) fn restore(context: Value) {
    if has_context() || !context.is_undefined() {
        drop(set_async_context(context));
    }
}

/// Goes back to the context that an error nothing caught comes from.
pub(crate) fn enter_thrower() {
    let context = THREW_IN.take();
    if !context.is_undefined() {
        drop(set_async_context(context));
    }
}

#[inline]
fn has_context() -> bool {
    CURRENT.with_borrow(|context| !context.is_undefined())
}

/// Forgets where an error came from that something did catch.
#[inline]
pub(crate) fn forget_thrower() {
    drop(THREW_IN.take());
}

/// Runs code in a context.
pub(crate) fn run_in<T>(context: Value, run: impl FnOnce() -> T) -> T {
    let before = set_async_context(context);
    let result = run();
    drop(set_async_context(before));
    result
}

/// A function that calls `function` in the current context.
#[must_use]
pub fn bind_async_context(function: Value) -> Value {
    if !has_context() || function.as_callable().is_none() {
        return function;
    }
    let context = async_context();
    closure(0, move |it| {
        run_in(context.clone(), || {
            let result = call(&function, it.this, it.arguments);
            if result.is_err() {
                THREW_IN.set(async_context());
            }
            result
        })
    })
    .into()
}

/// [`bind_async_context`] for the runtime's own continuations: `None` if there is no context to
/// bind to.
pub(crate) fn runner() -> Option<impl Fn(&dyn Fn())> {
    has_context().then(|| {
        let context = async_context();
        move |run: &dyn Fn()| run_in(context.clone(), run)
    })
}

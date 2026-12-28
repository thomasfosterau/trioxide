//! The async context: what `AsyncLocalStorage` keeps for everything that some code causes.
//!
//! As in V8, it is one value that nothing changes in place. A function that will be called later
//! is bound to the one that is current when it is given (`AsyncContext.Snapshot` in the TC39
//! proposal). Jobs and the event loop's tasks start with none, so a function given while there is
//! none needs nothing.

use std::cell::{Cell, RefCell};

use crate::{Completion, Value, call, function::closure};

thread_local! {
    static CURRENT: RefCell<Value> = const { RefCell::new(Value::Undefined) };
    static HAS_CONTEXT: Cell<bool> = const { Cell::new(false) };
    /// The context that the last function of [`bind_async_context`] threw in, if it had one.
    static THREW_IN: RefCell<Value> = const { RefCell::new(Value::Undefined) };
    static HAS_THROWER: Cell<bool> = const { Cell::new(false) };
    /// Whether code ever changed the context for what comes after it, and not just for a call.
    static WAS_ENTERED: Cell<bool> = const { Cell::new(false) };
}

/// The current context, or `undefined`.
pub fn async_context() -> Value {
    if !has_context() {
        return Value::Undefined;
    }
    CURRENT.with_borrow(Clone::clone)
}

/// Makes another context the current one, and returns the one before.
pub fn set_async_context(context: Value) -> Value {
    HAS_CONTEXT.set(!context.is_undefined());
    CURRENT.replace(context)
}

/// The same for the code that comes after what asked for it, as `AsyncLocalStorage.enterWith` does.
pub fn enter_async_context(context: Value) -> Value {
    WAS_ENTERED.set(true);
    set_async_context(context)
}

/// Whether all code so far left the context as it was when it started.
#[inline]
pub(crate) fn is_scoped() -> bool {
    !WAS_ENTERED.get()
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
    if !HAS_THROWER.replace(false) {
        return;
    }
    let context = THREW_IN.take();
    if !context.is_undefined() {
        drop(set_async_context(context));
    }
}

#[inline]
pub(crate) fn has_context() -> bool {
    HAS_CONTEXT.get()
}

/// Forgets where an error came from that something did catch.
#[inline]
pub(crate) fn forget_thrower() {
    if HAS_THROWER.replace(false) {
        drop(THREW_IN.take());
    }
}

/// Runs code in a context.
#[inline]
pub(crate) fn run_in<T>(context: Value, run: impl FnOnce() -> T) -> T {
    if context.is_undefined() && !has_context() {
        // Whatever it leaves behind is gone too.
        let result = run();
        clear();
        return result;
    }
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
        call_in(&context, &function, it.this, it.arguments)
    })
    .into()
}

/// Calls a function in a context, which an error that nothing catches is then from.
#[inline]
pub(crate) fn call_in(
    context: &Value,
    function: &Value,
    this: &Value,
    arguments: &[Value],
) -> Completion {
    within(context, || call(function, this, arguments))
}

/// The same for any code of the program.
pub(crate) fn within(context: &Value, run: impl FnOnce() -> Completion) -> Completion {
    if context.is_undefined() {
        return run();
    }
    run_in(context.clone(), || {
        let result = run();
        if result.is_err() {
            let current = async_context();
            HAS_THROWER.set(!current.is_undefined());
            THREW_IN.set(current);
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error;

    #[test]
    fn context_and_thrower_flags_track_state() {
        clear();
        forget_thrower();
        assert!(!has_context());
        assert!(async_context().is_undefined());

        let before = set_async_context(Value::from(42));
        assert!(before.is_undefined());
        assert!(has_context());
        assert!(crate::is_strictly_equal(&async_context(), 42.0));

        clear();
        assert!(!has_context());
        assert!(async_context().is_undefined());

        let result = within(&Value::from(7), || Err(error::type_error("boom")));
        assert!(result.is_err());
        assert!(!has_context());
        assert!(HAS_THROWER.get());
        enter_thrower();
        assert!(!HAS_THROWER.get());
        assert!(crate::is_strictly_equal(&async_context(), 7.0));

        clear();
        assert!(!has_context());
    }
}

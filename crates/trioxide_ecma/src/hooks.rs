//! What tells `node:async_hooks` of asynchronous operations: when each begins, before and after
//! what it calls, and when it is over.
//!
//! Only programs that name a function of that module which needs this install a hook
//! ([`set_async_hook`]). For others it's one check of a flag for each operation.

use std::cell::{Cell, RefCell};

use crate::{Object, Value, bind_async_context, call, function::closure, promise};

thread_local! {
    static IS_TOLD: Cell<bool> = const { Cell::new(false) };
    static HEARS_PROMISES: Cell<bool> = const { Cell::new(false) };
    /// `hook(event, …)`
    static HOOK: RefCell<Value> = const { RefCell::new(Value::Undefined) };
    /// Operations that nothing can continue any more
    static DROPPED: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
}

/// Whether there is a hook.
#[inline]
pub(crate) fn is_told() -> bool {
    IS_TOLD.get()
}

/// Calls `hook` with the name of each event of an operation, or stops that if it is `undefined`:
///
/// - `init`, a type and the operation's object or `undefined`; it returns what stands for the
///   operation in the other events;
/// - `before`, `after` and `destroy`, with that;
/// - `thrown` instead of `after`, once the program handled an uncaught error;
/// - `promiseInit`, a promise and the one it was derived from or `undefined`;
/// - `promiseBefore`, `promiseAfter` and `promiseSettled`, with the promise.
pub fn set_async_hook(hook: Value) {
    IS_TOLD.set(hook.as_callable().is_some());
    HOOK.set(hook);
}

/// Whether the hook gets the events of promises, which are many.
pub fn set_hears_promises(hears: bool) {
    HEARS_PROMISES.set(hears);
}

fn tell(event: &str, rest: &[Value]) -> Value {
    let hook = HOOK.with_borrow(Clone::clone);
    let mut arguments = vec![Value::from(event)];
    arguments.extend_from_slice(rest);
    // It catches what the program's own hooks throw.
    call(&hook, &Value::Undefined, &arguments).unwrap_or_default()
}

/// An operation that the hook knows of.
struct Operation {
    known: Value,
    is_over: Cell<bool>,
}

impl Operation {
    fn end(&self) {
        if !self.is_over.replace(true) {
            end_operation(self.known.clone());
        }
    }
}

/// Tells of an operation's end in this turn of the event loop, given what `init` returned.
pub fn end_operation(known: Value) {
    // The program may end, and its variables with it.
    let _ = DROPPED.try_with(|dropped| dropped.borrow_mut().push(known));
}

impl Drop for Operation {
    fn drop(&mut self) {
        self.end();
    }
}

/// Tells of the operations that ended since the last time.
pub(crate) fn tell_ended() {
    if !IS_TOLD.get() {
        return;
    }
    for known in DROPPED.take() {
        tell("destroy", &[known]);
    }
}

/// Tells that what ran is over, as the program handled an error that nothing caught.
pub(crate) fn tell_thrown() {
    if IS_TOLD.get() {
        tell("thrown", &[]);
    }
}

/// `function` as what continues an operation of a type, which is over after the first call if it
/// happens `once`.
#[must_use]
pub(crate) fn bind_operation(function: Value, kind: &str, once: bool, resource: Value) -> Value {
    if !IS_TOLD.get() || function.as_callable().is_none() {
        return function;
    }
    let operation = Operation {
        known: tell("init", &[kind.into(), resource]),
        is_over: Cell::new(false),
    };
    closure(0, move |it| {
        tell("before", std::slice::from_ref(&operation.known));
        let result = call(&function, it.this, it.arguments);
        // After an error `tell_thrown` does this.
        if result.is_ok() {
            tell("after", std::slice::from_ref(&operation.known));
        }
        if once {
            operation.end();
        }
        result
    })
    .into()
}

/// [`bind_operation`] in the current async context.
#[must_use]
pub fn bind_async_operation(function: Value, kind: &str, once: bool) -> Value {
    bind_operation(bind_async_context(function), kind, once, Value::Undefined)
}

#[inline]
pub(crate) fn hears_promises() -> bool {
    HEARS_PROMISES.get()
}

/// Tells of a promise that was just made, from `parent` if that is one.
#[inline]
pub(crate) fn tell_new_promise(promise: &Object, parent: Option<&Object>) {
    if hears_promises() {
        let parent = parent.map_or(Value::Undefined, Value::from);
        tell("promiseInit", &[promise.into(), parent]);
    }
}

#[inline]
pub(crate) fn tell_settled(promise: &Object) {
    if hears_promises() {
        tell("promiseSettled", &[promise.into()]);
    }
}

/// Runs what continues a promise.
#[inline]
pub(crate) fn within_promise(promise: Option<&Value>, run: impl FnOnce()) {
    match promise {
        Some(promise) if hears_promises() && promise::is_promise(promise) => {
            tell("promiseBefore", std::slice::from_ref(promise));
            run();
            tell("promiseAfter", std::slice::from_ref(promise));
        }
        _ => run(),
    }
}

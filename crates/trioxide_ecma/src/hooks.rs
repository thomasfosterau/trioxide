//! What tells `node:async_hooks` of asynchronous operations: when each begins, before and after
//! what it calls, and when it is over.
//!
//! Only programs that name a function of that module which needs this have hooks
//! ([`set_async_hooks`]). For others it's one check of a flag for each operation.

use std::cell::{Cell, RefCell};

use crate::{Object, Value, bind_async_context, call, function::closure, promise};

/// An asynchronous operation, as `node:async_hooks` knows it.
#[derive(Debug, Clone, Default)]
pub struct AsyncOperation {
    /// Its own id.
    pub id: f64,
    /// That of the operation that caused it.
    pub trigger: f64,
    /// The object that stands for it.
    pub resource: Value,
}

/// What hears of operations.
pub trait AsyncHooks {
    /// One of a type began. `resource` is `undefined` if it has no object.
    fn init(&self, kind: &str, resource: Value) -> AsyncOperation;
    /// One calls something.
    fn before(&self, operation: &AsyncOperation);
    /// What it called returned.
    fn after(&self, operation: &AsyncOperation);
    /// The one with this id is over.
    fn destroy(&self, id: f64);
    /// This is instead of [`after`](Self::after), once the program handled an uncaught error.
    fn thrown(&self);
    /// A promise was made, from `parent` if that is one.
    fn promise_init(&self, promise: &Object, parent: Option<&Object>);
    /// What continues a promise runs.
    fn promise_before(&self, promise: &Value);
    /// What continues a promise returned.
    fn promise_after(&self, promise: &Value);
    /// A promise was resolved or rejected.
    fn promise_settled(&self, promise: &Object);
}

thread_local! {
    static HOOKS: Cell<Option<&'static dyn AsyncHooks>> = const { Cell::new(None) };
    static HEARS_PROMISES: Cell<bool> = const { Cell::new(false) };
    /// Operations that nothing can continue any more, by their ids
    static DROPPED: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
}

/// Whether there are hooks.
#[inline]
pub(crate) fn is_told() -> bool {
    HOOKS.get().is_some()
}

/// Has `hooks` hear of operations.
pub fn set_async_hooks(hooks: &'static dyn AsyncHooks) {
    HOOKS.set(Some(hooks));
}

/// Whether the hooks hear of promises, which are many.
pub fn set_hears_promises(hears: bool) {
    HEARS_PROMISES.set(hears);
}

/// An operation that the hooks know of.
struct Known {
    hooks: &'static dyn AsyncHooks,
    operation: AsyncOperation,
    is_over: Cell<bool>,
}

impl Known {
    fn end(&self) {
        if !self.is_over.replace(true) {
            end_operation(self.operation.id);
        }
    }
}

/// Tells of an operation's end in this turn of the event loop.
pub fn end_operation(id: f64) {
    // The program may end, and its variables with it.
    let _ = DROPPED.try_with(|dropped| dropped.borrow_mut().push(id));
}

impl Drop for Known {
    fn drop(&mut self) {
        self.end();
    }
}

/// Tells of the operations that ended since the last time.
pub(crate) fn tell_ended() {
    let Some(hooks) = HOOKS.get() else {
        return;
    };
    for id in DROPPED.take() {
        hooks.destroy(id);
    }
}

/// Tells that what ran is over, as the program handled an error that nothing caught.
pub(crate) fn tell_thrown() {
    if let Some(hooks) = HOOKS.get() {
        hooks.thrown();
    }
}

/// `function` as what continues an operation of a type, which is over after the first call if it
/// happens `once`.
#[must_use]
pub(crate) fn bind_operation(function: Value, kind: &str, once: bool, resource: Value) -> Value {
    let Some(hooks) = HOOKS.get() else {
        return function;
    };
    if function.as_callable().is_none() {
        return function;
    }
    let known = Known {
        hooks,
        operation: hooks.init(kind, resource),
        is_over: Cell::new(false),
    };
    closure(0, move |it| {
        known.hooks.before(&known.operation);
        let result = call(&function, it.this, it.arguments);
        // After an error `tell_thrown` does this.
        if result.is_ok() {
            known.hooks.after(&known.operation);
        }
        if once {
            known.end();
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

fn of_promises() -> Option<&'static dyn AsyncHooks> {
    HOOKS.get().filter(|_| hears_promises())
}

/// Tells of a promise that was just made, from `parent` if that is one.
#[inline]
pub(crate) fn tell_new_promise(promise: &Object, parent: Option<&Object>) {
    if hears_promises()
        && let Some(hooks) = of_promises()
    {
        hooks.promise_init(promise, parent);
    }
}

#[inline]
pub(crate) fn tell_settled(promise: &Object) {
    if hears_promises()
        && let Some(hooks) = of_promises()
    {
        hooks.promise_settled(promise);
    }
}

/// Runs what continues a promise.
#[inline]
pub(crate) fn within_promise(promise: Option<&Value>, run: impl FnOnce()) {
    match (promise, of_promises()) {
        (Some(promise), Some(hooks)) if promise::is_promise(promise) => {
            hooks.promise_before(promise);
            run();
            hooks.promise_after(promise);
        }
        _ => run(),
    }
}

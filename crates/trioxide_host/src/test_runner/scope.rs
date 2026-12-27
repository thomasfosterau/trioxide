//! Which test some code belongs to: the async context tells, so that it is known after awaiting
//! too.

use std::rc::Rc;

use trioxide_ecma::{self as js, Completion, Object, Value};

use super::test::Test;

thread_local! {
    static KEY: Value = Object::new().into();
}

/// What code runs for.
#[derive(Clone)]
pub(super) enum Scope {
    Test(Rc<Test>),
    /// The reporters, whose errors no test has caused.
    Reporters,
}

/// What the code that runs now does so for, if that is known.
pub(super) fn current() -> Option<Scope> {
    let context = js::async_context();
    let found = KEY.with(|key| js::map_get(&context, key))?;
    js::host_data::<Scope>(&found).cloned()
}

/// The context there is now, in which code runs for `scope`.
pub(super) fn context_of(scope: Scope) -> Value {
    let scope = js::host_object(&Value::Null, Box::new(scope));
    let key = KEY.with(Clone::clone);
    js::map_with(&js::async_context(), key, scope.into()).map_or(Value::Undefined, Into::into)
}

/// Runs something in a context.
pub(super) fn run_in(context: &Value, code: impl FnOnce() -> Completion) -> Completion {
    let before = js::enter_async_context(context.clone());
    let outcome = code();
    js::enter_async_context(before);
    outcome
}

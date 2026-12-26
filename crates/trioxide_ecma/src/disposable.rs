//! Explicit resource management (ECMA-262 §9.5, `DisposeCapability` Records), for `using`
//! declarations and `DisposableStack`.

use std::cell::RefCell;

use crate::{
    Abrupt, Attributes, Completion, Coroutine, StatementCompletion, Throw, Value, call, error,
    operations::get_method_at,
    realm::intrinsics,
    site::symbol_site,
    trace::{Trace, Tracer},
};

/// A `DisposableResource` Record.
#[derive(Debug)]
struct Resource {
    value: Value,
    /// `undefined` when there is nothing to call, only to await.
    method: Value,
    is_async: bool,
    /// Whether `value` is the argument of the method rather than `this`.
    is_argument: bool,
}

/// A `DisposeCapability` Record: the resources of a scope.
#[derive(Debug, Default)]
pub struct Disposables(RefCell<Vec<Resource>>);

impl Trace for Disposables {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.cell(&self.0);
    }
}

impl Trace for Resource {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.value.trace(tracer);
        self.method.trace(tracer);
    }
}

impl Disposables {
    /// An empty scope.
    pub fn new() -> Self {
        Self::default()
    }

    /// `AddDisposableResource` with hint sync-dispose: `using x = value`.
    pub fn using(&self, value: &Value) -> Completion<()> {
        if value.is_nullish() {
            return Ok(());
        }
        check_object(value)?;
        let method = get_method_at(value, symbol_site!(dispose))?;
        if method.is_undefined() {
            return Err(error::type_error(
                "Property [Symbol.dispose] is not a function.",
            ));
        }
        self.push(value.clone(), method, false, false);
        Ok(())
    }

    /// `AddDisposableResource` with hint async-dispose: `await using x = value`.
    pub fn await_using(&self, value: &Value) -> Completion<()> {
        if value.is_nullish() {
            self.push(Value::Undefined, Value::Undefined, true, false);
            return Ok(());
        }
        check_object(value)?;
        let method = get_method_at(value, symbol_site!(async_dispose))?;
        if !method.is_undefined() {
            self.push(value.clone(), method, true, false);
            return Ok(());
        }
        let method = get_method_at(value, symbol_site!(dispose))?;
        if method.is_undefined() {
            return Err(error::type_error(
                "Property [Symbol.asyncDispose] is not a function.",
            ));
        }
        // The result of a sync method isn't awaited, only that it ran.
        let wrapped = crate::function::closure(0, move |own| {
            call(&method, own.this, &[]).map(|_| Value::Undefined)
        });
        self.push(value.clone(), wrapped.into(), true, false);
        Ok(())
    }

    pub(crate) fn push(&self, value: Value, method: Value, is_async: bool, is_argument: bool) {
        self.0.borrow_mut().push(Resource {
            value,
            method,
            is_async,
            is_argument,
        });
    }

    /// Moves the resources elsewhere.
    pub(crate) fn take(&self) -> Self {
        Self(RefCell::new(self.0.take()))
    }

    /// `DisposeResources`, in a scope with only sync resources.
    pub fn dispose<T>(&self, completion: StatementCompletion<T>) -> StatementCompletion<T> {
        let mut completion = completion;
        while let Some(resource) = self.pop() {
            if let Err(throw) = resource.dispose() {
                completion = Err(suppress(completion, throw).into());
            }
        }
        completion
    }

    /// `DisposeResources`, awaiting async resources.
    pub async fn dispose_async<T>(
        &self,
        coroutine: &Coroutine,
        completion: StatementCompletion<T>,
    ) -> StatementCompletion<T> {
        let mut completion = completion;
        let (mut needs_await, mut has_awaited) = (false, false);
        while let Some(resource) = self.pop() {
            if !resource.is_async && needs_await && !has_awaited {
                let _ = coroutine.await_value(Value::Undefined).await;
                needs_await = false;
            }
            if resource.method.is_undefined() {
                needs_await = true;
                continue;
            }
            let mut disposed = resource.dispose();
            if resource.is_async
                && let Ok(result) = disposed
            {
                has_awaited = true;
                disposed = coroutine.await_value(result).await;
            }
            if let Err(throw) = disposed {
                completion = Err(suppress(completion, throw).into());
            }
        }
        if needs_await && !has_awaited {
            let _ = coroutine.await_value(Value::Undefined).await;
        }
        completion
    }

    fn pop(&self) -> Option<Resource> {
        self.0.borrow_mut().pop()
    }
}

impl Resource {
    /// `Dispose`, without awaiting.
    fn dispose(&self) -> Completion {
        if self.is_argument {
            let argument = std::slice::from_ref(&self.value);
            call(&self.method, &Value::Undefined, argument)
        } else {
            call(&self.method, &self.value, &[])
        }
    }
}

fn check_object(value: &Value) -> Completion<()> {
    if matches!(value, Value::Object(_)) {
        Ok(())
    } else {
        Err(error::type_error(&format!(
            "{} is not an object",
            error::describe(value)
        )))
    }
}

/// A `SuppressedError` when there was already an error.
fn suppress<T>(completion: StatementCompletion<T>, throw: Throw) -> Throw {
    let Err(Abrupt::Throw(suppressed)) = completion else {
        return throw;
    };
    let message = "An error was suppressed during disposal";
    let result = error::create(&intrinsics().suppressed_error_prototype, message);
    result.define("error", throw.into_value(), Attributes::HIDDEN);
    result.define("suppressed", suppressed, Attributes::HIDDEN);
    Throw::new(result.into())
}

//! `DisposableStack` and `AsyncDisposableStack` (ECMA-262 §27.4).

use std::cell::Cell;

use crate::{
    Attributes, Call, Completion, Disposables, Object, Symbol, Value,
    builtins::{Slots, callback, create_from_constructor, incompatible_receiver},
    error, get_v, key,
    realm::{Intrinsics, intrinsics},
    trace::{Trace, Tracer},
};

/// The internal slots of both kinds of stacks.
#[derive(Debug, Default)]
pub(crate) struct DisposableStack {
    resources: Disposables,
    disposed: Cell<bool>,
    is_async: bool,
}

impl Trace for DisposableStack {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.resources.trace(tracer);
    }
}

fn this<'v>(call: &Call<'v>, is_async: bool) -> Completion<&'v DisposableStack> {
    match call.this.as_object().map(Object::slots) {
        Some(Slots::DisposableStack(stack)) if stack.is_async == is_async => Ok(stack),
        _ => Err(incompatible_receiver(
            "DisposableStack.prototype",
            call.this,
        )),
    }
}

/// The stack, unless it is disposed.
fn pending<'v>(call: &Call<'v>, is_async: bool) -> Completion<&'v DisposableStack> {
    let stack = this(call, is_async)?;
    if stack.disposed.get() {
        return Err(error::reference_error(
            "Cannot add values to a disposed stack!",
        ));
    }
    Ok(stack)
}

fn use_<const ASYNC: bool>(call: &Call<'_>) -> Completion {
    let stack = pending(call, ASYNC)?;
    let value = call.argument(0);
    if ASYNC {
        stack.resources.await_using(&value)?;
    } else {
        stack.resources.using(&value)?;
    }
    Ok(value)
}

fn adopt<const ASYNC: bool>(call: &Call<'_>) -> Completion {
    let stack = pending(call, ASYNC)?;
    let value = call.argument(0);
    stack
        .resources
        .push(value.clone(), callback(call, 1)?, ASYNC, true);
    Ok(value)
}

fn defer<const ASYNC: bool>(call: &Call<'_>) -> Completion {
    let stack = pending(call, ASYNC)?;
    stack
        .resources
        .push(Value::Undefined, callback(call, 0)?, ASYNC, false);
    Ok(Value::Undefined)
}

fn move_<const ASYNC: bool>(call: &Call<'_>) -> Completion {
    let stack = pending(call, ASYNC)?;
    stack.disposed.set(true);
    let prototype = if ASYNC {
        &intrinsics().async_disposable_stack_prototype
    } else {
        &intrinsics().disposable_stack_prototype
    };
    let slots = Slots::DisposableStack(Box::new(DisposableStack {
        resources: stack.resources.take(),
        disposed: Cell::new(false),
        is_async: ASYNC,
    }));
    Ok(Object::with_slots(Some(prototype.clone()), slots).into())
}

fn disposed<const ASYNC: bool>(call: &Call<'_>) -> Completion {
    Ok(this(call, ASYNC)?.disposed.get().into())
}

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.disposable_stack_prototype;
    realm.constructor("DisposableStack", 0, prototype, |call| {
        let default = &intrinsics().disposable_stack_prototype;
        let slots = Slots::DisposableStack(Box::default());
        Ok(create_from_constructor(call, "DisposableStack", default, slots)?.into())
    });
    prototype.methods(&[
        ("adopt", 2, adopt::<false>),
        ("defer", 1, defer::<false>),
        ("dispose", 0, |call| {
            let stack = this(call, false)?;
            if !stack.disposed.replace(true) {
                stack
                    .resources
                    .dispose(Ok(()))
                    .or_else(|abrupt| crate::function_result(Err(abrupt)).map(|_| ()))?;
            }
            Ok(Value::Undefined)
        }),
        ("move", 0, move_::<false>),
        ("use", 1, use_::<false>),
    ]);
    prototype.getter(key!("disposed"), disposed::<false>);
    prototype.to_string_tag("DisposableStack");
    alias(prototype, "dispose", Symbol::dispose());

    let prototype = &realm.async_disposable_stack_prototype;
    realm.constructor("AsyncDisposableStack", 0, prototype, |call| {
        let default = &intrinsics().async_disposable_stack_prototype;
        let slots = Slots::DisposableStack(Box::new(DisposableStack {
            is_async: true,
            ..DisposableStack::default()
        }));
        Ok(create_from_constructor(call, "AsyncDisposableStack", default, slots)?.into())
    });
    prototype.methods(&[
        ("adopt", 2, adopt::<true>),
        ("defer", 1, defer::<true>),
        ("disposeAsync", 0, |call| {
            let resources = this(call, true).map(|stack| {
                stack.disposed.set(true);
                stack.resources.take()
            });
            crate::async_function_start(|coroutine| async move {
                resources?
                    .dispose_async(&coroutine, Ok(Value::Undefined))
                    .await
            })
        }),
        ("move", 0, move_::<true>),
        ("use", 1, use_::<true>),
    ]);
    prototype.getter(key!("disposed"), disposed::<true>);
    prototype.to_string_tag("AsyncDisposableStack");
    alias(prototype, "disposeAsync", Symbol::async_dispose());
}

/// Defines a method under a symbol too.
fn alias(prototype: &Object, name: &str, symbol: Symbol) {
    let method = get_v(&prototype.into(), &name.into()).expect("just defined");
    prototype.define(symbol, method, Attributes::HIDDEN);
}

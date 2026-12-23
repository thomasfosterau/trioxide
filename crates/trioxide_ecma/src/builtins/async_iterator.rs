//! `%AsyncIteratorPrototype%` and async-from-sync iterators (ECMA-262 §27.1.3-27.1.6).

use crate::{
    Completion, Iterator, Object, Symbol, Throw, Value,
    builtins::Slots,
    call, create_iter_result_object, error,
    function::closure,
    get_method, get_v, key,
    promise::{self, Capability, new_promise_capability, promise_resolve},
    realm::{Intrinsics, intrinsics},
    to_boolean,
};

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.async_iterator_prototype;
    prototype.symbol_method(Symbol::async_iterator(), 0, |call| Ok(call.this.clone()));
    prototype.symbol_method(Symbol::async_dispose(), 0, |call| {
        let this = call.this.clone();
        crate::async_function_start(|coroutine| async move {
            let method = get_method(&this, &key!("return"))?;
            if !method.is_undefined() {
                let result = self::call(&method, &this, &[Value::Undefined])?;
                coroutine.await_value(result).await?;
            }
            Ok(Value::Undefined)
        })
    });
}

/// `CreateAsyncFromSyncIterator`: an object with `next`, `return` and `throw`.
pub(crate) fn create_async_from_sync_iterator(sync: &Iterator) -> Value {
    let object = Object::with_slots(
        Some(intrinsics().async_from_sync_iterator_prototype.clone()),
        Slots::Ordinary,
    );
    let define = |name: &str, function: Object| {
        object.define(name, function.into(), crate::Attributes::HIDDEN);
    };
    let iterator = sync.clone();
    define(
        "next",
        closure(1, move |call| {
            let capability = new_promise_capability(&intrinsics().promise().into())?;
            let result = iterator.call_next(call.arguments);
            Ok(continuation(result, capability, Some(&iterator)))
        }),
    );
    for name in ["return", "throw"] {
        let iterator = sync.clone();
        define(
            name,
            closure(1, move |call| {
                let capability = new_promise_capability(&intrinsics().promise().into())?;
                let method = match get_method(&iterator.iterator, &name.into()) {
                    Ok(method) => method,
                    Err(throw) => return Ok(reject(throw, &capability)),
                };
                if method.is_undefined() {
                    if name == "return" {
                        let result = create_iter_result_object(call.argument(0), true);
                        self::call(&capability.resolve, &Value::Undefined, &[result])?;
                        return Ok(capability.promise);
                    }
                    let throw = match iterator.close() {
                        Ok(()) => {
                            error::type_error("The iterator does not provide a 'throw' method")
                        }
                        Err(throw) => throw,
                    };
                    return Ok(reject(throw, &capability));
                }
                let result = self::call(&method, &iterator.iterator, call.arguments);
                let close = (name == "throw").then_some(&iterator);
                Ok(continuation(result, capability, close))
            }),
        );
    }
    object.into()
}

fn reject(Throw(reason): Throw, capability: &Capability) -> Value {
    let _ = call(&capability.reject, &Value::Undefined, &[reason]);
    capability.promise.clone()
}

/// `AsyncFromSyncIteratorContinuation`.
fn continuation(result: Completion, capability: Capability, close: Option<&Iterator>) -> Value {
    let parts = result.and_then(|result| {
        if !matches!(result, Value::Object(_)) {
            return Err(crate::not_an_object(&result));
        }
        let done = to_boolean(&get_v(&result, &key!("done"))?);
        Ok((done, get_v(&result, &key!("value"))?))
    });
    let (done, value) = match parts {
        Ok(parts) => parts,
        Err(throw) => return reject(throw, &capability),
    };
    let close = close.filter(|_| !done).cloned();
    let wrapper = match promise_resolve(&intrinsics().promise(), &value) {
        Ok(Value::Object(wrapper)) => wrapper,
        Ok(_) => unreachable!("PromiseResolve returns an object"),
        Err(throw) => {
            let throw = match &close {
                Some(iterator) => iterator.close_after_throw(throw),
                None => throw,
            };
            return reject(throw, &capability);
        }
    };
    let result = capability.promise.clone();
    promise::then_native(&wrapper, move |outcome| {
        let _ = match outcome {
            Ok(value) => call(
                &capability.resolve,
                &Value::Undefined,
                &[create_iter_result_object(value, done)],
            ),
            Err(throw) => {
                let Throw(reason) = match &close {
                    Some(iterator) => iterator.close_after_throw(throw),
                    None => throw,
                };
                call(&capability.reject, &Value::Undefined, &[reason])
            }
        };
    });
    result
}

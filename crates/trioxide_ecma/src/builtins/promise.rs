//! `Promise` (ECMA-262 §27.2).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use crate::{
    Attributes, Call, Completion, Object, Throw, Value, call, create_array_from_list, error,
    function::closure,
    get_iterator, get_v, invoke, key,
    promise::{self, Capability, new_promise_capability, promise_resolve},
    realm::{IntrinsicFunction, Intrinsics, intrinsics},
    species_constructor,
};

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.promise_prototype;
    let constructor = realm.constructor("Promise", 1, prototype, |call| {
        promise::construct(&call.argument(0), call.new_target)
    });
    realm.set_function(IntrinsicFunction::promise, constructor.clone());
    constructor.getter(promise::species_key(), |call| Ok(call.this.clone()));
    constructor.methods(&[
        ("all", 1, |call| {
            combine(call, |results, capability| Combination {
                fulfilled: Some(results.element(|value| value, resolve_with_list(&capability))),
                rejected: None,
                at_end: resolve_with_list(&capability),
            })
        }),
        ("allSettled", 1, |call| {
            combine(call, |results, capability| {
                let settled = |status: &'static str, name: &'static str| {
                    move |value: Value| {
                        let object = Object::new();
                        object.define("status", status.into(), Attributes::ALL);
                        object.define(name, value, Attributes::ALL);
                        object.into()
                    }
                };
                // Only the first of a pair counts.
                let (fulfilled, rejected) = results.pair(
                    settled("fulfilled", "value"),
                    settled("rejected", "reason"),
                    resolve_with_list(&capability),
                );
                Combination {
                    fulfilled: Some(fulfilled),
                    rejected: Some(rejected),
                    at_end: resolve_with_list(&capability),
                }
            })
        }),
        ("any", 1, |call| {
            combine(call, |results, capability| Combination {
                fulfilled: None,
                rejected: Some(results.element(|value| value, reject_with_errors(&capability))),
                at_end: reject_with_errors(&capability),
            })
        }),
        ("race", 1, |call| {
            combine(call, |_, _| Combination {
                fulfilled: None,
                rejected: None,
                at_end: Rc::new(|_| Ok(Value::Undefined)),
            })
        }),
        ("reject", 1, |call| {
            let capability = new_promise_capability(call.this)?;
            self::call(&capability.reject, &Value::Undefined, &[call.argument(0)])?;
            Ok(capability.promise)
        }),
        ("resolve", 1, |call| match call.this {
            Value::Object(constructor) => promise_resolve(constructor, &call.argument(0)),
            _ => Err(error::type_error("PromiseResolve called on non-object")),
        }),
        ("try", 1, |call| {
            let capability = new_promise_capability(call.this)?;
            let arguments = call.arguments.get(1..).unwrap_or(&[]);
            match self::call(&call.argument(0), &Value::Undefined, arguments) {
                Ok(value) => self::call(&capability.resolve, &Value::Undefined, &[value])?,
                Err(Throw(reason)) => self::call(&capability.reject, &Value::Undefined, &[reason])?,
            };
            Ok(capability.promise)
        }),
        ("withResolvers", 0, |call| {
            let capability = new_promise_capability(call.this)?;
            let object = Object::new();
            object.define("promise", capability.promise, Attributes::ALL);
            object.define("resolve", capability.resolve, Attributes::ALL);
            object.define("reject", capability.reject, Attributes::ALL);
            Ok(object.into())
        }),
    ]);
    prototype.methods(&[
        ("then", 2, |call| {
            promise::then(call.this, call.argument(0), call.argument(1))
        }),
        ("catch", 1, |call| {
            let arguments = [Value::Undefined, call.argument(0)];
            invoke(call.this, &key!("then"), &arguments)
        }),
        ("finally", 1, |call| {
            let Value::Object(promise) = call.this else {
                return Err(super::incompatible_receiver(
                    "Promise.prototype.finally",
                    call.this,
                ));
            };
            let constructor = species_constructor(promise, &intrinsics().promise())?;
            let handler = call.argument(0);
            if handler.as_callable().is_none() {
                return invoke(call.this, &key!("then"), &[handler.clone(), handler]);
            }
            let after = |outcome: fn(Value) -> Completion| {
                let (constructor, handler) = (constructor.clone(), handler.clone());
                Value::from(closure(1, move |call| {
                    let result = self::call(&handler, &Value::Undefined, &[])?;
                    let promise = promise_resolve(&constructor, &result)?;
                    let value = call.argument(0);
                    let settled = closure(0, move |_| outcome(value.clone()));
                    invoke(&promise, &key!("then"), &[settled.into()])
                }))
            };
            let arguments = [after(Ok), after(|reason| Err(Throw(reason)))];
            invoke(call.this, &key!("then"), &arguments)
        }),
    ]);
    prototype.to_string_tag("Promise");
}

type Finish = Rc<dyn Fn(Vec<Value>) -> Completion>;

/// The results collected by `all`, `allSettled` and `any`, and how many are missing.
#[derive(Clone, Default)]
struct Results {
    values: Rc<RefCell<Vec<Value>>>,
    remaining: Rc<Cell<usize>>,
}

impl Results {
    /// A function for the next element: the first call stores the value; the last one finishes.
    fn element(&self, map: impl Fn(Value) -> Value + 'static, finish: Finish) -> Value {
        self.store(Rc::new(Cell::new(false)), self.next(), map, finish)
    }

    fn pair(
        &self,
        first: impl Fn(Value) -> Value + 'static,
        second: impl Fn(Value) -> Value + 'static,
        finish: Finish,
    ) -> (Value, Value) {
        let (called, index) = (Rc::new(Cell::new(false)), self.next());
        (
            self.store(Rc::clone(&called), index, first, Rc::clone(&finish)),
            self.store(called, index, second, finish),
        )
    }

    fn next(&self) -> usize {
        let mut values = self.values.borrow_mut();
        values.push(Value::Undefined);
        self.remaining.set(self.remaining.get() + 1);
        values.len() - 1
    }

    fn store(
        &self,
        called: Rc<Cell<bool>>,
        index: usize,
        map: impl Fn(Value) -> Value + 'static,
        finish: Finish,
    ) -> Value {
        let results = self.clone();
        closure(1, move |call| {
            if called.replace(true) {
                return Ok(Value::Undefined);
            }
            results.values.borrow_mut()[index] = map(call.argument(0));
            results.finish_one(&finish)
        })
        .into()
    }

    fn finish_one(&self, finish: &Finish) -> Completion {
        self.remaining.set(self.remaining.get() - 1);
        if self.remaining.get() == 0 {
            finish(self.values.take())
        } else {
            Ok(Value::Undefined)
        }
    }
}

/// What a combinator passes to each promise's `then`; `None` for the capability's functions.
struct Combination {
    fulfilled: Option<Value>,
    rejected: Option<Value>,
    at_end: Finish,
}

fn resolve_with_list(capability: &Capability) -> Finish {
    let resolve = capability.resolve.clone();
    Rc::new(move |values| {
        let list = create_array_from_list(values).into();
        call(&resolve, &Value::Undefined, &[list])
    })
}

fn reject_with_errors(capability: &Capability) -> Finish {
    let reject = capability.reject.clone();
    Rc::new(move |errors| {
        let prototype = &intrinsics().aggregate_error_prototype;
        let error = error::create(prototype, "All promises were rejected");
        let errors = create_array_from_list(errors).into();
        error.define("errors", errors, Attributes::HIDDEN);
        call(&reject, &Value::Undefined, &[error.into()])
    })
}

/// `Promise.all`, `allSettled`, `any` and `race`, which differ in what they do with each
/// promise.
fn combine(
    call: &Call<'_>,
    combination: impl Fn(&Results, Capability) -> Combination,
) -> Completion {
    let capability = new_promise_capability(call.this)?;
    let results = Results::default();
    // One more than the elements, until all are known.
    results.remaining.set(1);
    let run = || -> Completion<()> {
        let resolve = get_v(call.this, &key!("resolve"))?;
        if resolve.as_callable().is_none() {
            return Err(error::type_error(
                "Promise resolve or reject function is not callable",
            ));
        }
        let mut iterator = get_iterator(&call.argument(0), "")?;
        while let Some(value) = iterator.step_value()? {
            let started = || -> Completion<()> {
                let promise = self::call(&resolve, call.this, &[value])?;
                let functions = combination(&results, capability.clone());
                let arguments = [
                    functions
                        .fulfilled
                        .unwrap_or_else(|| capability.resolve.clone()),
                    functions
                        .rejected
                        .unwrap_or_else(|| capability.reject.clone()),
                ];
                invoke(&promise, &key!("then"), &arguments)?;
                Ok(())
            };
            started().map_err(|throw| iterator.close_after_throw(throw))?;
        }
        Ok(())
    };
    let finished = run().and_then(|()| {
        // Nothing is pushed for this one.
        let Combination { at_end, .. } = combination(&Results::default(), capability.clone());
        results.finish_one(&at_end)
    });
    if let Err(Throw(reason)) = finished {
        self::call(&capability.reject, &Value::Undefined, &[reason])?;
    }
    Ok(capability.promise)
}

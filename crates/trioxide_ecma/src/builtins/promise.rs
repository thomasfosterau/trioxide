//! `Promise` (ECMA-262 §27.2).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use crate::{
    Attributes, Call, Completion, Object, Throw, Value, call, create_array_from_list, error,
    function::closure,
    get_iterator, get_v_at, hooks, invoke, key, literal, object_literal,
    operations::plain_elements,
    promise::{self, Capability, new_promise_capability, promise_resolve},
    realm::{IntrinsicFunction, Intrinsics, intrinsics},
    site,
    site::symbol_site,
    species_constructor,
    task::{All, Combinator},
};

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.promise_prototype;
    let constructor = realm.constructor("Promise", 1, prototype, |call| {
        promise::construct(call.borrowed(0), call.new_target)
    });
    realm.set_function(IntrinsicFunction::promise, constructor.clone());
    constructor.getter(promise::species_key(), |call| Ok(call.this.clone()));
    constructor.methods(&[
        ("all", 1, |call| {
            if let Some(promise) = combine_unpatched(call, Combinator::All) {
                return Ok(promise);
            }
            combine(call, |results, capability| {
                all(results, resolve_with_list(&capability))
            })
        }),
        ("allKeyed", 1, |call| combine_keyed(call, all)),
        ("allSettled", 1, |call| {
            if let Some(promise) = combine_unpatched(call, Combinator::AllSettled) {
                return Ok(promise);
            }
            combine(call, |results, capability| {
                all_settled(results, resolve_with_list(&capability))
            })
        }),
        ("allSettledKeyed", 1, |call| {
            combine_keyed(call, all_settled)
        }),
        ("any", 1, |call| {
            if let Some(promise) = combine_unpatched(call, Combinator::Any) {
                return Ok(promise);
            }
            combine(call, |results, capability| Combination {
                fulfilled: None,
                rejected: Some(results.element(|value| value, reject_with_errors(&capability))),
                at_end: reject_with_errors(&capability),
            })
        }),
        ("race", 1, |call| {
            if let Some(promise) = combine_unpatched(call, Combinator::Race) {
                return Ok(promise);
            }
            combine(call, |_, _| Combination {
                fulfilled: None,
                rejected: None,
                at_end: Rc::new(|_| Ok(Value::Undefined)),
            })
        }),
        ("reject", 1, |call| {
            let capability = new_promise_capability(call.this)?;
            capability.reject(call.argument(0))?;
            Ok(capability.promise)
        }),
        ("resolve", 1, |call| match call.this {
            Value::Object(constructor) => promise_resolve(constructor, call.borrowed(0)),
            _ => Err(error::type_error("PromiseResolve called on non-object")),
        }),
        ("try", 1, |call| {
            let Value::Object(constructor) = call.this else {
                return Err(error::type_error("Promise.try called on non-object"));
            };
            let arguments = call.arguments.get(1..).unwrap_or(&[]);
            match self::call(call.borrowed(0), &Value::Undefined, arguments) {
                Ok(value) => promise_resolve(constructor, &value),
                Err(throw) => {
                    let capability = new_promise_capability(call.this)?;
                    capability.reject(throw.into_value())?;
                    Ok(capability.promise)
                }
            }
        }),
        ("withResolvers", 0, |call| {
            let mut capability = new_promise_capability(call.this)?;
            let (resolve, reject) = capability.functions();
            let keys = literal!["promise".into(), "resolve".into(), "reject".into()];
            Ok(object_literal(keys, [capability.promise, resolve, reject]).into())
        }),
    ]);
    prototype.methods(&[
        ("then", 2, |call| {
            promise::then(call.this, call.argument(0), call.argument(1))
        }),
        ("catch", 1, |call| {
            if let Value::Object(promise) = call.this
                && promise::is_unpatched(promise)
            {
                return promise::then(call.this, Value::Undefined, call.argument(0));
            }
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
            if let Some(promise) = promise::finally_unpatched(promise, call.borrowed(0)) {
                return Ok(promise);
            }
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
            let arguments = [after(Ok), after(|reason| Err(Throw::new(reason)))];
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

fn all(results: &Results, finish: Finish) -> Combination {
    Combination {
        fulfilled: Some(results.element(|value| value, Rc::clone(&finish))),
        rejected: None,
        at_end: finish,
    }
}

fn all_settled(results: &Results, finish: Finish) -> Combination {
    // Only the first of a pair counts.
    let (fulfilled, rejected) = results.pair(
        |value| settled(Ok(value)),
        |reason| settled(Err(Throw::new(reason))),
        Rc::clone(&finish),
    );
    Combination {
        fulfilled: Some(fulfilled),
        rejected: Some(rejected),
        at_end: finish,
    }
}

/// What `allSettled` says about a promise.
pub(crate) fn settled(outcome: Completion) -> Value {
    let (keys, status, value) = match outcome {
        Ok(value) => {
            let keys = literal!["status".into(), "value".into()];
            (keys, crate::string!("fulfilled"), value)
        }
        Err(throw) => {
            let keys = literal!["status".into(), "reason".into()];
            (keys, crate::string!("rejected"), throw.into_value())
        }
    };
    object_literal(keys, [status, value]).into()
}

/// What `any` rejects with.
pub(crate) fn aggregate_error(errors: Vec<Value>) -> Value {
    let prototype = &intrinsics().aggregate_error_prototype;
    let error = error::create(prototype, "All promises were rejected");
    let errors = create_array_from_list(errors).into();
    error.define("errors", errors, Attributes::HIDDEN);
    error.into()
}

fn resolve_with_list(capability: &Capability) -> Finish {
    let capability = capability.clone();
    Rc::new(move |values| {
        capability.resolve(create_array_from_list(values).into())?;
        Ok(Value::Undefined)
    })
}

fn reject_with_errors(capability: &Capability) -> Finish {
    let capability = capability.clone();
    Rc::new(move |errors| {
        capability.reject(aggregate_error(errors))?;
        Ok(Value::Undefined)
    })
}

/// `Promise.all` or another of its kind, of an array of promises of `%Promise%` and values
/// that surely have no `then`, if the program changed nothing that it uses. It does the same without the functions that
/// only `then` gets to see.
fn combine_unpatched(call: &Call<'_>, combinator: Combinator) -> Option<Value> {
    let constructor = intrinsics().promise();
    let is_own = matches!(call.this, Value::Object(this) if *this == constructor);
    if !is_own || hooks::hears_promises() || !constructor.is_as_set_up() {
        return None;
    }
    let list = call.argument(0);
    let iterator = get_v_at(&list, symbol_site!(iterator)).ok()?;
    let values = plain_elements(&list, &iterator)?;
    let is_known = |value: &Value| match value {
        Value::Object(object) => {
            promise::is_unpatched(object) || object.plainly_lacks(&key!("then"))
        }
        _ => true,
    };
    if !values.iter().all(is_known) {
        return None;
    }
    let promise = promise::derived_promise(None);
    let promises: Vec<Object> = values
        .into_iter()
        .map(|value| match promise_resolve(&constructor, &value) {
            Ok(Value::Object(element)) => element,
            _ => unreachable!("values without a `then` and unpatched promises resolve to promises"),
        })
        .collect();
    All::wait_for(&promises, promise.clone(), combinator);
    Some(promise.into())
}

/// `Promise.all`, `allSettled`, `any` and `race`, which differ in what they do with each
/// promise.
fn combine(
    call: &Call<'_>,
    combination: impl Fn(&Results, Capability) -> Combination,
) -> Completion {
    combine_each(call, combination, |add| {
        let mut iterator = get_iterator(call.borrowed(0), "")?;
        while let Some(value) = iterator.step_value()? {
            add(value).map_err(|throw| iterator.close_after_throw(throw))?;
        }
        Ok(())
    })
}

/// `Promise.allKeyed` and `allSettledKeyed`.
fn combine_keyed(
    call: &Call<'_>,
    combination: impl Fn(&Results, Finish) -> Combination,
) -> Completion {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let finish = |capability: Capability| -> Finish {
        let keys = Rc::clone(&keys);
        Rc::new(move |values| {
            let object = super::create_keyed(&keys.borrow(), values)?;
            capability.resolve(object.into())?;
            Ok(Value::Undefined)
        })
    };
    combine_each(
        call,
        |results, capability| combination(results, finish(capability)),
        |add| {
            let Value::Object(promises) = call.borrowed(0) else {
                return Err(error::type_error(&format!(
                    "{} is not an object",
                    error::describe(call.borrowed(0))
                )));
            };
            for key in promises.own_property_keys()? {
                if promises.is_own_enumerable(&key)? == Some(true) {
                    let value = promises.get(&key, call.borrowed(0))?;
                    keys.borrow_mut().push(key);
                    add(value)?;
                }
            }
            Ok(())
        },
    )
}

/// Combines the promises of all values that `each` passes on.
fn combine_each(
    call: &Call<'_>,
    combination: impl Fn(&Results, Capability) -> Combination,
    each: impl FnOnce(&dyn Fn(Value) -> Completion<()>) -> Completion<()>,
) -> Completion {
    let mut capability = new_promise_capability(call.this)?;
    let (resolve_all, reject_all) = capability.functions();
    let results = Results::default();
    // One more than the elements, until all are known.
    results.remaining.set(1);
    let run = || -> Completion<()> {
        let resolve = get_v_at(call.this, site!("resolve"))?;
        if resolve.as_callable().is_none() {
            return Err(error::type_error(
                "Promise resolve or reject function is not callable",
            ));
        }
        each(&|value| {
            let promise = self::call(&resolve, call.this, &[value])?;
            let functions = combination(&results, capability.clone());
            let arguments = [
                functions.fulfilled.unwrap_or_else(|| resolve_all.clone()),
                functions.rejected.unwrap_or_else(|| reject_all.clone()),
            ];
            invoke(&promise, &key!("then"), &arguments)?;
            Ok(())
        })
    };
    let finished = run().and_then(|()| {
        // Nothing is pushed for this one.
        let Combination { at_end, .. } = combination(&Results::default(), capability.clone());
        results.finish_one(&at_end)
    });
    if let Err(throw) = finished {
        capability.reject(throw.into_value())?;
    }
    Ok(capability.promise)
}

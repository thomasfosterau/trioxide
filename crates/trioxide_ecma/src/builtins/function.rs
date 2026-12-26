//! `Function` (ECMA-262 §20.2) and the prototypes of the other kinds of functions
//! (§27.3-27.7).

use std::cell::Cell;

use crate::{
    Abrupt, Attributes, Completion, FunctionKind, JsString, Object, Property, PropertyValue,
    Symbol, Value,
    builtins::Slots,
    coroutine::{async_generator_enqueue, generator_resume},
    create_list_from_array_like, error,
    function::{BoundFunction, builtin, builtin_constructor, function_to_string},
    get_v_at, key, ordinary_has_instance,
    realm::{Intrinsics, intrinsics, is_original},
    site,
};

/// Whether this is `Function.prototype.apply`.
pub(crate) fn is_apply(value: &Value) -> bool {
    is_original(&intrinsics().originals.apply, value)
}

/// Whether this is `Function.prototype.call`.
pub(crate) fn is_call(value: &Value) -> bool {
    is_original(&intrinsics().originals.call, value)
}

/// Whether this is `Function.prototype[Symbol.hasInstance]`.
pub(crate) fn is_has_instance(value: &Value) -> bool {
    is_original(&intrinsics().originals.has_instance, value)
}

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.function_prototype;
    let function = realm.constructor("Function", 1, prototype, |call| {
        // How old libraries find the global object. It needs no compiler.
        let is_this = |body: &str| body.trim().trim_end_matches(';').trim_end() == "return this";
        if let [Value::String(body)] = call.arguments
            && is_this(&body.to_string())
        {
            return Ok(builtin("anonymous", 0, |call| {
                Ok(match call.this {
                    Value::Undefined | Value::Null => intrinsics().global.clone().into(),
                    this => crate::to_object(this)?.into(),
                })
            })
            .into());
        }
        create_function(call, FunctionKind::Normal)
    });
    let constructors: [(_, _, crate::Code); 3] = [
        ("AsyncFunction", &realm.async_function_prototype, |call| {
            create_function(call, FunctionKind::Async)
        }),
        (
            "GeneratorFunction",
            &realm.generator_function_prototype,
            |call| create_function(call, FunctionKind::Generator),
        ),
        (
            "AsyncGeneratorFunction",
            &realm.async_generator_function_prototype,
            |call| create_function(call, FunctionKind::AsyncGenerator),
        ),
    ];
    for (name, prototype, code) in constructors {
        let constructor = builtin_constructor(name, 1, code);
        let parent = constructor.set_prototype_of(Some(function.clone()));
        parent.expect("the constructor is ordinary");
        constructor.define(key!("prototype"), prototype.into(), Attributes::NONE);
        prototype.define(
            key!("constructor"),
            constructor.into(),
            Attributes::CONFIGURABLE,
        );
    }
    let thrower = &realm.throw_type_error;
    thrower.define(key!("length"), 0.into(), Attributes::NONE);
    thrower.define(key!("name"), "".into(), Attributes::NONE);
    // An ordinary object's never fails.
    let _ = thrower.prevent_extensions();
    // `AddRestrictedFunctionProperties`.
    for key in [key!("arguments"), key!("caller")] {
        prototype.store(
            &key,
            Property {
                value: PropertyValue::Accessor(thrower.into(), thrower.into()),
                attributes: Attributes::CONFIGURABLE,
            },
        );
    }
    prototype.methods(&[
        ("apply", 2, |call| {
            let function = this_function(call.this, "apply")?;
            match call.argument(1) {
                Value::Undefined | Value::Null => function.call(call.borrowed(0), &[]),
                list => function.call(call.borrowed(0), &create_list_from_array_like(&list)?),
            }
        }),
        ("bind", 1, |call| {
            let target = this_function(call.this, "bind")?;
            let rest = call.arguments.iter().skip(1).cloned().collect();
            Ok(bind(target, call.argument(0), rest)?.into())
        }),
        ("call", 1, |call| {
            let function = this_function(call.this, "call")?;
            function.call(call.borrowed(0), call.arguments.get(1..).unwrap_or(&[]))
        }),
        ("toString", 0, |call| {
            let function = call.this.as_callable().ok_or_else(|| {
                error::type_error("Function.prototype.toString requires that 'this' be a Function")
            })?;
            Ok(function_to_string(function).into())
        }),
    ]);
    if let Ok(Value::Object(apply)) = prototype.read(site!("apply")) {
        let _ = realm.originals.apply.set(apply);
    }
    if let Ok(Value::Object(call)) = prototype.read(site!("call")) {
        let _ = realm.originals.call.set(call);
    }
    let has_instance = builtin(Symbol::has_instance(), 1, |call| {
        Ok(ordinary_has_instance(call.this, call.borrowed(0))?.into())
    });
    let _ = realm.originals.has_instance.set(has_instance.clone());
    prototype.define(
        Symbol::has_instance(),
        has_instance.into(),
        Attributes::NONE,
    );

    realm
        .async_function_prototype
        .to_string_tag("AsyncFunction");
    for (functions, generators, functions_tag, tag) in [
        (
            &realm.generator_function_prototype,
            &realm.generator_prototype,
            "GeneratorFunction",
            "Generator",
        ),
        (
            &realm.async_generator_function_prototype,
            &realm.async_generator_prototype,
            "AsyncGeneratorFunction",
            "AsyncGenerator",
        ),
    ] {
        functions.define(
            key!("prototype"),
            generators.into(),
            Attributes::CONFIGURABLE,
        );
        generators.define(
            key!("constructor"),
            functions.into(),
            Attributes::CONFIGURABLE,
        );
        functions.to_string_tag(functions_tag);
        generators.to_string_tag(tag);
    }
    let next = builtin("next", 1, |call| {
        generator_resume(call.this, Ok(call.argument(0)), "next")
    });
    let prototype = &realm.generator_prototype;
    prototype.define(key!("next"), (&next).into(), Attributes::HIDDEN);
    let _ = realm.originals.generator_next.set(next);
    prototype.methods(&[
        ("return", 1, |call| {
            generator_resume(call.this, Err(Abrupt::Return(call.argument(0))), "return")
        }),
        ("throw", 1, |call| {
            generator_resume(call.this, Err(Abrupt::Throw(call.argument(0))), "throw")
        }),
    ]);
    realm.async_generator_prototype.methods(&[
        ("next", 1, |call| {
            async_generator_enqueue(call.this, Ok(call.argument(0)))
        }),
        ("return", 1, |call| {
            async_generator_enqueue(call.this, Err(Abrupt::Return(call.argument(0))))
        }),
        ("throw", 1, |call| {
            async_generator_enqueue(call.this, Err(Abrupt::Throw(call.argument(0))))
        }),
    ]);
}

fn this_function<'v>(this: &'v Value, method: &str) -> Completion<&'v Object> {
    this.as_callable().ok_or_else(|| {
        error::type_error(&format!(
            "Function.prototype.{method} was called on {}, which is {} and not a function",
            error::describe(this),
            match this {
                Value::Object(_) => "an object",
                _ => "a primitive",
            }
        ))
    })
}

#[cfg(feature = "interpret")]
use crate::interpret::create_function;

/// `CreateDynamicFunction`, for programs that seemed not to use it: they have no parser.
#[cfg(not(feature = "interpret"))]
fn create_function(_: &crate::Call<'_>, _: FunctionKind) -> Completion {
    Err(error::syntax_error(
        "this program was compiled without support for functions from strings",
    ))
}

/// `target.bind(this, ...arguments)`.
pub(crate) fn bind(target: &Object, this: Value, arguments: Box<[Value]>) -> Completion<Object> {
    let (length, name) = match target.slots() {
        Slots::Function(function)
            if let Some((name, length)) = function.first_name_and_length() =>
        {
            let length = f64::from(length) - crate::value::length_to_number(arguments.len());
            (length.max(0.0), name)
        }
        _ => {
            let (length, name) = length_and_name(target, arguments.len())?;
            (length, name.unwrap_or_else(JsString::empty))
        }
    };
    Ok(Object::with_slots(
        target.get_prototype_of()?,
        Slots::BoundFunction(Box::new(BoundFunction {
            target: target.clone(),
            this,
            arguments,
            initial: Cell::new(Some((name, length))),
        })),
    ))
}

/// `CopyNameAndLength`: the length for a function that calls `target` with `bound_count` more
/// arguments, and the name of `target` if that is a string.
pub(super) fn length_and_name(
    target: &Object,
    bound_count: usize,
) -> Completion<(f64, Option<JsString>)> {
    let of = Value::Object(target.clone());
    let mut length = 0.0;
    if target.get_own_property(&key!("length"))?.is_some()
        && let Value::Number(own) = get_v_at(&of, site!("length"))?
    {
        length = if own.get().is_infinite() {
            own.get().max(0.0)
        } else {
            let own = if own.get().is_nan() {
                0.0
            } else {
                own.get().trunc()
            };
            (own - crate::value::length_to_number(bound_count)).max(0.0)
        };
    }
    Ok(match get_v_at(&of, site!("name"))? {
        Value::String(name) => (length, Some(name)),
        _ => (length, None),
    })
}

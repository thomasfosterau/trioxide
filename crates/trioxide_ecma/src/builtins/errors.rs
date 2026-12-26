//! `Error` and its subclasses (ECMA-262 §20.5).

use crate::{
    Attributes, Call, Completion, Object, Value, create_array_from_list, error,
    function::{Code, get_prototype_from_constructor},
    get_v, get_v_at, iterable_to_list, key,
    realm::{Intrinsics, intrinsics},
    site, to_string,
};

/// Creates an error for a constructor call: `message` and `options` are arguments.
fn create(call: &Call<'_>, default: &Object, message: usize, options: usize) -> Completion<Object> {
    let new_target = call.new_target.unwrap_or(call.function);
    let prototype = get_prototype_from_constructor(new_target, default)?;
    let error = error::without_message(prototype);
    let message = call.argument(message);
    if !message.is_undefined() {
        let message = to_string(&message)?;
        error.define(key!("message"), message.into(), Attributes::HIDDEN);
    }
    if let Value::Object(options) = call.argument(options)
        && options.has_property(&key!("cause"))?
    {
        let cause = get_v_at(&options.into(), site!("cause"))?;
        error.define(key!("cause"), cause, Attributes::HIDDEN);
    }
    Ok(error)
}

pub(super) fn set_up(realm: &Intrinsics) {
    let set_prototype = |prototype: &Object, name: &str| {
        prototype.define(key!("name"), name.into(), Attributes::HIDDEN);
        prototype.define(key!("message"), "".into(), Attributes::HIDDEN);
    };
    let prototype = &realm.error_prototype;
    let base = realm.constructor("Error", 1, prototype, |call| {
        Ok(create(call, &intrinsics().error_prototype, 0, 1)?.into())
    });
    set_prototype(prototype, "Error");
    base.define(key!("stackTraceLimit"), 10_u32.into(), Attributes::ALL);
    base.methods(&[
        ("captureStackTrace", 2, |call| {
            if let Value::Object(object) = call.argument(0) {
                error::capture_stack(&object)?;
            }
            Ok(Value::Undefined)
        }),
        ("isError", 1, |call| {
            Ok(matches!(call.argument(0), Value::Object(object) if object.is_error()).into())
        }),
    ]);
    // V8 gives each error a property of its own instead.
    prototype.accessor(
        "stack",
        |call| {
            let Value::Object(object) = call.this else {
                return Err(super::incompatible_receiver("get stack", call.this));
            };
            Ok(error::stack_of(object).map_or(Value::Undefined, Value::String))
        },
        Some(|call| {
            let Value::Object(_) = call.this else {
                return Err(super::incompatible_receiver("set stack", call.this));
            };
            if !matches!(call.argument(0), Value::String(_)) {
                return Err(error::type_error("The stack of an error must be a string"));
            }
            super::set_own(call, &intrinsics().error_prototype, &key!("stack"))
        }),
    );
    prototype.methods(&[("toString", 0, |call| {
        let Value::Object(_) = call.this else {
            return Err(super::incompatible_receiver(
                "Error.prototype.toString",
                call.this,
            ));
        };
        let part = |key, default: &str| -> Completion<String> {
            Ok(match get_v(call.this, &key)? {
                Value::Undefined => default.into(),
                value => to_string(&value)?.to_string(),
            })
        };
        let name = part(key!("name"), "Error")?;
        let message = part(key!("message"), "")?;
        Ok(match (name.is_empty(), message.is_empty()) {
            (true, _) => message,
            (_, true) => name,
            _ => format!("{name}: {message}"),
        }
        .into())
    })]);

    let native: [(&str, &Object, Code); 6] = [
        ("EvalError", &realm.eval_error_prototype, |call| {
            Ok(create(call, &intrinsics().eval_error_prototype, 0, 1)?.into())
        }),
        ("RangeError", &realm.range_error_prototype, |call| {
            Ok(create(call, &intrinsics().range_error_prototype, 0, 1)?.into())
        }),
        ("ReferenceError", &realm.reference_error_prototype, |call| {
            Ok(create(call, &intrinsics().reference_error_prototype, 0, 1)?.into())
        }),
        ("SyntaxError", &realm.syntax_error_prototype, |call| {
            Ok(create(call, &intrinsics().syntax_error_prototype, 0, 1)?.into())
        }),
        ("TypeError", &realm.type_error_prototype, |call| {
            Ok(create(call, &intrinsics().type_error_prototype, 0, 1)?.into())
        }),
        ("URIError", &realm.uri_error_prototype, |call| {
            Ok(create(call, &intrinsics().uri_error_prototype, 0, 1)?.into())
        }),
    ];
    let mut constructors = Vec::new();
    for (name, prototype, code) in native {
        constructors.push(realm.constructor(name, 1, prototype, code));
        set_prototype(prototype, name);
    }
    constructors.push(realm.constructor(
        "AggregateError",
        2,
        &realm.aggregate_error_prototype,
        |call| {
            let error = create(call, &intrinsics().aggregate_error_prototype, 1, 2)?;
            let errors = create_array_from_list(iterable_to_list(call.borrowed(0), "")?);
            error.define(key!("errors"), errors.into(), Attributes::HIDDEN);
            Ok(error.into())
        },
    ));
    set_prototype(&realm.aggregate_error_prototype, "AggregateError");
    constructors.push(realm.constructor(
        "SuppressedError",
        3,
        &realm.suppressed_error_prototype,
        |call| {
            let error = create(call, &intrinsics().suppressed_error_prototype, 2, 3)?;
            error.define(key!("error"), call.argument(0), Attributes::HIDDEN);
            error.define(key!("suppressed"), call.argument(1), Attributes::HIDDEN);
            Ok(error.into())
        },
    ));
    set_prototype(&realm.suppressed_error_prototype, "SuppressedError");
    for constructor in constructors {
        constructor
            .set_prototype_of(Some(base.clone()))
            .expect("constructors are ordinary objects");
    }
}

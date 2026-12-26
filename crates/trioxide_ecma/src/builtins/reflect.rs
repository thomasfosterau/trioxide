//! `Reflect` and `Proxy` (ECMA-262 §28).

use crate::{
    Attributes, Call, Completion, Object, Value,
    builtins::Slots,
    create_array_from_list, create_list_from_array_like, error,
    function::closure,
    proxy::{from_property_descriptor, proxy_create, to_property_descriptor},
    realm::Intrinsics,
    to_property_key,
};

fn target(call: &Call<'_>, name: &str) -> Completion<Object> {
    match call.argument(0) {
        Value::Object(object) => Ok(object),
        _ => Err(error::type_error(&format!(
            "Reflect.{name} called on non-object"
        ))),
    }
}

pub(super) fn set_up(realm: &Intrinsics) {
    let reflect = Object::create(Some(realm.object_prototype.clone()));
    reflect.methods(&[
        ("apply", 3, |call| {
            let target = call.borrowed(0);
            if target.as_callable().is_none() {
                let kind = match target {
                    Value::Null => "null",
                    Value::Object(_) => "an object",
                    _ => &format!("a {}", crate::to_string(&crate::typeof_operator(target))?),
                };
                return Err(error::type_error(&format!(
                    "Function.prototype.apply was called on {}, which is {kind} and not a function",
                    error::describe(target),
                )));
            }
            crate::call(
                call.borrowed(0),
                call.borrowed(1),
                &create_list_from_array_like(call.borrowed(2))?,
            )
        }),
        ("construct", 2, |call| {
            let (target, new_target) = (call.argument(0), call.arguments.get(2));
            let new_target = new_target.unwrap_or(&target);
            for value in [&target, new_target] {
                if value.as_constructor().is_none() {
                    return Err(error::type_error(&format!(
                        "{} is not a constructor",
                        error::describe(value)
                    )));
                }
            }
            let arguments = create_list_from_array_like(call.borrowed(1))?;
            match (target.as_constructor(), new_target.as_constructor()) {
                (Some(target), Some(new_target)) => {
                    Ok(target.construct(&arguments, new_target)?.into())
                }
                _ => unreachable!("just checked"),
            }
        }),
        ("defineProperty", 3, |call| {
            let object = target(call, "defineProperty")?;
            let key = to_property_key(call.borrowed(1))?;
            let descriptor = to_property_descriptor(call.borrowed(2))?;
            Ok(object.define_own_property(&key, descriptor)?.into())
        }),
        ("deleteProperty", 2, |call| {
            let object = target(call, "deleteProperty")?;
            Ok(object.delete(&to_property_key(call.borrowed(1))?)?.into())
        }),
        ("get", 2, |call| {
            let object = target(call, "get")?;
            let key = to_property_key(call.borrowed(1))?;
            let own = call.argument(0);
            object.get(&key, call.arguments.get(2).unwrap_or(&own))
        }),
        ("getOwnPropertyDescriptor", 2, |call| {
            let object = target(call, "getOwnPropertyDescriptor")?;
            let property = object.get_own_property(&to_property_key(call.borrowed(1))?)?;
            Ok(property
                .map(|property| from_property_descriptor(&property.into()))
                .into())
        }),
        ("getPrototypeOf", 1, |call| {
            let prototype = target(call, "getPrototypeOf")?.get_prototype_of()?;
            Ok(prototype.map_or(Value::Null, Value::from))
        }),
        ("has", 2, |call| {
            let object = target(call, "has")?;
            Ok(object
                .has_property(&to_property_key(call.borrowed(1))?)?
                .into())
        }),
        ("isExtensible", 1, |call| {
            Ok(target(call, "isExtensible")?.is_extensible()?.into())
        }),
        ("ownKeys", 1, |call| {
            let keys = target(call, "ownKeys")?.own_property_keys()?;
            Ok(create_array_from_list(keys.iter().map(crate::PropertyKey::to_value)).into())
        }),
        ("preventExtensions", 1, |call| {
            Ok(target(call, "preventExtensions")?
                .prevent_extensions()?
                .into())
        }),
        ("set", 3, |call| {
            let object = target(call, "set")?;
            let key = to_property_key(call.borrowed(1))?;
            let own = call.argument(0);
            let receiver = call.arguments.get(3).unwrap_or(&own);
            Ok(object.set(&key, call.argument(2), receiver)?.into())
        }),
        ("setPrototypeOf", 2, |call| {
            let object = target(call, "setPrototypeOf")?;
            let prototype = match call.argument(1) {
                Value::Object(prototype) => Some(prototype),
                Value::Null => None,
                _ => {
                    return Err(error::type_error(
                        "Object prototype may only be an Object or null",
                    ));
                }
            };
            Ok(object.set_prototype_of(prototype)?.into())
        }),
    ]);
    reflect.to_string_tag("Reflect");
    realm.define_global("Reflect", reflect.into());

    // `Proxy` has no prototype property.
    let proxy = crate::function::builtin_constructor("Proxy", 2, |call| {
        if call.new_target.is_none() {
            return Err(error::type_error("Constructor Proxy requires 'new'"));
        }
        Ok(proxy_create(call.borrowed(0), call.borrowed(1))?.into())
    });
    proxy.methods(&[("revocable", 2, |call| {
        let proxy = proxy_create(call.borrowed(0), call.borrowed(1))?;
        let result = Object::new();
        result.define("proxy", (&proxy).into(), Attributes::ALL);
        let revoke = closure(0, move |_| {
            if let Slots::Proxy(proxy) = proxy.slots() {
                proxy.revoke();
            }
            Ok(Value::Undefined)
        });
        result.define("revoke", revoke.into(), Attributes::ALL);
        Ok(result.into())
    })]);
    realm.define_global("Proxy", proxy.into());
}

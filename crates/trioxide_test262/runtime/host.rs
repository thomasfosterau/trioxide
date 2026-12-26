//! `$262`: what Test262 expects of a host. This is part of the library that tests are linked with.

use trioxide_ecma as js;

use js::{Call, Completion, Object, PropertyDescriptor, Realm, Value};

/// Gives the current realm its `$262`.
pub fn install() {
    define(Realm::current());
}

fn define(realm: Realm) -> Object {
    realm.run(|| {
        let host = Object::new();
        let global = realm.global();
        let set = |object: &Object, name: &str, value: Value| {
            let descriptor = PropertyDescriptor {
                value: Some(value),
                writable: Some(true),
                configurable: Some(true),
                ..PropertyDescriptor::default()
            };
            let defined = object.define_own_property(&name.into(), descriptor);
            defined.expect("it is ordinary");
        };
        set(&host, "global", global.clone());
        set(
            &host,
            "createRealm",
            method("createRealm", |_| Ok(define(Realm::new()).into())),
        );
        set(&host, "detachArrayBuffer", detach_array_buffer(&global));
        set(
            &host,
            "evalScript",
            method("evalScript", |call| match call.argument(0) {
                Value::String(source) => js::evaluate_script(&source),
                other => Ok(other),
            }),
        );
        set(
            &host,
            "gc",
            method("gc", |_| {
                js::collect_garbage();
                Ok(Value::Undefined)
            }),
        );
        let agent = Object::new();
        for name in ["start", "broadcast", "getReport", "sleep", "monotonicNow"] {
            set(&agent, name, missing(name));
        }
        set(&host, "agent", agent.into());
        let global = global.as_object().expect("it is an object");
        set(global, "$262", (&host).into());
        host
    })
}

fn method(name: &str, code: js::Code) -> Value {
    js::native_function(name, code)
}

fn missing(name: &'static str) -> Value {
    js::native_closure(name, move |_: &Call<'_>| {
        Err(js::type_error(&format!("$262 has no {name} yet")))
    })
}

/// `DetachArrayBuffer`, by the original `ArrayBuffer.prototype.transfer`.
fn detach_array_buffer(global: &Value) -> Value {
    let find = || -> Completion<[Value; 2]> {
        let constructor = js::get_v(global, &"ArrayBuffer".into())?;
        let prototype = js::get_v(&constructor, &"prototype".into())?;
        let detached = prototype.as_object().and_then(|it| {
            let property = it.get_own_property(&"detached".into()).ok()??;
            match property.value {
                js::PropertyValue::Accessor(getter, _) => Some(getter),
                js::PropertyValue::Data(_) => None,
            }
        });
        let transfer = js::get_v(&prototype, &"transfer".into())?;
        Ok([transfer, detached.unwrap_or_default()])
    };
    let [transfer, detached] = find().unwrap_or_default();
    js::native_closure("detachArrayBuffer", move |call| {
        let buffer = call.argument(0);
        if !js::to_boolean(&js::call(&detached, &buffer, &[])?) {
            js::call(&transfer, &buffer, &[])?;
        }
        Ok(Value::Null)
    })
}

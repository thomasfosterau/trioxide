//! `EventEmitterAsyncResource` of `node:events`, whose listeners run in the context it was made in.

use trioxide_ecma::{self as js, Attributes, Call, Completion, Method, Object, Symbol, Value};

use crate::{async_hooks, errors::check_string, events, optional::provide_part};

const CLASS: &str = "EventEmitterAsyncResource";

thread_local! {
    /// Where an emitter has its resource, and that has the emitter.
    static RESOURCE: Symbol = Symbol::new(Some("kAsyncResource".into()));
    static EMITTER: Symbol = Symbol::new(Some("kEventEmitter".into()));
}

fn hidden(object: &Value, key: &'static std::thread::LocalKey<Symbol>) -> Completion {
    js::get_v(object, &key.with(Clone::clone).into())
}

fn hide(object: &Value, key: &'static std::thread::LocalKey<Symbol>, value: &Value) {
    if let Value::Object(object) = object {
        object.define_value(key.with(Clone::clone), value.clone(), Attributes::HIDDEN);
    }
}

fn needs_new(call: &Call<'_>, name: &str) -> Completion<()> {
    if call.new_target.is_some() {
        return Ok(());
    }
    let message = format!("Class constructor {name} cannot be invoked without 'new'");
    Err(js::type_error(&message))
}

/// The prototype for a new object of a class that a function of the library makes.
fn prototype(call: &Call<'_>) -> Completion<Object> {
    let default = js::get_v_at(&call.function.into(), js::site!("prototype"))?;
    js::prototype_for(call, &default.as_object().cloned().unwrap_or_default())
}

/// The class of the resources, which know their emitters.
fn resource_class() -> Completion<Object> {
    let name = "EventEmitterReferencingAsyncResource";
    let parent = async_hooks::resource_constructor()?;
    let (class, prototype) = js::native_class(name, 3, Some(&parent), |call| {
        let resource = Object::create(Some(prototype(call)?));
        async_hooks::start_resource(&resource, call.borrowed(1), call.borrowed(2))?;
        let resource = resource.into();
        hide(&resource, &EMITTER, call.borrowed(0));
        Ok(resource)
    })?;
    prototype.define_accessor(
        "eventEmitter",
        |call| hidden(call.this, &EMITTER),
        None,
        Attributes::CONFIGURABLE,
    );
    Ok(class)
}

fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, CLASS)?;
    let mut name = call.argument(0);
    let mut options = Value::Undefined;
    if !matches!(name, Value::String(_)) {
        options = std::mem::take(&mut name);
        if !options.is_nullish() {
            name = js::get_v_at(&options, js::site!("name"))?;
        }
        let class = call.new_target.unwrap_or(call.function);
        if class == call.function {
            check_string(&name, "options.name")?;
        }
        if !js::to_boolean(&name) {
            name = js::get_v_at(&class.into(), js::site!("name"))?;
        }
    }
    let emitter = Object::create(Some(prototype(call)?)).into();
    events::start(&emitter, &options)?;
    let class = crate::exports!(resource_class()?);
    let resource = js::evaluate_new(&class.into(), &[emitter.clone(), name, options], CLASS)?;
    hide(&emitter, &RESOURCE, &resource);
    Ok(emitter)
}

/// `emitter.emit(event, …arguments)`, in the context of the resource.
fn emit(call: &Call<'_>) -> Completion {
    let resource = hidden(call.this, &RESOURCE)?;
    let class = events::class()?.into();
    let plain = js::get_v_at(&class, js::site!("prototype"))?;
    let mut arguments = vec![js::get_v_at(&plain, js::site!("emit"))?, call.this.clone()];
    arguments.extend_from_slice(call.arguments);
    Method::member(&resource, js::site!("runInAsyncScope"))?.call(&arguments, "runInAsyncScope")
}

fn make_class() -> Completion<Object> {
    let (class, prototype) = js::native_class(CLASS, 0, Some(&events::class()?), construct)?;
    prototype.define_methods(&[
        ("emit", 1, emit),
        ("emitDestroy", 0, |call| {
            let resource = hidden(call.this, &RESOURCE)?;
            Method::member(&resource, js::site!("emitDestroy"))?.call(&[], "emitDestroy")?;
            Ok(Value::Undefined)
        }),
    ]);
    let getters: [(&str, js::Code); 3] = [
        ("asyncId", |call| {
            let resource = hidden(call.this, &RESOURCE)?;
            Method::member(&resource, js::site!("asyncId"))?.call(&[], "asyncId")
        }),
        ("triggerAsyncId", |call| {
            let resource = hidden(call.this, &RESOURCE)?;
            Method::member(&resource, js::site!("triggerAsyncId"))?.call(&[], "triggerAsyncId")
        }),
        ("asyncResource", |call| hidden(call.this, &RESOURCE)),
    ];
    for (name, get) in getters {
        prototype.define_accessor(name, get, None, Attributes::CONFIGURABLE);
    }
    Ok(class)
}

/// `internal/events/async_resource`: adds the class to `node:events`.
pub fn exports(_: &Call<'_>) -> Completion {
    let class = Value::from(crate::exports!(make_class()?));
    provide_part(js::text!("events/asyncResource"), class.clone());
    Ok(class)
}

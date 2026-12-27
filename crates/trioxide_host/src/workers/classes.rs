//! The classes that both sides have: those of `cloudflare:workers` that programs extend, and those of
//! the language whose objects are copied.

use std::collections::HashSet;

use trioxide_ecma::{self as js, Call, Completion, JsString, Object, PropertyValue, Value};
use worker::{
    js_sys::Array,
    wasm_bindgen::{self, JsValue, prelude::wasm_bindgen},
};

use super::{
    engine::{self, function},
    to_engine::to_engine,
    to_program::to_program,
};
use crate::common::{get, needs_new};

// What can only be written in JavaScript: a whole module as an object, and a class that extends one
// of the engine's.
#[wasm_bindgen(inline_js = r"
import * as workers from 'cloudflare:workers';

export const cloudflareWorkers = () => workers;

export function createClass(Base, name, create, members) {
  const Class = class extends Base {
    #access;
    constructor(...args) {
      super(...args);
      this.#access = create(...args);
    }
    static {
      for (let at = 0; at < members.length; at += 2) {
        const name = members[at];
        const get = function () { return this.#access(name); };
        const value = function (...args) { return this.#access(name, args); };
        const isMethod = members[at + 1];
        Object.defineProperty(this.prototype, name, {
          configurable: true,
          ...(isMethod ? { value, writable: true } : { get }),
        });
      }
    }
  };
  return Object.defineProperty(Class, 'name', { value: name });
}
")]
extern "C" {
    /// The engine's `cloudflare:workers`.
    #[wasm_bindgen(js_name = cloudflareWorkers)]
    pub(super) fn cloudflare_workers() -> JsValue;

    /// A class whose instances are accessed through what `create` returns for the constructor's
    /// arguments. That gets the name of a method and its arguments, or only the name of an accessor.
    /// `members` is a list of these names, each followed by whether it is a method's.
    #[wasm_bindgen(js_name = createClass)]
    fn class_of(base: &JsValue, name: &JsValue, create: &JsValue, members: &JsValue) -> JsValue;
}

const RPC_TARGET: &str = "RpcTarget";

/// The language's own classes that values are copied with.
const COPIED: [&str; 24] = [
    "BigInt64Array",
    "BigUint64Array",
    "DOMException",
    "DataView",
    "Date",
    "Error",
    "EvalError",
    "Float32Array",
    "Float64Array",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Map",
    "Promise",
    "RangeError",
    "ReferenceError",
    "RegExp",
    "Set",
    "SyntaxError",
    "TypeError",
    "URIError",
    "Uint16Array",
    "Uint32Array",
    "Uint8ClampedArray",
];

/// The errors that have a class of their own.
pub(super) const ERRORS: [&str; 7] = [
    "Error",
    "EvalError",
    "RangeError",
    "ReferenceError",
    "SyntaxError",
    "TypeError",
    "URIError",
];

thread_local! {
    static OWN: Vec<Object> = COPIED
        .iter()
        .map(|name| match get(&js::host_global(), name) {
            Ok(Value::Object(class)) => class,
            _ => Object::new(),
        })
        .collect();
    static BASES: [(&'static str, Object, Object); 4] = [
        base("DurableObject", set_context),
        base(RPC_TARGET, |call| {
            needs_new(call, RPC_TARGET)?;
            made(call).map(Value::Object)
        }),
        base("WorkerEntrypoint", set_context),
        base("WorkflowEntrypoint", set_context),
    ];
}

/// Finds the language's classes before the program can change its globals.
pub(super) fn find() {
    OWN.with(|_| {});
}

/// One of the language's classes.
pub(super) fn own(name: &str) -> Object {
    let index = COPIED.iter().position(|it| *it == name);
    index.map_or_else(Object::new, |index| OWN.with(|own| own[index].clone()))
}

/// `new` of one of the language's classes.
pub(super) fn make(name: &str, arguments: &[Value]) -> Completion {
    let class = own(name);
    class.construct(arguments, &class).map(Value::Object)
}

/// `new class(…arguments)`.
pub(super) fn construct(class: &Value, arguments: &[Value]) -> Completion {
    match class {
        Value::Object(class) if class.is_constructor() => {
            class.construct(arguments, class).map(Value::Object)
        }
        _ => Err(js::type_error("The class is not a constructor")),
    }
}

/// The names of all of an object's own properties.
pub(super) fn own_names(object: &Object) -> Completion<Vec<JsString>> {
    let keys = object.own_property_keys()?.into_iter();
    Ok(keys
        .filter(|key| !key.is_symbol())
        .map(|key| key.to_js_string())
        .collect())
}

/// Whether a value is an instance of one of the language's classes.
pub(super) fn is(value: &Value, name: &str) -> Completion<bool> {
    js::ordinary_has_instance(&own(name).into(), value)
}

fn base(name: &'static str, construct: js::Code) -> (&'static str, Object, Object) {
    let Ok((class, prototype)) = js::native_class(name, 0, None, construct) else {
        unreachable!("only a parent can make it throw")
    };
    (name, class, prototype)
}

/// The object that a constructor makes.
fn made(call: &Call<'_>) -> Completion<Object> {
    let prototype = js::prototype_for(call, &Object::new())?;
    Ok(Object::create(Some(prototype)))
}

/// `new Class(ctx, env)`.
fn set_context(call: &Call<'_>) -> Completion {
    needs_new(call, "Entrypoint")?;
    let object = made(call)?;
    object.define_value("ctx", call.argument(0), js::Attributes::ALL);
    object.define_value("env", call.argument(1), js::Attributes::ALL);
    Ok(object.into())
}

/// The class of `cloudflare:workers` with this name.
pub(super) fn exported(name: &str) -> Value {
    BASES.with(|bases| {
        let mut bases = bases.iter();
        let found = bases.find(|(own, ..)| *own == name);
        found.map_or(Value::Undefined, |(_, class, _)| class.into())
    })
}

/// Whether a value is an instance of `RpcTarget`.
pub(super) fn is_target(value: &Value) -> Completion<bool> {
    js::ordinary_has_instance(&exported(RPC_TARGET), value)
}

/// The engine's class for one of the program's. Each of its instances stands for what `create`
/// returns for the arguments of its constructor.
pub(super) fn from_class(
    class: &Value,
    create: impl Fn(Vec<JsValue>) -> Completion + 'static,
) -> Completion<JsValue> {
    let prototype = js::get_v_at(class, js::site!("prototype"))?;
    let mut base = None;
    for (name, class, end) in BASES.with(Clone::clone) {
        if js::ordinary_has_instance(&class.into(), &prototype)? {
            base = Some((name, end));
            break;
        }
    }
    let end = base
        .as_ref()
        .map_or_else(js::object_prototype, |it| (&it.1).into());
    let members = Array::new();
    let mut known = HashSet::new();
    let mut from = prototype.as_object().cloned();
    while let Some(own) = from.filter(|own| Some(own) != end.as_object()) {
        for name in own_names(&own)? {
            if name == *"constructor" || !known.insert(name.to_string()) {
                continue;
            }
            let property = own.get_own_property(&(&name).into())?;
            let is_method = property.is_some_and(|property| match property.value {
                PropertyValue::Data(value) => value.as_callable().is_some(),
                PropertyValue::Accessor(..) => false,
            });
            members.push(&engine::text(&name));
            members.push(&is_method.into());
        }
        from = own.get_prototype_of()?;
    }
    let parent = match &base {
        Some((name, _)) => engine::get(&cloudflare_workers(), name)?,
        None => engine::global("Object")?,
    };
    let create = function(move |_, arguments| Ok(access(create(arguments.to_vec())?)));
    let name = to_engine(&js::get_v_at(class, js::site!("name"))?)?;
    Ok(class_of(&parent, &name, &create, &members))
}

/// A function that calls a method of an object, or reads a property if there are no arguments.
fn access(object: Value) -> JsValue {
    function(move |_, arguments| {
        let name = to_program(arguments.get(0))?;
        let value = js::get_v(&object, &js::to_property_key(&name)?)?;
        let arguments = arguments.get(1);
        if arguments.is_undefined() {
            return to_engine(&value);
        }
        let arguments = engine::items(&arguments).into_iter().map(to_program);
        let arguments = arguments.collect::<Completion<Vec<_>>>()?;
        to_engine(&js::call(&value, &object, &arguments)?)
    })
}

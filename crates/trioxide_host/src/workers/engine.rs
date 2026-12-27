//! Operations on the engine's objects. What they throw is an error of the program's.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{self as js, Completion, Deferred, JsString, Symbol, Throw, Value};
use worker::{
    js_sys::{self, Array, ArrayBuffer, Function, Object, Promise, Reflect, Uint8Array},
    wasm_bindgen::{JsCast as _, JsValue, closure::Closure},
};

use super::{to_engine::to_engine, to_program::to_program};

/// What an operation of the engine's returned or threw.
pub(super) fn checked<T>(result: Result<T, JsValue>) -> Completion<T> {
    result.map_err(thrown)
}

/// Throws the program's error for one of the engine's.
pub(super) fn thrown(error: JsValue) -> Throw {
    match to_program(error) {
        Ok(error) => Throw::new(error),
        Err(throw) => throw,
    }
}

/// `object[key]`.
pub(super) fn get(object: &JsValue, key: &str) -> Completion<JsValue> {
    checked(Reflect::get(object, &key.into()))
}

/// `object[key]` as text.
pub(super) fn get_text(object: &JsValue, key: &str) -> Completion<JsString> {
    js::to_string(&to_program(get(object, key)?)?)
}

/// Sets a property of an object that was made here.
pub(super) fn set(object: &JsValue, key: &str, value: &JsValue) {
    let _ = Reflect::set(object, &key.into(), value);
}

pub(super) fn apply(function: &JsValue, this: &JsValue, arguments: &Array) -> Completion<JsValue> {
    checked(apply_unchecked(function, this, arguments))
}

fn apply_unchecked(
    function: &JsValue,
    this: &JsValue,
    arguments: &Array,
) -> Result<JsValue, JsValue> {
    let function: &Function = function.unchecked_ref();
    Reflect::apply(function, this, arguments)
}

/// Calls a method.
pub(super) fn invoke(object: &JsValue, name: &str, arguments: &[JsValue]) -> Completion<JsValue> {
    apply(
        &get(object, name)?,
        object,
        &arguments.iter().cloned().collect(),
    )
}

pub(super) fn construct(constructor: &JsValue, arguments: &Array) -> Completion<JsValue> {
    let constructor: &Function = constructor.unchecked_ref();
    checked(Reflect::construct(constructor, arguments))
}

/// One of the engine's globals.
pub(super) fn global(name: &str) -> Completion<JsValue> {
    get(&js_sys::global(), name)
}

/// `new` of one of the engine's classes.
pub(super) fn make(name: &str, arguments: &[JsValue]) -> Completion<JsValue> {
    construct(&global(name)?, &arguments.iter().cloned().collect())
}

/// Calls a global function.
pub(super) fn call_global(name: &str, arguments: &Array) -> Result<JsValue, JsValue> {
    let function = Reflect::get(&js_sys::global(), &name.into())?;
    apply_unchecked(&function, &JsValue::UNDEFINED, arguments)
}

/// An object with these properties.
pub(super) fn object(properties: &[(&str, JsValue)]) -> JsValue {
    let object = Object::new().into();
    for (name, value) in properties {
        set(&object, name, value);
    }
    object
}

/// What an iterable object gives.
pub(super) fn items(iterable: &JsValue) -> Vec<JsValue> {
    Array::from(iterable).to_vec()
}

/// What an object of the engine's is.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Function,
    Array,
    /// It has nothing but its properties.
    Plain,
    Error,
    /// One of a built-in class, or of one that extends that.
    Class(String),
    Other,
}

pub(super) fn kind(value: &JsValue) -> Kind {
    if value.is_function() {
        return Kind::Function;
    }
    if Array::is_array(value) {
        return Kind::Array;
    }
    let Ok(prototype) = Reflect::get_prototype_of(value) else {
        return Kind::Other;
    };
    let mut prototype = JsValue::from(prototype);
    let ordinary = Reflect::get_prototype_of(&Object::new());
    if prototype.is_null() || ordinary.is_ok_and(|own| Object::is(&prototype, &own)) {
        return Kind::Plain;
    }
    if value.is_instance_of::<js_sys::Error>() {
        return Kind::Error;
    }
    while !prototype.is_null() {
        let constructor = Reflect::get(&prototype, &"constructor".into()).unwrap_or_default();
        let name = Reflect::get(&constructor, &"name".into()).unwrap_or_default();
        if let Some(text) = name.as_string().filter(|it| !it.is_empty())
            && let Ok(global) = Reflect::get(&js_sys::global(), &name)
            && Object::is(&global, &constructor)
        {
            return Kind::Class(text);
        }
        prototype = Reflect::get_prototype_of(&prototype).map_or(JsValue::NULL, JsValue::from);
    }
    Kind::Other
}

/// A copy of the bytes of an `ArrayBuffer` or a view.
pub(super) fn read_bytes(value: &JsValue) -> Vec<u8> {
    if !ArrayBuffer::is_view(value) {
        return Uint8Array::new(value).to_vec();
    }
    let part = |name: &str| {
        let number = Reflect::get(value, &name.into()).ok()?.as_f64()?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a module's memory is smaller than this"
        )]
        let number = number as u32;
        Some(number)
    };
    let buffer = Reflect::get(value, &"buffer".into()).unwrap_or_default();
    let (offset, length) = (part("byteOffset"), part("byteLength"));
    Uint8Array::new_with_byte_offset_and_length(&buffer, offset.unwrap_or(0), length.unwrap_or(0))
        .to_vec()
}

/// A `Uint8Array` with a copy of the bytes of a buffer or view of the program's.
pub(super) fn write_bytes(value: &Value) -> Uint8Array {
    js::with_bytes(value, |bytes| Uint8Array::from(bytes))
        .unwrap_or_else(|| Uint8Array::new_with_length(0))
}

/// A function that calls `run` with `this` and its arguments.
pub(super) fn function(run: impl Fn(JsValue, Array) -> Completion<JsValue> + 'static) -> JsValue {
    let run = move |_target: JsValue, this: JsValue, arguments: Array| {
        js::enter(|| run(this, arguments).map_err(to_engine_error))
    };
    let run: Closure<dyn Fn(JsValue, JsValue, Array) -> Result<JsValue, JsValue>> =
        Closure::new(run);
    // Only a proxy hears of `this` and of every argument.
    let run = run.into_js_value();
    js_sys::Proxy::new(&run, object(&[("apply", run.clone())]).unchecked_ref()).into()
}

/// The engine's value for what the program threw.
pub(super) fn to_engine_error(throw: Throw) -> JsValue {
    to_engine(&throw.into_value())
        .or_else(|throw| to_engine(&throw.into_value()))
        .unwrap_or_default()
}

/// A promise of the program's for what `finish` makes of the value of one of the engine's.
pub(super) fn listen(
    promise: &JsValue,
    finish: impl FnOnce(JsValue) -> Completion + 'static,
) -> Completion {
    let own = Deferred::new();
    let result = own.promise();
    let promise = Promise::resolve(promise);
    let finish = Rc::new(Cell::new(Some((own, finish))));
    let other = Rc::clone(&finish);
    let resolved: Closure<dyn FnMut(JsValue)> = Closure::new(move |value| {
        if let Some((own, finish)) = finish.take() {
            js::enter(|| own.settle(finish(value)));
        }
    });
    let rejected: Closure<dyn FnMut(JsValue)> = Closure::new(move |reason| {
        if let Some((own, _)) = other.take() {
            js::enter(|| own.reject(thrown(reason).into_value()));
        }
    });
    let arguments = [resolved.into_js_value(), rejected.into_js_value()];
    invoke(&promise, "then", &arguments)?;
    Ok(result)
}

/// A primitive of the engine's as the program's, or the object that it is.
pub(super) fn from_primitive(value: JsValue) -> Result<Value, JsValue> {
    Ok(if value.is_undefined() {
        Value::Undefined
    } else if value.is_null() {
        Value::Null
    } else if let Some(value) = value.as_bool() {
        value.into()
    } else if let Some(value) = value.as_f64() {
        value.into()
    } else if let Some(text) = value.dyn_ref::<js_sys::JsString>() {
        text_of(text).into()
    } else if value.is_bigint() {
        let digits = js_sys::BigInt::unchecked_from_js(value).to_string(10);
        digits.map_or(Value::Undefined, |digits| {
            js::bigint_literal(&String::from(digits))
        })
    } else if value.is_symbol() {
        Value::Undefined
    } else {
        return Err(value);
    })
}

fn text_of(text: &js_sys::JsString) -> JsString {
    if text.is_valid_utf16() {
        return String::from(text).into();
    }
    let units: Vec<u16> = text.iter().collect();
    JsString::from_utf16(&units)
}

/// A text of the program's as the engine's.
pub(super) fn text(text: &JsString) -> JsValue {
    if text.is_well_formed() {
        return JsValue::from(text.to_string());
    }
    let units = text.to_units();
    // Each unit is an argument, of which there can't be any number.
    let parts = units.chunks(1 << 12).map(js_sys::JsString::from_char_code);
    let joined = parts.reduce(|text, part| text.concat(&part));
    joined.map_or_else(|| JsValue::from(""), JsValue::from)
}

/// The engine's symbol for one of the language's own, or `undefined` for any other.
pub(super) fn known_symbol(symbol: &Symbol) -> JsValue {
    let known = Symbol::well_known();
    let name = known.iter().find(|(_, own)| own == symbol);
    let name = name.map(|(name, _)| {
        Reflect::get(&js_sys::global(), &"Symbol".into())
            .and_then(|own| Reflect::get(&own, &(*name).into()))
    });
    name.and_then(Result::ok).unwrap_or_default()
}

/// What an operation finds once and keeps.
#[derive(Default)]
pub(super) struct Once(RefCell<Option<JsValue>>);

impl Once {
    pub(super) fn get(&self) -> Option<JsValue> {
        self.0.borrow().clone()
    }

    pub(super) fn get_or(&self, find: impl FnOnce() -> Completion<JsValue>) -> Completion<JsValue> {
        if let Some(known) = self.get() {
            return Ok(known);
        }
        let found = find()?;
        *self.0.borrow_mut() = Some(found.clone());
        Ok(found)
    }
}

/// Sets a property of an object that was made here, by a name of the program's.
pub(super) fn set_text(object: &JsValue, key: &JsString, value: &JsValue) {
    let _ = Reflect::set(object, &text(key), value);
}

//! `native:workers`: the JavaScript around a program that runs as a Cloudflare Worker, and how
//! `workers-rs` calls the program.
//!
//! A program has objects of its own, which the JavaScript engine that runs its module knows
//! nothing of, and the other way round. Here an object of the engine's is a _handle_: one with a
//! [`JsValue`] in it, that programs never see. `internal/workers/bridge.js` turns either side's
//! values into the other's with these functions, whose arguments and results are primitives and
//! handles.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    future::Future,
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Call, Completion, Coroutine, JsString, StatementCompletion, Symbol, Throw, Value,
};
use worker::{
    js_sys::{self, Array, ArrayBuffer, Function, Object, Promise, Reflect, Uint8Array},
    wasm_bindgen::{self, JsCast as _, JsValue, closure::Closure, prelude::wasm_bindgen},
    wasm_bindgen_futures::JsFuture,
};

thread_local! {
    /// Returns an object of the engine's with what the program's entry exports.
    static EXPORTS: RefCell<Value> = const { RefCell::new(Value::Undefined) };
    /// Makes the program's error of one of the engine's.
    static THROWN: RefCell<Value> = const { RefCell::new(Value::Undefined) };
    /// The promise for the end of the program's own evaluation, until something waits for that.
    static STARTED: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static TIMERS: RefCell<HashMap<u64, JsValue>> = RefCell::default();
}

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
    #[wasm_bindgen(js_name = cloudflareWorkers)]
    fn cloudflare_workers() -> JsValue;

    #[wasm_bindgen(js_name = createClass)]
    fn class_of(base: &JsValue, name: &JsValue, create: &JsValue, members: &JsValue) -> JsValue;
}

/// `module()`: the engine's `cloudflare:workers`.
pub fn module(_: &Call<'_>) -> Completion {
    Ok(to_handle(cloudflare_workers()))
}

/// `create_class(base, name, create, members)`: a class whose instances are accessed through what
/// `create` returns for the constructor's arguments. That gets the name of a method and its
/// arguments, or only the name of an accessor. `members` is a list of these names, each followed by
/// whether it is a method's.
pub fn create_class(call: &Call<'_>) -> Completion {
    let argument = |index| argument(call, index);
    let class = class_of(&argument(0), &argument(1), &argument(2), &argument(3));
    Ok(to_handle(class))
}

/// Runs `program`, which lasts as long as the module's instance.
pub fn start<F>(program: impl FnOnce(Coroutine) -> F + 'static)
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    // Otherwise the engine only says that something unreachable was reached.
    std::panic::set_hook(Box::new(|panic| worker::console_error!("{panic}")));
    let started = js::embed(Rc::new(Engine), program);
    let promise = promise(|resolve, reject| {
        let started = started?;
        let then = js::get_v_at(&started, js::site!("then"))?;
        js::call(&then, &started, &[resolve, reject])
    });
    STARTED.set(Some(promise));
}

/// What the program's entry exports, for the engine: an object with a class or handlers for each
/// name.
pub async fn exports() -> Result<JsValue, JsValue> {
    if let Some(started) = STARTED.take() {
        JsFuture::from(Promise::from(started)).await?;
    }
    let exports = promise(|resolve, _| {
        let exports = EXPORTS.with_borrow(Clone::clone);
        let exports = js::call(&exports, &Value::Undefined, &[])?;
        js::call(&resolve, &Value::Undefined, &[exports])
    });
    JsFuture::from(Promise::from(exports)).await
}

/// A promise of the engine's that the program settles with values for the engine.
fn promise(run: impl FnOnce(Value, Value) -> Completion + 'static) -> JsValue {
    let mut run = Some(run);
    Promise::new(&mut |resolve, reject| {
        let Some(run) = run.take() else { return };
        let settle = |function: JsValue| {
            js::native_closure("", move |call| {
                let value = from_value(call.borrowed(0));
                let _ = apply_function(&function, &JsValue::UNDEFINED, &Array::of1(&value));
                Ok(Value::Undefined)
            })
        };
        let (resolve, reject) = (settle(resolve.into()), settle(reject.into()));
        js::enter(|| {
            let result = run(resolve, reject.clone());
            if let Err(throw) = result {
                let _ = js::call(
                    &reject,
                    &Value::Undefined,
                    &[js::inspect(throw.value()).into()],
                );
            }
        });
    })
    .into()
}

/// The engine as what runs the program.
struct Engine;

impl js::Embedder for Engine {
    fn write(&self, is_error: bool, text: &[u8]) {
        let text = String::from_utf8_lossy(text);
        let text = text.strip_suffix('\n').unwrap_or(&text);
        if is_error {
            worker::console_error!("{text}");
        } else {
            worker::console_log!("{text}");
        }
    }

    fn report(&self, error: &Value) {
        worker::console_error!("Uncaught {}", js::inspect(error));
    }

    fn set_timer(&self, id: u64, delay: u64) {
        let run = Closure::once_into_js(move || {
            TIMERS.with_borrow_mut(|timers| timers.remove(&id));
            js::run_timer(id);
        });
        #[expect(clippy::cast_precision_loss, reason = "delays are 32-bit integers")]
        let arguments = Array::of2(&run, &JsValue::from(delay as f64));
        if let Ok(timer) = call_global("setTimeout", &arguments) {
            TIMERS.with_borrow_mut(|timers| timers.insert(id, timer));
        }
    }

    fn clear_timer(&self, id: u64) {
        if let Some(timer) = TIMERS.with_borrow_mut(|timers| timers.remove(&id)) {
            let _ = call_global("clearTimeout", &Array::of1(&timer));
        }
    }

    fn random(&self) -> f64 {
        js_sys::Math::random()
    }
}

fn call_global(name: &str, arguments: &Array) -> Result<JsValue, JsValue> {
    let function = Reflect::get(&js_sys::global(), &name.into())?;
    apply_function(&function, &JsValue::UNDEFINED, arguments)
}

fn apply_function(
    function: &JsValue,
    this: &JsValue,
    arguments: &Array,
) -> Result<JsValue, JsValue> {
    let function: &Function = function.unchecked_ref();
    Reflect::apply(function, this, arguments)
}

/// A primitive as it is, or a handle.
fn to_handle(value: JsValue) -> Value {
    if value.is_undefined() {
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
        js::host_object(&Value::Null, Box::new(value)).into()
    }
}

fn text_of(text: &js_sys::JsString) -> JsString {
    if text.is_valid_utf16() {
        return String::from(text).into();
    }
    let units: Vec<u16> = text.iter().collect();
    JsString::from_utf16(&units)
}

fn engine_text(text: &JsString) -> JsValue {
    if text.is_well_formed() {
        return JsValue::from(text.to_string());
    }
    let units = text.to_units();
    // Each unit is an argument, of which there can't be any number.
    let parts = units.chunks(1 << 12).map(js_sys::JsString::from_char_code);
    let joined = parts.reduce(|text, part| text.concat(&part));
    joined.map_or_else(|| JsValue::from(""), JsValue::from)
}

/// The other way round. Objects that aren't handles are `undefined`.
fn from_value(value: &Value) -> JsValue {
    match value {
        Value::Undefined => JsValue::UNDEFINED,
        Value::Null => JsValue::NULL,
        Value::Boolean(_) => js::to_boolean(value).into(),
        Value::Number(number) => number.get().into(),
        Value::String(text) => engine_text(text),
        Value::BigInt(number) => js_sys::BigInt::new(&JsValue::from(number.to_string()))
            .map_or(JsValue::UNDEFINED, Into::into),
        Value::Symbol(symbol) => known_symbol(symbol),
        Value::Object(_) => handle_of(value).cloned().unwrap_or_default(),
    }
}

/// The engine's symbol for one of the language's own.
fn known_symbol(symbol: &Symbol) -> JsValue {
    let known = Symbol::well_known();
    let name = known.iter().find(|(_, own)| own == symbol);
    let name = name.map(|(name, _)| {
        Reflect::get(&js_sys::global(), &"Symbol".into())
            .and_then(|own| Reflect::get(&own, &(*name).into()))
    });
    name.and_then(Result::ok).unwrap_or_default()
}

fn handle_of(value: &Value) -> Option<&JsValue> {
    js::host_data(value)
}

fn argument(call: &Call<'_>, index: usize) -> JsValue {
    from_value(call.borrowed(index))
}

/// A list of the program's as an array of the engine's.
fn array(value: &Value) -> Completion<Array> {
    let values = js::create_list_from_array_like(value)?;
    Ok(values.iter().map(from_value).collect())
}

/// A list of primitives and handles.
fn list(values: impl IntoIterator<Item = JsValue>) -> Value {
    js::create_array_from_list(values.into_iter().map(to_handle)).into()
}

/// What an operation of the engine's returned or threw.
fn result(result: Result<JsValue, JsValue>) -> Completion {
    result.map(to_handle).map_err(|error| {
        let convert = THROWN.with_borrow(Clone::clone);
        match js::call(&convert, &Value::Undefined, &[to_handle(error)]) {
            Ok(error) => Throw::new(error),
            Err(throw) => throw,
        }
    })
}

/// `set_hooks(exports, thrown)`: what returns the entry's exports, and what makes an error of one of
/// the engine's.
pub fn set_hooks(call: &Call<'_>) -> Completion {
    EXPORTS.set(call.argument(0));
    THROWN.set(call.argument(1));
    Ok(Value::Undefined)
}

/// `engine()`: the engine's global object.
pub fn engine(_: &Call<'_>) -> Completion {
    Ok(to_handle(js_sys::global().into()))
}

/// `get(object, key)`: `undefined` for a symbol of the program's own.
pub fn get(call: &Call<'_>) -> Completion {
    let key = argument(call, 1);
    if key.is_undefined() {
        return Ok(Value::Undefined);
    }
    result(Reflect::get(&argument(call, 0), &key))
}

/// `set(object, key, value)`: whether that was possible.
pub fn set(call: &Call<'_>) -> Completion {
    let done = Reflect::set(&argument(call, 0), &argument(call, 1), &argument(call, 2));
    result(done.map(JsValue::from))
}

/// `has(object, key)`.
pub fn has(call: &Call<'_>) -> Completion {
    let key = argument(call, 1);
    if key.is_undefined() {
        return Ok(false.into());
    }
    result(Reflect::has(&argument(call, 0), &key).map(JsValue::from))
}

/// `remove(object, key)`: whether that was possible.
pub fn remove(call: &Call<'_>) -> Completion {
    let object: Object = argument(call, 0).unchecked_into();
    result(Reflect::delete_property(&object, &argument(call, 1)).map(JsValue::from))
}

/// `apply(function, this, arguments)`.
pub fn apply(call: &Call<'_>) -> Completion {
    let arguments = array(call.borrowed(2))?;
    result(apply_function(
        &argument(call, 0),
        &argument(call, 1),
        &arguments,
    ))
}

/// `construct(constructor, arguments)`.
pub fn construct(call: &Call<'_>) -> Completion {
    let constructor: Function = argument(call, 0).unchecked_into();
    result(Reflect::construct(&constructor, &array(call.borrowed(1))?))
}

/// `kind(object)`: `"array"`, `"object"` if it has nothing but its properties, or the name of its
/// built-in class. `undefined` for anything else.
pub fn kind(call: &Call<'_>) -> Completion {
    let value = argument(call, 0);
    if value.is_function() {
        return Ok("function".into());
    }
    if Array::is_array(&value) {
        return Ok("array".into());
    }
    let prototype = Reflect::get_prototype_of(&value).map(JsValue::from);
    let Ok(prototype) = prototype else {
        return Ok(Value::Undefined);
    };
    let ordinary = Reflect::get_prototype_of(&Object::new()).map(JsValue::from);
    if prototype.is_null() || ordinary.is_ok_and(|own| Object::is(&prototype, &own)) {
        return Ok("object".into());
    }
    if value.is_instance_of::<js_sys::Error>() {
        return Ok("Error".into());
    }
    // Classes that extend a built-in one count as that.
    let mut prototype = prototype;
    while !prototype.is_null() {
        let constructor = Reflect::get(&prototype, &"constructor".into()).unwrap_or_default();
        let name = Reflect::get(&constructor, &"name".into()).unwrap_or_default();
        if name.is_string() && !name.is_falsy() {
            let global = Reflect::get(&js_sys::global(), &name);
            if global.is_ok_and(|global| Object::is(&global, &constructor)) {
                return Ok(to_handle(name));
            }
        }
        prototype = Reflect::get_prototype_of(&prototype).map_or(JsValue::NULL, JsValue::from);
    }
    Ok(Value::Undefined)
}

/// `items(array)`: a list of its items.
pub fn items(call: &Call<'_>) -> Completion {
    Ok(list(Array::from(&argument(call, 0)).iter()))
}

/// `entries(object)`: its own enumerable properties, as a list of keys and values in turn.
pub fn entries(call: &Call<'_>) -> Completion {
    let object: Object = argument(call, 0).unchecked_into();
    let mut found = Vec::new();
    for key in Object::keys(&object).iter() {
        let value = Reflect::get(&object, &key);
        found.push(to_handle(key));
        found.push(result(value)?);
    }
    Ok(js::create_array_from_list(found).into())
}

/// `create_array(items)`.
pub fn create_array(call: &Call<'_>) -> Completion {
    Ok(to_handle(array(call.borrowed(0))?.into()))
}

/// `create_object(entries)`, of what [`entries`] returns.
pub fn create_object(call: &Call<'_>) -> Completion {
    let entries = js::create_list_from_array_like(call.borrowed(0))?;
    let object = Object::new();
    for [key, value] in entries.as_chunks().0 {
        let _ = Reflect::set(&object, &from_value(key), &from_value(value));
    }
    Ok(to_handle(object.into()))
}

/// `read_bytes(object)`: a copy of the bytes of an `ArrayBuffer` or a view.
pub fn read_bytes(call: &Call<'_>) -> Completion {
    let value = argument(call, 0);
    let bytes = if ArrayBuffer::is_view(&value) {
        let part = |name: &str| {
            let number = Reflect::get(&value, &name.into()).ok()?.as_f64()?;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a module's memory is smaller than this"
            )]
            let number = number as u32;
            Some(number)
        };
        let buffer = Reflect::get(&value, &"buffer".into()).unwrap_or_default();
        Uint8Array::new_with_byte_offset_and_length(
            &buffer,
            part("byteOffset").unwrap_or(0),
            part("byteLength").unwrap_or(0),
        )
    } else {
        Uint8Array::new(&value)
    };
    Ok(js::create_uint8_array(bytes.to_vec()).into())
}

/// `write_bytes(view)`: a `Uint8Array` with a copy of the bytes.
pub fn write_bytes(call: &Call<'_>) -> Completion {
    let bytes = js::with_bytes(call.borrowed(0), |bytes| Uint8Array::from(bytes));
    Ok(bytes.map_or(Value::Undefined, |bytes| to_handle(bytes.into())))
}

/// `create_function(call)`: a function that calls `call(this, arguments)`, whose result is for the
/// engine. What that throws has to be for the engine too.
pub fn create_function(call: &Call<'_>) -> Completion {
    let function = call.argument(0);
    let run = move |_target: JsValue, this: JsValue, arguments: Array| {
        js::enter(|| {
            let arguments = list(arguments.iter());
            match js::call(&function, &Value::Undefined, &[to_handle(this), arguments]) {
                Ok(value) => Ok(from_value(&value)),
                Err(throw) => Err(from_value(throw.value())),
            }
        })
    };
    let run: Closure<dyn FnMut(JsValue, JsValue, Array) -> Result<JsValue, JsValue>> =
        Closure::new(run);
    // Only a proxy hears of `this` and of every argument.
    let handler = Object::new();
    let run = run.into_js_value();
    let _ = Reflect::set(&handler, &"apply".into(), &run);
    Ok(to_handle(js_sys::Proxy::new(&run, &handler).into()))
}

/// `listen(promise, resolved, rejected)`: calls one of these functions of the program's once a
/// promise of the engine's is settled.
pub fn listen(call: &Call<'_>) -> Completion {
    let promise: Promise = Promise::resolve(&argument(call, 0)).unchecked_into();
    let is_settled = Rc::new(Cell::new(false));
    let on = |function: Value| {
        let is_settled = is_settled.clone();
        let run: Closure<dyn FnMut(JsValue)> = Closure::new(move |value| {
            if !is_settled.replace(true) {
                js::enter(|| js::call(&function, &Value::Undefined, &[to_handle(value)])).ok();
            }
        });
        run.into_js_value()
    };
    let arguments = Array::of2(&on(call.argument(1)), &on(call.argument(2)));
    let then = Reflect::get(&promise, &"then".into());
    result(then.and_then(|then| apply_function(&then, &promise, &arguments)))?;
    Ok(Value::Undefined)
}

/// `headers(object)`: the names and values of a `Headers` in turn.
pub fn headers(call: &Call<'_>) -> Completion {
    let mut found = Vec::new();
    for pair in Array::from(&argument(call, 0)).iter() {
        found.extend(Array::from(&pair).iter());
    }
    Ok(list(found))
}

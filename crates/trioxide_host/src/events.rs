//! `node:events`: `EventEmitter`, and what else waits for events.
//!
//! Its state is where Node has it, in `_events` and other properties, as programs look there and
//! many make emitters of objects of their own.

pub(crate) mod waiting;

use std::cell::{Cell, OnceCell};

use trioxide_ecma::{
    self as js, Attributes, Binding, Call, Completion, ErrorKind, FunctionKind, Object,
    PropertyKey, Symbol, Throw, Value,
};

use crate::{
    errors::{check_boolean, check_function, invalid_type, out_of_range},
    functions::is_function,
    optional,
};

thread_local! {
    /// Whether an emitter captures rejections.
    static CAPTURES: Value = Symbol::new(Some("kCapture".into())).into();
    static SHAPE_MODE: Value = Symbol::new(Some("shapeMode".into())).into();
    static ERROR_MONITOR: Value = Symbol::new(Some("events.errorMonitor".into())).into();
    static REJECTION: Value = js::shared_symbol("nodejs.rejection").into();
    /// How many listeners emitters can have that don't say, without a warning.
    static MOST: Cell<f64> = const { Cell::new(10.0) };
    static ALL_CAPTURE: Cell<bool> = const { Cell::new(false) };
    static ORIGINAL_INIT: OnceCell<Object> = const { OnceCell::new() };
    static ORIGINAL_LISTENER_COUNT: OnceCell<Object> = const { OnceCell::new() };
    static ORIGINAL_EMIT: OnceCell<Object> = const { OnceCell::new() };
    /// What [`init`] assigns.
    static STARTING: &'static js::Run<5> = js::Run::of([
        js::key!("_events"),
        js::key!("_eventsCount"),
        SHAPE_MODE.with(key_of),
        js::key!("_maxListeners"),
        CAPTURES.with(key_of),
    ]);
}

fn key_of(symbol: &Value) -> PropertyKey {
    js::to_property_key(symbol).expect("a Symbol is a key")
}

fn captures() -> Value {
    CAPTURES.with(Clone::clone)
}

/// `EventEmitter.errorMonitor`.
#[cfg(feature = "dgram")]
pub(crate) fn error_monitor() -> Value {
    ERROR_MONITOR.with(Clone::clone)
}

/// Calls a listener once a signal aborts, until what this returns is disposed of.
#[cfg(any(
    feature = "child_process",
    feature = "dgram",
    feature = "readline",
    feature = "test_runner",
    feature = "test_timers"
))]
pub(crate) fn on_abort(signal: &Value, listener: Value) -> Completion {
    let class = class()?.into();
    js::Method::member(&class, js::site!("addAbortListener"))?
        .call(&[signal.clone(), listener], "EventEmitter.addAbortListener")
}

/// `value[Symbol.dispose]()`.
#[cfg(any(
    feature = "child_process",
    feature = "dgram",
    feature = "readline",
    feature = "test_runner",
    feature = "test_timers"
))]
pub(crate) fn dispose(value: &Value) -> Completion {
    let dispose = js::get_v(value, &Symbol::dispose().into())?;
    js::call(&dispose, value, &[])
}

/// `emitter._events`.
macro_rules! events_of {
    ($emitter:expr) => {
        js::get_v_at($emitter, js::site!("_events"))?
    };
}

fn no_events() -> Value {
    Object::create(None).into()
}

/// The function that `once` made a listener from, if it did, or the listener itself.
fn original(listener: &Value) -> Completion {
    let own = js::get_v_at(listener, js::site!("listener"))?;
    Ok(if own.is_nullish() {
        listener.clone()
    } else {
        own
    })
}

fn is_listener(own: &Value, listener: &Value) -> Completion<bool> {
    Ok(js::is_strictly_equal(own, listener)
        || js::is_strictly_equal(&js::get_v_at(own, js::site!("listener"))?, listener))
}

fn check_count(value: &Value, name: &str) -> Completion<f64> {
    let Value::Number(number) = value else {
        return Err(invalid_type(name, "of type number", value));
    };
    let number = number.get();
    if number >= 0.0 {
        Ok(number)
    } else {
        Err(out_of_range(name, ">= 0", value))
    }
}

/// `EventEmitter(options)`: a function and not a class, since older code calls it on objects of its
/// own.
fn construct(call: &Call<'_>) -> Completion {
    let function = call.function.into();
    let made: Value = if call.new_target.is_some() {
        let prototype = js::get_v_at(&function, js::site!("prototype"))?;
        let default = prototype.as_object().cloned().unwrap_or_default();
        Object::create(Some(js::prototype_for(call, &default)?)).into()
    } else {
        call.this.clone()
    };
    start(&made, call.borrowed(0))?;
    Ok(if call.new_target.is_some() {
        made
    } else {
        Value::Undefined
    })
}

/// Does what the constructor does for a new emitter.
pub(crate) fn start(emitter: &Value, options: &Value) -> Completion<()> {
    // `node:domain` replaces it, as in Node.
    let init_fn = js::get_v_at(&class()?.into(), js::site!("init"))?;
    let is_original = ORIGINAL_INIT.with(|cell| init_fn.as_object() == cell.get());
    if is_original {
        return init_emitter(emitter, options);
    }
    js::call(&init_fn, emitter, std::slice::from_ref(options))?;
    Ok(())
}

/// Checks whether `emitter` has at least one listener for `name`, reading `_events` directly when
/// `listenerCount` has not been replaced.
pub(crate) fn has_listener(
    emitter: &Value,
    site: &'static js::Site,
    name: &str,
) -> Completion<bool> {
    let listener_count_fn = js::get_v_at(emitter, js::site!("listenerCount"))?;
    let is_original =
        ORIGINAL_LISTENER_COUNT.with(|cell| listener_count_fn.as_object() == cell.get());
    if !is_original {
        let count = js::call(&listener_count_fn, emitter, &[name.into()])?;
        return js::is_greater_than(&count, 0.0);
    }
    let events = events_of!(emitter);
    if events.is_undefined() {
        return Ok(false);
    }
    let list = js::get_v_at(&events, site)?;
    if list.is_undefined() {
        return Ok(false);
    }
    if is_function(&list) {
        return Ok(true);
    }
    js::is_greater_than(&js::get_v_at(&list, js::site!("length"))?, 0.0)
}

/// `EventEmitter.init`, which makes `this` an emitter.
fn init(call: &Call<'_>) -> Completion {
    init_emitter(call.this, call.borrowed(0))?;
    Ok(Value::Undefined)
}

fn init_emitter(emitter: &Value, options: &Value) -> Completion<()> {
    let starting = STARTING.with(|it| *it);
    let has_most =
        || js::get_v_at(emitter, js::site!("_maxListeners")).map(|own| js::to_boolean(&own));
    // An object without `_events` of its own has none, or those of its prototype.
    if options.is_nullish()
        && js::add_values_at(emitter, starting, || {
            Ok((!has_most()?).then(|| {
                let (count, is_capturing) = (0.into(), ALL_CAPTURE.get().into());
                [
                    no_events(),
                    count,
                    false.into(),
                    Value::Undefined,
                    is_capturing,
                ]
            }))
        })?
    {
        return Ok(());
    }
    let [own_events, own_count, shape_mode, own_most, own_captures] = *starting.sites();
    let events = events_of!(emitter);
    let is_inherited = || -> Completion<bool> {
        let prototype = emitter.as_object().map(Object::get_prototype_of);
        let Some(prototype) = prototype.transpose()?.flatten() else {
            return Ok(false);
        };
        Ok(js::is_strictly_equal(
            &events,
            &events_of!(&prototype.into()),
        ))
    };
    let is_new = events.is_undefined() || is_inherited()?;
    if is_new {
        js::put_value_at(emitter, own_events, no_events())?;
        js::put_value_at(emitter, own_count, 0.into())?;
    }
    js::put_value_at(emitter, shape_mode, (!is_new).into())?;
    if !has_most()? {
        js::put_value_at(emitter, own_most, Value::Undefined)?;
    }
    let mut is_capturing = ALL_CAPTURE.get();
    if !options.is_nullish() {
        let own = js::get_v_at(options, js::site!("captureRejections"))?;
        if js::to_boolean(&own) {
            check_boolean(&own, "options.captureRejections")?;
            is_capturing = true;
        }
    }
    js::put_value_at(emitter, own_captures, is_capturing.into())?;
    Ok(())
}

fn most_listeners(emitter: &Value) -> Completion {
    let own = js::get_v_at(emitter, js::site!("_maxListeners"))?;
    Ok(if own.is_undefined() {
        MOST.get().into()
    } else {
        own
    })
}

fn set_max_listeners(call: &Call<'_>) -> Completion {
    check_count(call.borrowed(0), "setMaxListeners")?;
    js::put_value_at(call.this, js::site!("_maxListeners"), call.argument(0))?;
    Ok(call.this.clone())
}

/// What an `error` that nothing listens for throws.
#[cold]
fn unhandled(error: &Value) -> Throw {
    let thrown = || {
        let class = js::host_global_at(js::site!("Error"))?;
        if js::instanceof_operator(error, &class)? {
            return Ok(Throw::new(error.clone()));
        }
        let message = format!("Unhandled error. ({})", js::inspect(error));
        let wrapped = js::error_object(ErrorKind::Error, &message);
        js::set_error_code(&wrapped, "ERR_UNHANDLED_ERROR")?;
        wrapped.define_value("context", error.clone(), Attributes::ALL);
        Ok(Throw::new(wrapped.into()))
    };
    thrown().unwrap_or_else(|error| error)
}

/// Invokes a listener or snapshot of listeners, lazily materializing `kind` only if rejection
/// capture is needed.
fn invoke_listeners(
    emitter: &Value,
    list: &Value,
    kind: impl FnOnce() -> Value,
    arguments: &[Value],
) -> Completion {
    let mut kind = Some(kind);
    let mut resolved: Option<Value> = None;
    let mut run = |listener: &Value| {
        let result = js::call(listener, emitter, arguments)?;
        // Only an object can be a promise.
        if result.as_object().is_some() && js::to_boolean(&js::get_element(emitter, &captures())?) {
            let name = resolved.get_or_insert_with(|| (kind.take().expect("called once"))());
            capture(emitter, &result, name, arguments)?;
        }
        Ok(())
    };
    if is_function(list) {
        run(list)?;
        return Ok(true.into());
    }
    // They can change it while they run.
    for listener in js::create_list_from_array_like(list)? {
        run(&listener)?;
    }
    Ok(true.into())
}

/// Emits a statically named event using an inline-cached `_events` lookup when `emit` has not been
/// replaced.
pub(crate) fn emit_at(
    emitter: &Value,
    site: &'static js::Site,
    name: &str,
    arguments: &[Value],
) -> Completion {
    let method = js::get_v_at(emitter, js::site!("emit"))?;
    let is_original = ORIGINAL_EMIT.with(|cell| method.as_object() == cell.get());
    if !is_original {
        let mut given = Vec::with_capacity(arguments.len() + 1);
        given.push(Value::String(name.into()));
        given.extend_from_slice(arguments);
        return js::Method::of(method, emitter).call(&given, "stream.emit");
    }
    let events = events_of!(emitter);
    if name == "error" {
        let monitor = ERROR_MONITOR.with(Clone::clone);
        if !events.is_undefined() && !js::get_element(&events, &monitor)?.is_undefined() {
            let mut given = Vec::with_capacity(arguments.len() + 1);
            given.push(monitor);
            given.extend_from_slice(arguments);
            js::Method::member(emitter, js::site!("emit"))?.call(&given, "this.emit")?;
        }
        if events.is_undefined() || js::get_v_at(&events, site)?.is_undefined() {
            return Err(unhandled(arguments.first().unwrap_or(&Value::Undefined)));
        }
    }
    if events.is_undefined() {
        return Ok(false.into());
    }
    let list = js::get_v_at(&events, site)?;
    if list.is_undefined() {
        return Ok(false.into());
    }
    invoke_listeners(emitter, &list, || Value::String(name.into()), arguments)
}

/// `emit(type, ...args)`.
fn emit(call: &Call<'_>) -> Completion {
    let kind = call.borrowed(0);
    let events = events_of!(call.this);
    let arguments = call.arguments.get(1..).unwrap_or_default();
    if js::is_strictly_equal(kind, &js::string!("error")) {
        let monitor = ERROR_MONITOR.with(Clone::clone);
        if !events.is_undefined() && !js::get_element(&events, &monitor)?.is_undefined() {
            let given: Vec<Value> = std::iter::once(monitor)
                .chain(arguments.iter().cloned())
                .collect();
            js::Method::member(call.this, js::site!("emit"))?.call(&given, "this.emit")?;
        }
        if events.is_undefined() || js::get_v_at(&events, js::site!("error"))?.is_undefined() {
            return Err(unhandled(call.borrowed(1)));
        }
    }
    if events.is_undefined() {
        return Ok(false.into());
    }
    let list = js::get_element(&events, kind)?;
    if list.is_undefined() {
        return Ok(false.into());
    }
    invoke_listeners(call.this, &list, || kind.clone(), arguments)
}

/// Has an emitter hear of the rejection of what a listener returned.
fn capture(emitter: &Value, result: &Value, kind: &Value, arguments: &[Value]) -> Completion<()> {
    let attached = js::get_v_at(result, js::site!("then")).and_then(|then| {
        if !is_function(&then) {
            return Ok(Value::Undefined);
        }
        let arguments = js::create_array_from_list(arguments.iter().cloned()).into();
        let rejected = js::function_create(
            FunctionKind::Method,
            &js::key!(""),
            1,
            js::captured([], [emitter, kind, &arguments], []),
            |call| {
                let [emitter, kind, arguments] = call.values();
                let given = [emitter, kind, arguments].map(Value::clone);
                let error = call.argument(0);
                js::next_tick(move || rejected(&given, error));
                Ok(Value::Undefined)
            },
        );
        js::call(&then, result, &[Value::Undefined, rejected.into()])
    });
    if let Err(error) = attached {
        js::Method::member(emitter, js::site!("emit"))?
            .call(&[js::string!("error"), error.into_value()], "that.emit")?;
    }
    Ok(())
}

fn rejected([emitter, kind, arguments]: &[Value; 3], error: Value) -> Completion {
    let own = js::get_element(emitter, &REJECTION.with(Clone::clone))?;
    if is_function(&own) {
        let mut given = vec![error, kind.clone()];
        given.extend(js::create_list_from_array_like(arguments)?);
        return js::call(&own, emitter, &given);
    }
    let captures = captures();
    let was = js::get_element(emitter, &captures)?;
    // An error in a listener for errors isn't one for them again.
    js::put_element(emitter, &captures, false.into())?;
    let emitted = js::Method::member(emitter, js::site!("emit"))
        .and_then(|it| it.call(&[js::string!("error"), error], "ee.emit"));
    js::put_element(emitter, &captures, was)?;
    emitted?;
    Ok(Value::Undefined)
}

/// Adds a listener before or after the others.
fn add(emitter: &Value, kind: &Value, listener: &Value, is_first: bool) -> Completion {
    check_function(listener, "listener")?;
    let mut events = events_of!(emitter);
    if events.is_undefined() {
        events = no_events();
        js::put_value_at(emitter, js::site!("_events"), events.clone())?;
        js::put_value_at(emitter, js::site!("_eventsCount"), 0.into())?;
    } else if !js::get_v_at(&events, js::site!("newListener"))?.is_undefined() {
        let given = [
            js::string!("newListener"),
            kind.clone(),
            original(listener)?,
        ];
        js::Method::member(emitter, js::site!("emit"))?.call(&given, "target.emit")?;
        // A listener may have replaced them.
        events = events_of!(emitter);
    }
    let existing = js::get_element(&events, kind)?;
    if existing.is_undefined() {
        js::put_element(&events, kind, listener.clone())?;
        let count = js::get_v_at(emitter, js::site!("_eventsCount"))?;
        js::put_value_at(emitter, js::site!("_eventsCount"), js::increment(&count)?)?;
        return Ok(emitter.clone());
    }
    let (list, length) = if is_function(&existing) {
        let both = if is_first {
            [listener.clone(), existing]
        } else {
            [existing, listener.clone()]
        };
        let list: Value = js::create_array_from_list(both).into();
        js::put_element(&events, kind, list.clone())?;
        (list, 2.0)
    } else {
        let given = std::slice::from_ref(listener);
        let length = if is_first {
            js::Method::member(&existing, js::site!("unshift"))?.call(given, "existing.unshift")?
        } else {
            js::Method::member(&existing, js::site!("push"))?.call(given, "existing.push")?
        };
        (existing, js::to_number(&length)?)
    };
    let most = js::to_number(&most_listeners(emitter)?)?;
    if most > 0.0 && length > most && !js::to_boolean(&js::get_v_at(&list, js::site!("warned"))?) {
        js::put_value_at(&list, js::site!("warned"), true.into())?;
        warn_of_leak(emitter, kind, length, most)?;
    }
    Ok(emitter.clone())
}

#[cold]
fn warn_of_leak(emitter: &Value, kind: &Value, count: f64, most: f64) -> Completion<()> {
    let class = js::get_v_at(emitter, js::site!("constructor"))?;
    let class = if class.is_nullish() {
        class
    } else {
        js::get_v_at(&class, js::site!("name"))?
    };
    let shown = |value: &Value| match value {
        Value::Symbol(_) => js::inspect(value),
        value => js::to_string(value).map_or_else(|_| js::inspect(value), |it| it.to_string()),
    };
    let message = format!(
        "(node:{}) MaxListenersExceededWarning: Possible EventEmitter memory leak detected. {} {} \
         listeners added to [{}]. MaxListeners is {}. Use emitter.setMaxListeners() to increase \
         limit\n",
        std::process::id(),
        js::number_to_string(count),
        shown(kind),
        shown(&class),
        js::number_to_string(most),
    );
    js::write_standard(true, message.as_bytes());
    Ok(())
}

fn add_listener(call: &Call<'_>) -> Completion {
    add(call.this, call.borrowed(0), call.borrowed(1), false)
}

fn prepend_listener(call: &Call<'_>) -> Completion {
    add(call.this, call.borrowed(0), call.borrowed(1), true)
}

fn once(call: &Call<'_>) -> Completion {
    let given = once_given(call)?;
    js::Method::member(call.this, js::site!("on"))?.call(&given, "this.on")
}

fn prepend_once_listener(call: &Call<'_>) -> Completion {
    let given = once_given(call)?;
    js::Method::member(call.this, js::site!("prependListener"))?
        .call(&given, "this.prependListener")
}

/// What `once(type, listener)` gives `on`: a listener that removes itself and then calls the other.
fn once_given(call: &Call<'_>) -> Completion<[Value; 2]> {
    let (kind, listener) = (call.borrowed(0), call.borrowed(1));
    check_function(listener, "listener")?;
    let is_fired = Binding::new(false.into());
    let wrapped = js::function_create(
        FunctionKind::Method,
        &js::key!("bound onceWrapper"),
        0,
        js::captured([&is_fired], [call.this, kind, listener], []),
        |call| {
            let [is_fired] = call.captures();
            let [emitter, kind, listener] = call.values();
            if js::to_boolean(&is_fired.value()) {
                return Ok(Value::Undefined);
            }
            js::Method::member(emitter, js::site!("removeListener"))?.call(
                &[kind.clone(), call.function.into()],
                "this.target.removeListener",
            )?;
            is_fired.initialize(true.into());
            js::call(listener, emitter, call.arguments)
        },
    )
    .into();
    js::put_value_at(&wrapped, js::site!("listener"), listener.clone())?;
    Ok([kind.clone(), wrapped])
}

fn remove_listener(call: &Call<'_>) -> Completion {
    remove(call.this, call.borrowed(0), call.borrowed(1))?;
    Ok(call.this.clone())
}

fn remove(emitter: &Value, kind: &Value, listener: &Value) -> Completion<()> {
    check_function(listener, "listener")?;
    let events = events_of!(emitter);
    if events.is_undefined() {
        return Ok(());
    }
    let list = js::get_element(&events, kind)?;
    if list.is_undefined() {
        return Ok(());
    }
    let tell = |removed: Value| -> Completion<()> {
        if !js::get_v_at(&events, js::site!("removeListener"))?.is_undefined() {
            let given = [js::string!("removeListener"), kind.clone(), removed];
            js::Method::member(emitter, js::site!("emit"))?.call(&given, "this.emit")?;
        }
        Ok(())
    };
    if is_function(&list) {
        if !is_listener(&list, listener)? {
            return Ok(());
        }
        let count = js::decrement(&js::get_v_at(emitter, js::site!("_eventsCount"))?)?;
        let is_last = js::is_strictly_equal(&count, 0.0);
        js::put_value_at(emitter, js::site!("_eventsCount"), count)?;
        if is_last {
            js::put_value_at(emitter, js::site!("_events"), no_events())?;
            return Ok(());
        }
        js::delete_property(&events, &js::to_property_key(kind)?)?;
        return tell(original(&list)?);
    }
    let own = js::create_list_from_array_like(&list)?;
    let mut index = own.len();
    loop {
        if index == 0 {
            return Ok(());
        }
        index -= 1;
        if is_listener(&own[index], listener)? {
            break;
        }
    }
    if let [first, last] = &own[..] {
        let left = if index == 0 { last } else { first };
        js::put_element(&events, kind, left.clone())?;
    } else if index == 0 {
        js::Method::member(&list, js::site!("shift"))?.call(&[], "list.shift")?;
    } else {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        js::Method::member(&list, js::site!("splice"))?
            .call(&[index.into(), 1.into()], "list.splice")?;
    }
    tell(listener.clone())
}

fn remove_all_listeners(call: &Call<'_>) -> Completion {
    let emitter = call.this;
    let events = events_of!(emitter);
    if events.is_undefined() {
        return Ok(emitter.clone());
    }
    let forget_all = || -> Completion<()> {
        js::put_value_at(emitter, js::site!("_events"), no_events())?;
        js::put_value_at(emitter, js::site!("_eventsCount"), 0.into())
    };
    let kind = call.borrowed(0);
    if js::get_v_at(&events, js::site!("removeListener"))?.is_undefined() {
        // Nothing has to hear of it.
        if call.arguments.is_empty() {
            forget_all()?;
        } else if !js::get_element(&events, kind)?.is_undefined() {
            let count = js::decrement(&js::get_v_at(emitter, js::site!("_eventsCount"))?)?;
            if js::is_strictly_equal(&count, 0.0) {
                js::put_value_at(emitter, js::site!("_events"), no_events())?;
            } else {
                js::delete_property(&events, &js::to_property_key(kind)?)?;
            }
            js::put_value_at(emitter, js::site!("_eventsCount"), count)?;
        }
        return Ok(emitter.clone());
    }
    if call.arguments.is_empty() {
        let keys = events.as_object().map(Object::own_property_keys);
        for key in keys.transpose()?.unwrap_or_default() {
            let key = key.to_value();
            if !js::is_strictly_equal(&key, &js::string!("removeListener")) {
                js::Method::member(emitter, js::site!("removeAllListeners"))?
                    .call(&[key], "this.removeAllListeners")?;
            }
        }
        js::Method::member(emitter, js::site!("removeAllListeners"))?
            .call(&[js::string!("removeListener")], "this.removeAllListeners")?;
        forget_all()?;
        return Ok(emitter.clone());
    }
    for listener in listeners_of(emitter, kind)?.into_iter().rev() {
        js::Method::member(emitter, js::site!("removeListener"))?
            .call(&[kind.clone(), listener], "this.removeListener")?;
    }
    Ok(emitter.clone())
}

/// The listeners of an event, as they were added.
fn listeners_of(emitter: &Value, kind: &Value) -> Completion<Vec<Value>> {
    let events = events_of!(emitter);
    if events.is_undefined() {
        return Ok(Vec::new());
    }
    match js::get_element(&events, kind)? {
        Value::Undefined => Ok(Vec::new()),
        list if is_function(&list) => Ok(vec![list]),
        list => js::create_list_from_array_like(&list),
    }
}

fn listeners(call: &Call<'_>) -> Completion {
    let own = listeners_of(call.this, call.borrowed(0))?;
    let own = own.iter().map(original).collect::<Completion<Vec<_>>>()?;
    Ok(js::create_array_from_list(own).into())
}

fn raw_listeners(call: &Call<'_>) -> Completion {
    Ok(js::create_array_from_list(listeners_of(call.this, call.borrowed(0))?).into())
}

#[expect(
    clippy::cast_precision_loss,
    reason = "nothing has that many listeners"
)]
fn listener_count(call: &Call<'_>) -> Completion {
    let events = events_of!(call.this);
    if events.is_undefined() {
        return Ok(0.into());
    }
    let list = js::get_element(&events, call.borrowed(0))?;
    let listener = call.borrowed(1);
    if list.is_undefined() {
        return Ok(0.into());
    }
    if listener.is_nullish() {
        return if is_function(&list) {
            Ok(1.into())
        } else {
            js::get_v_at(&list, js::site!("length"))
        };
    }
    let mut count = 0_usize;
    for own in listeners_of(call.this, call.borrowed(0))? {
        count += usize::from(is_listener(&own, listener)?);
    }
    Ok((count as f64).into())
}

fn event_names(call: &Call<'_>) -> Completion {
    let count = js::get_v_at(call.this, js::site!("_eventsCount"))?;
    let events = events_of!(call.this);
    let keys = match &events {
        Value::Object(events) if js::is_greater_than(&count, 0.0)? => events.own_property_keys()?,
        _ => Vec::new(),
    };
    Ok(js::create_array_from_list(keys.iter().map(PropertyKey::to_value)).into())
}

/// `EventEmitter.listenerCount(emitter, type)`.
fn listener_count_of(call: &Call<'_>) -> Completion {
    js::Method::member(call.borrowed(0), js::site!("listenerCount"))?
        .call(&[call.argument(1)], "emitter.listenerCount")
}

/// `getEventListeners(target, type)`.
fn get_event_listeners(call: &Call<'_>) -> Completion {
    let own = js::get_v_at(call.borrowed(0), js::site!("listeners"))?;
    if is_function(&own) {
        return js::call(&own, call.borrowed(0), &[call.argument(1)]);
    }
    let found = js::events::target_listeners(call)?;
    if found.is_undefined() {
        return Err(not_an_emitter(call.borrowed(0)));
    }
    Ok(found)
}

fn not_an_emitter(value: &Value) -> Throw {
    invalid_type(
        "emitter",
        "an instance of EventEmitter or EventTarget",
        value,
    )
}

/// `getMaxListeners(target)`.
fn get_max_listeners(call: &Call<'_>) -> Completion {
    let target = call.borrowed(0);
    if !target.is_nullish() {
        let own = js::get_v_at(target, js::site!("getMaxListeners"))?;
        if is_function(&own) {
            return most_listeners(target);
        }
        if !js::events::target_listeners(call)?.is_undefined() {
            return Ok(MOST.get().into());
        }
    }
    Err(not_an_emitter(target))
}

/// `setMaxListeners(n, ...targets)`.
fn set_max_listeners_of(call: &Call<'_>) -> Completion {
    let count = call.argument(0);
    let count = if count.is_undefined() {
        MOST.get().into()
    } else {
        count
    };
    let most = check_count(&count, "setMaxListeners")?;
    if call.arguments.len() < 2 {
        MOST.set(most);
    }
    for target in call.arguments.iter().skip(1) {
        let own = js::get_v_at(target, js::site!("setMaxListeners"))?;
        if is_function(&own) {
            js::call(&own, target, std::slice::from_ref(&count))?;
        }
    }
    Ok(Value::Undefined)
}

/// `EventEmitter.EventEmitterAsyncResource`, which is only there if the program names it.
#[expect(clippy::unnecessary_wraps, reason = "as all functions")]
fn async_resource(_: &Call<'_>) -> Completion {
    Ok(optional::part(&js::text!("events/asyncResource")))
}

const METHODS: &[(&str, &str, u32, js::Code)] = &[
    ("setMaxListeners", "setMaxListeners", 1, set_max_listeners),
    ("getMaxListeners", "getMaxListeners", 0, |call| {
        most_listeners(call.this)
    }),
    ("emit", "emit", 1, emit),
    ("addListener", "addListener", 2, add_listener),
    ("on", "addListener", 2, add_listener),
    ("prependListener", "prependListener", 2, prepend_listener),
    ("once", "once", 2, once),
    (
        "prependOnceListener",
        "prependOnceListener",
        2,
        prepend_once_listener,
    ),
    ("removeListener", "removeListener", 2, remove_listener),
    ("off", "removeListener", 2, remove_listener),
    (
        "removeAllListeners",
        "removeAllListeners",
        1,
        remove_all_listeners,
    ),
    ("listeners", "listeners", 1, listeners),
    ("rawListeners", "rawListeners", 1, raw_listeners),
    ("listenerCount", "listenerCount", 2, listener_count),
    ("eventNames", "eventNames", 0, event_names),
];

/// `EventEmitter`, which is what `node:events` exports.
pub(crate) fn class() -> Completion<Object> {
    Ok(crate::exports!(make_class()?))
}

/// `EventEmitter`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(class()?.into())
}

fn make_class() -> Completion<Object> {
    let (class, prototype) = js::native_class("EventEmitter", 1, None, construct)?;
    let is_writable = Attributes {
        writable: true,
        ..Attributes::NONE
    };
    class.define_value("prototype", &prototype, is_writable);
    prototype.define_value("_events", Value::Undefined, Attributes::ALL);
    prototype.define_value("_eventsCount", 0, Attributes::ALL);
    prototype.define_value("_maxListeners", Value::Undefined, Attributes::ALL);
    let mut last = Value::Undefined;
    for (name, own_name, length, code) in METHODS {
        // `on` and `off` are the same functions as what comes before them.
        if name == own_name {
            last = js::native_method(*own_name, *length, *code);
            if *name == "listenerCount"
                && let Some(object) = last.as_object()
            {
                ORIGINAL_LISTENER_COUNT.with(|cell| {
                    let _ = cell.set(object.clone());
                });
            }
            if *name == "emit"
                && let Some(object) = last.as_object()
            {
                ORIGINAL_EMIT.with(|cell| {
                    let _ = cell.set(object.clone());
                });
            }
        }
        prototype.define_value(*name, last.clone(), Attributes::ALL);
    }
    class.define_functions(&[
        ("addAbortListener", 2, waiting::add_abort_listener),
        ("once", 2, waiting::once),
        ("on", 2, waiting::on),
        ("getEventListeners", 2, get_event_listeners),
        ("getMaxListeners", 1, get_max_listeners),
    ]);
    // These have no name of their own in Node.
    let unnamed: [(&str, u32, js::Code); 3] = [
        ("listenerCount", 2, listener_count_of),
        ("init", 1, init),
        ("setMaxListeners", 0, set_max_listeners_of),
    ];
    for (key, length, code) in unnamed {
        let method = js::native_method("", length, code);
        if key == "init"
            && let Some(object) = method.as_object()
        {
            ORIGINAL_INIT.with(|cell| {
                let _ = cell.set(object.clone());
            });
        }
        class.define_value(key, method, Attributes::ALL);
    }
    class.define_value("EventEmitter", &class, Attributes::ALL);
    class.define_value("usingDomains", false, Attributes::ALL);
    class.define_value(
        "captureRejectionSymbol",
        REJECTION.with(Clone::clone),
        Attributes::ALL,
    );
    class.define_value(
        "errorMonitor",
        ERROR_MONITOR.with(Clone::clone),
        Attributes::ALL,
    );
    let is_shown = Attributes {
        configurable: false,
        ..Attributes::ALL
    };
    class.define_accessor(
        "captureRejections",
        |_| Ok(ALL_CAPTURE.get().into()),
        Some(|call| {
            let value = call.borrowed(0);
            check_boolean(value, "EventEmitter.captureRejections")?;
            ALL_CAPTURE.set(js::to_boolean(value));
            Ok(Value::Undefined)
        }),
        is_shown,
    );
    class.define_accessor(
        "defaultMaxListeners",
        |_| Ok(MOST.get().into()),
        Some(|call| {
            MOST.set(check_count(call.borrowed(0), "defaultMaxListeners")?);
            Ok(Value::Undefined)
        }),
        is_shown,
    );
    class.define_accessor("EventEmitterAsyncResource", async_resource, None, is_shown);
    Ok(class)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_uses_fast_path_unless_init_is_patched() {
        let class_obj = class().unwrap();
        let emitter: Value =
            js::evaluate_new(&class_obj.clone().into(), &[], "EventEmitter").unwrap();
        let events = js::get_v_at(&emitter, js::site!("_events")).unwrap();
        assert!(events.as_object().is_some());

        let saved_init = js::get_v_at(&class_obj.clone().into(), js::site!("init")).unwrap();
        let patched = js::native_closure("init", |call| {
            js::put_value_at(call.this, js::site!("_patched"), true.into())?;
            Ok(Value::Undefined)
        });
        class_obj.define_value("init", patched, Attributes::ALL);
        let other: Value = Object::new().into();
        start(&other, &Value::Undefined).unwrap();
        assert!(js::to_boolean(
            &js::get_v_at(&other, js::site!("_patched")).unwrap()
        ));
        class_obj.define_value("init", saved_init, Attributes::ALL);
    }

    #[test]
    fn has_listener_handles_unpatched_and_patched_listener_count() {
        let class_obj = class().unwrap();
        let emitter: Value = js::evaluate_new(&class_obj.into(), &[], "EventEmitter").unwrap();
        let site = js::site!("upgrade");
        assert!(!has_listener(&emitter, site, "upgrade").unwrap());

        let first = js::native_closure("first", |_| Ok(Value::Undefined));
        js::Method::member(&emitter, js::site!("on"))
            .unwrap()
            .call(&[js::string!("upgrade"), first.clone()], "emitter.on")
            .unwrap();
        assert!(has_listener(&emitter, site, "upgrade").unwrap());

        let second = js::native_closure("second", |_| Ok(Value::Undefined));
        js::Method::member(&emitter, js::site!("on"))
            .unwrap()
            .call(&[js::string!("upgrade"), second], "emitter.on")
            .unwrap();
        assert!(has_listener(&emitter, site, "upgrade").unwrap());

        // Patch listenerCount on this instance to return 0 even though listeners exist.
        let patched = js::native_closure("listenerCount", |_| Ok(0.into()));
        js::put_value_at(&emitter, js::site!("listenerCount"), patched).unwrap();
        assert!(!has_listener(&emitter, site, "upgrade").unwrap());
        let _ = first;
    }

    #[test]
    fn emit_at_fast_path_and_patched_override() {
        use std::rc::Rc;

        let class_obj = class().unwrap();
        let emitter: Value = js::evaluate_new(&class_obj.into(), &[], "EventEmitter").unwrap();
        let data_site = js::site!("data");
        assert!(!js::to_boolean(
            &emit_at(&emitter, data_site, "data", &[]).unwrap()
        ));

        let seen: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
        let seen_one = seen.clone();
        let emitter_for_one = emitter.clone();
        let first = js::native_closure("first", move |call| {
            assert!(js::is_strictly_equal(call.this, &emitter_for_one));
            seen_one
                .borrow_mut()
                .push(format!("1:{}", js::inspect(call.borrowed(0))));
            Ok(Value::Undefined)
        });
        js::Method::member(&emitter, js::site!("on"))
            .unwrap()
            .call(&[js::string!("data"), first.clone()], "emitter.on")
            .unwrap();
        assert!(js::to_boolean(
            &emit_at(&emitter, data_site, "data", &[42.into()]).unwrap()
        ));
        assert_eq!(seen.borrow().as_slice(), ["1:42"]);

        // Two listeners where the first removes the second during emit: both still run once.
        let second_holder: Rc<std::cell::RefCell<Value>> = Rc::default();
        let seen_two = seen.clone();
        let second = js::native_closure("second", move |call| {
            seen_two
                .borrow_mut()
                .push(format!("2:{}", js::inspect(call.borrowed(0))));
            Ok(Value::Undefined)
        });
        *second_holder.borrow_mut() = second.clone();

        let seen_remover = seen.clone();
        let emitter_for_remover = emitter.clone();
        let remover = js::native_closure("remover", move |call| {
            seen_remover
                .borrow_mut()
                .push(format!("r:{}", js::inspect(call.borrowed(0))));
            let target = second_holder.borrow().clone();
            js::Method::member(&emitter_for_remover, js::site!("removeListener"))?
                .call(&[js::string!("data"), target], "emitter.removeListener")?;
            Ok(Value::Undefined)
        });
        js::Method::member(&emitter, js::site!("off"))
            .unwrap()
            .call(&[js::string!("data"), first], "emitter.off")
            .unwrap();
        js::Method::member(&emitter, js::site!("on"))
            .unwrap()
            .call(&[js::string!("data"), remover], "emitter.on")
            .unwrap();
        js::Method::member(&emitter, js::site!("on"))
            .unwrap()
            .call(&[js::string!("data"), second], "emitter.on")
            .unwrap();
        seen.borrow_mut().clear();
        assert!(js::to_boolean(
            &emit_at(&emitter, data_site, "data", &[7.into()]).unwrap()
        ));
        assert_eq!(seen.borrow().as_slice(), ["r:7", "2:7"]);
        seen.borrow_mut().clear();
        assert!(js::to_boolean(
            &emit_at(&emitter, data_site, "data", &[8.into()]).unwrap()
        ));
        assert_eq!(seen.borrow().as_slice(), ["r:8"]);

        // Error without listener throws ERR_UNHANDLED_ERROR; errorMonitor runs before error listener.
        let error_site = js::site!("error");
        let err = emit_at(&emitter, error_site, "error", &[js::string!("boom")]).unwrap_err();
        let code = js::get_v_at(&err.into_value(), js::site!("code")).unwrap();
        assert!(js::is_text(&code, "ERR_UNHANDLED_ERROR"));

        let order: Rc<std::cell::RefCell<Vec<&'static str>>> = Rc::default();
        let order_monitor = order.clone();
        let monitor_fn = js::native_closure("monitor", move |_| {
            order_monitor.borrow_mut().push("monitor");
            Ok(Value::Undefined)
        });
        let monitor_sym = ERROR_MONITOR.with(Clone::clone);
        js::Method::member(&emitter, js::site!("on"))
            .unwrap()
            .call(&[monitor_sym, monitor_fn], "emitter.on")
            .unwrap();
        let order_err = order.clone();
        let err_fn = js::native_closure("err", move |_| {
            order_err.borrow_mut().push("error");
            Ok(Value::Undefined)
        });
        js::Method::member(&emitter, js::site!("on"))
            .unwrap()
            .call(&[js::string!("error"), err_fn], "emitter.on")
            .unwrap();
        assert!(js::to_boolean(
            &emit_at(&emitter, error_site, "error", &[js::string!("boom")]).unwrap()
        ));
        assert_eq!(order.borrow().as_slice(), ["monitor", "error"]);

        // Overriding emit on the instance delegates with [name, ...args].
        let got: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
        let got_inner = got.clone();
        let patched = js::native_closure("emit", move |call| {
            got_inner.borrow_mut().push(format!(
                "{}:{}",
                js::inspect(call.borrowed(0)),
                js::inspect(call.borrowed(1))
            ));
            Ok(false.into())
        });
        js::put_value_at(&emitter, js::site!("emit"), patched).unwrap();
        assert!(!js::to_boolean(
            &emit_at(&emitter, data_site, "data", &[99.into()]).unwrap()
        ));
        assert_eq!(got.borrow().as_slice(), ["'data':99"]);
    }
}

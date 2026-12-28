//! The classes of `node:stream`, and what else it exports.
//!
//! Their constructors are functions and not classes, as in Node, since older code calls them on
//! objects of its own.

use std::{cell::OnceCell, rc::Rc};

use trioxide_ecma::{
    self as js, Attributes, Binding, Call, Code, Completion, Deferred, FunctionKind, Object,
    Symbol, Value,
};

use super::{
    ReadableState, WritableState, fail, failures, finished, iterate, legacy, operators, pipe,
    pipeline, readable, readable_of, state, writable, writable_of,
};
use crate::{
    buffer::Encoding,
    errors::{self, MAX_SAFE_INTEGER, check_integer, invalid_value},
    events,
    functions::is_function,
    optional::required_part,
};

/// A constructor and its prototype.
pub(crate) struct Class {
    pub(crate) constructor: Object,
    pub(crate) prototype: Object,
}

/// The classes, which each thread has once.
pub(crate) struct Classes {
    stream: Class,
    pub(crate) readable: Class,
    pub(crate) writable: Class,
    pub(crate) duplex: Class,
    transform: Class,
    pub(super) pass_through: Class,
    duplex_side: Class,
    /// `EventEmitter.prototype.listenerCount`
    pub(super) listener_count: Value,
    /// The listener of transforms for `prefinish`.
    on_prefinish: Value,
    /// What transforms finish with, unless a program replaces it.
    finish_transform: Value,
}

thread_local! {
    static CLASSES: OnceCell<Rc<Classes>> = const { OnceCell::new() };
    /// What a stream emits once it is constructed.
    static CONSTRUCTED: Value = Symbol::new(Some("kConstruct".into())).into();
    /// The other stream of a pair, and the callback of what was written to that.
    static OTHER: Symbol = Symbol::new(Some("kOtherSide".into()));
    static WRITTEN: Symbol = Symbol::new(Some("Callback".into()));
}

pub(crate) fn classes() -> Completion<Rc<Classes>> {
    if let Some(classes) = CLASSES.with(|own| own.get().cloned()) {
        return Ok(classes);
    }
    let made = Rc::new(make_classes()?);
    Ok(CLASSES.with(|own| own.get_or_init(|| made).clone()))
}

/// Whether a value is one of the instances of a class.
fn is_a(value: &Value, class: &Class) -> Completion<bool> {
    let Value::Object(object) = value else {
        return Ok(false);
    };
    let mut next = object.get_prototype_of()?;
    while let Some(own) = next {
        if own == class.prototype {
            return Ok(true);
        }
        next = own.get_prototype_of()?;
    }
    Ok(false)
}

/// Runs a constructor for a new object, or for `this` if that is one of its instances already.
pub(crate) fn constructed_by(
    call: &Call<'_>,
    class: &Class,
    start: impl FnOnce(&Value, &Value) -> Completion<()>,
) -> Completion {
    if call.new_target.is_none() && is_a(call.this, class)? {
        start(call.this, call.borrowed(0))?;
        return Ok(Value::Undefined);
    }
    let made = Object::create(Some(js::prototype_for(call, &class.prototype)?)).into();
    start(&made, call.borrowed(0))?;
    Ok(made)
}

/// `Stream(options)`, the parent of all streams.
fn construct_stream(call: &Call<'_>) -> Completion {
    let made = if call.new_target.is_some() {
        let prototype = js::prototype_for(call, &classes()?.stream.prototype)?;
        Object::create(Some(prototype)).into()
    } else {
        call.this.clone()
    };
    events::start(&made, call.borrowed(0))?;
    Ok(if call.new_target.is_some() {
        made
    } else {
        Value::Undefined
    })
}

/// Lets functions in the options of a stream be its methods.
macro_rules! take_methods {
    ($stream:expr, $options:expr, $($name:literal as $own:literal),*) => {$({
        let given = js::get_v_at($options, js::site!($name))?;
        if is_function(&given) {
            js::put_value_at($stream, js::site!($own), given)?;
        }
    })*};
}

/// Destroys a stream once the `signal` of its options aborts.
fn take_signal(stream: &Value, options: &Value) -> Completion<()> {
    let signal = js::get_v_at(options, js::site!("signal"))?;
    if js::to_boolean(&signal) {
        pipeline::abort_with(&signal, stream)?;
    }
    Ok(())
}

fn set_readable_state(stream: &Value, options: &Value, is_duplex: bool) -> Completion<()> {
    let state = ReadableState::create(options, is_duplex)?;
    js::put_value_at(stream, js::site!("_readableState"), js::face(&state).into())
}

fn set_writable_state(stream: &Value, options: &Value, is_duplex: bool) -> Completion<()> {
    let state = WritableState::create(options, is_duplex)?;
    js::put_value_at(stream, js::site!("_writableState"), js::face(&state).into())
}

fn construct_readable(call: &Call<'_>) -> Completion {
    let classes = classes()?;
    constructed_by(call, &classes.readable, |stream, options| {
        let is_duplex = is_a(stream, &classes.duplex)?;
        start_readable_side(stream, options, is_duplex)
    })
}

fn start_readable_side(stream: &Value, options: &Value, is_duplex: bool) -> Completion<()> {
    set_readable_state(stream, options, is_duplex)?;
    if !options.is_nullish() {
        take_methods!(stream, options, "read" as "_read", "destroy" as "_destroy");
        take_methods!(stream, options, "construct" as "_construct");
        if !is_duplex {
            take_signal(stream, options)?;
        }
    }
    events::start(stream, options)?;
    construct_later(stream, "", |call| {
        let [stream] = call.values();
        readable::continue_reading(stream)?;
        Ok(Value::Undefined)
    })
}

/// Does what the constructor of `Readable` does for a new stream.
#[cfg(any(feature = "fs_streams", feature = "http1", feature = "test_runner"))]
pub(crate) fn start_readable(stream: &Value, options: &Value) -> Completion<()> {
    start_readable_side(stream, options, false)
}

/// Does what `Readable` does when only `highWaterMark` is given, avoiding an options object so
/// `events::start` stays on its nullish fast path.
#[cfg(feature = "http1")]
pub(crate) fn start_readable_with_mark(stream: &Value, mark: &Value) -> Completion<()> {
    let state = ReadableState::create_with_mark(mark)?;
    js::put_value_at(stream, js::site!("_readableState"), js::face(&state).into())?;
    events::start(stream, &Value::Undefined)?;
    construct_later(stream, "", |call| {
        let [stream] = call.values();
        readable::continue_reading(stream)?;
        Ok(Value::Undefined)
    })
}

/// `Stream`.
#[cfg(any(feature = "http1", feature = "test_runner"))]
pub(crate) fn stream_class() -> Completion<Object> {
    Ok(classes()?.stream.constructor.clone())
}

/// `Readable`.
#[cfg(any(
    feature = "fs_streams",
    feature = "http1",
    feature = "process_input",
    feature = "test_runner",
    feature = "worker_stdio"
))]
pub(crate) fn readable_class() -> Completion<Object> {
    Ok(classes()?.readable.constructor.clone())
}

fn construct_writable(call: &Call<'_>) -> Completion {
    let classes = classes()?;
    constructed_by(call, &classes.writable, |stream, options| {
        let is_duplex = is_a(stream, &classes.duplex)?;
        start_writable(stream, options, is_duplex)
    })
}

/// The constructor of `Writable`, which older code also calls on duplex streams.
fn construct_writable_any(call: &Call<'_>) -> Completion {
    if call.new_target.is_none() && is_a(call.this, &classes()?.duplex)? {
        start_writable(call.this, call.borrowed(0), true)?;
        return Ok(Value::Undefined);
    }
    construct_writable(call)
}

fn start_writable(stream: &Value, options: &Value, is_duplex: bool) -> Completion<()> {
    set_writable_state(stream, options, is_duplex)?;
    if !options.is_nullish() {
        take_methods!(stream, options, "write" as "_write", "writev" as "_writev");
        take_methods!(stream, options, "destroy" as "_destroy", "final" as "_final");
        take_methods!(stream, options, "construct" as "_construct");
        take_signal(stream, options)?;
    }
    events::start(stream, options)?;
    construct_later(stream, "", |call| {
        let [stream] = call.values();
        writable::keep_writing(stream)?;
        Ok(Value::Undefined)
    })
}

/// `Writable`.
#[cfg(any(
    feature = "crypto_streams",
    feature = "fs_streams",
    feature = "process_output"
))]
pub(crate) fn writable_class() -> Completion<Object> {
    Ok(classes()?.writable.constructor.clone())
}

/// Does what the constructor of `Writable` does for a new stream.
#[cfg(any(feature = "fs_streams", feature = "process_output"))]
pub(crate) fn start_writable_side(stream: &Value, options: &Value) -> Completion<()> {
    start_writable(stream, options, false)
}

fn construct_duplex(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.duplex, start_duplex)
}

/// `Duplex`.
#[cfg(feature = "net")]
pub(crate) fn duplex() -> Completion<Object> {
    Ok(classes()?.duplex.constructor.clone())
}

/// `Transform`.
#[cfg(any(
    feature = "compression",
    feature = "crypto_streams",
    feature = "test_runner"
))]
pub(crate) fn transform() -> Completion<Object> {
    Ok(classes()?.transform.constructor.clone())
}

/// Does what the constructor of `Duplex` does for a new stream.
pub(crate) fn start_duplex(stream: &Value, options: &Value) -> Completion<()> {
    let is_false = |value: Completion| Ok(js::is_strictly_equal(&value?, false));
    let has_options = !options.is_nullish();
    let half_open = !has_options || !is_false(js::get_v_at(options, js::site!("allowHalfOpen")))?;
    js::put_value_at(stream, js::site!("allowHalfOpen"), half_open.into())?;
    set_readable_state(stream, options, true)?;
    set_writable_state(stream, options, true)?;
    if has_options {
        if is_false(js::get_v_at(options, js::site!("readable")))?
            && let Some(state) = readable_of!(stream)
        {
            state.readable.set(false);
            state.ended.set(true);
            state.end_emitted.set(true);
        }
        if is_false(js::get_v_at(options, js::site!("writable")))?
            && let Some(state) = writable_of!(stream)
        {
            state.writable.set(false);
            state.ending.set(true);
            state.ended.set(true);
            state.finished.set(true);
        }
        take_methods!(stream, options, "read" as "_read", "write" as "_write");
        take_methods!(stream, options, "writev" as "_writev", "destroy" as "_destroy");
        take_methods!(stream, options, "final" as "_final", "construct" as "_construct");
        take_signal(stream, options)?;
    }
    events::start(stream, options)?;
    construct_later(stream, "", |call| {
        let [stream] = call.values();
        readable::continue_reading(stream)?;
        writable::keep_writing(stream)?;
        Ok(Value::Undefined)
    })
}

fn construct_transform(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.transform, start_transform)
}

/// Does what the constructor of `Transform` does for a new stream.
pub(crate) fn start_transform(stream: &Value, options: &Value) -> Completion<()> {
    let classes = classes()?;
    let mut given = options.clone();
    if !options.is_nullish() {
        let mut mark = js::get_v_at(options, js::site!("readableHighWaterMark"))?;
        if mark.is_nullish() {
            mark = js::get_v_at(options, js::site!("highWaterMark"))?;
        }
        if js::is_strictly_equal(&mark, 0.0) {
            // One that keeps nothing for its reader keeps nothing for its writer either, unless it
            // is told to.
            let mut writable = js::get_v_at(options, js::site!("writableHighWaterMark"))?;
            if !js::to_boolean(&writable) {
                writable = 0.into();
            }
            let own = Object::new();
            js::copy_data_properties(&own, options, &[])?;
            own.define_value("writableHighWaterMark", writable, Attributes::ALL);
            given = own.into();
        }
    }
    start_duplex(stream, &given)?;
    // It reads only once it has written.
    if let Some(state) = readable_of!(stream) {
        state.sync.set(false);
    }
    if !options.is_nullish() {
        take_methods!(stream, options, "transform" as "_transform", "flush" as "_flush");
    }
    js::Method::member(stream, js::site!("on"))?.call(
        &[js::string!("prefinish"), classes.on_prefinish.clone()],
        "this.on",
    )?;
    Ok(())
}

fn construct_pass_through(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.pass_through, start_transform)
}

/// Runs `_construct`, if a stream has one, before anything else, and then `callback`, which gets the
/// stream as what it captured.
fn construct_later(stream: &Value, name: &str, callback: Code) -> Completion<()> {
    if !is_function(&js::get_v_at(stream, js::site!("_construct"))?) {
        return Ok(());
    }
    let is_constructed = CONSTRUCTED.with(Clone::clone);
    let count = js::Method::member(stream, js::site!("listenerCount"))?.call(
        std::slice::from_ref(&is_constructed),
        "stream.listenerCount",
    )?;
    if let Some(state) = readable_of!(stream) {
        state.constructed.set(false);
    }
    if let Some(state) = writable_of!(stream) {
        state.constructed.set(false);
    }
    let captured = js::captured([], [stream], []);
    let callback = js::function_create(FunctionKind::Method, &name.into(), 0, captured, callback);
    js::Method::member(stream, js::site!("once"))?
        .call(&[is_constructed, callback.into()], "stream.once")?;
    if !js::is_strictly_equal(&count, 0.0) {
        return Ok(());
    }
    let stream = stream.clone();
    js::next_tick(move || {
        let is_called = Binding::new(false.into());
        let done = js::function_create(
            FunctionKind::Method,
            &js::key!(""),
            1,
            js::captured([&is_called], [&stream], []),
            |call| {
                let ([is_called], [stream]) = (call.captures(), call.values());
                let (is_called, stream) = (is_called.clone(), stream.clone());
                let error = call.argument(0);
                js::next_tick(move || on_constructed(&stream, &is_called, error));
                Ok(Value::Undefined)
            },
        );
        let started = js::Method::member(&stream, js::site!("_construct"))?
            .call(&[done.into()], "stream._construct");
        if let Err(error) = started {
            js::next_tick(move || on_constructed(&stream, &is_called, error.into_value()));
        }
        Ok(Value::Undefined)
    });
    Ok(())
}

fn on_constructed(stream: &Value, is_called: &Binding, error: Value) -> Completion {
    if js::to_boolean(&is_called.value()) {
        let error = if error.is_nullish() {
            failures::called_twice().into_value()
        } else {
            error
        };
        fail(stream, error, false)?;
        return Ok(Value::Undefined);
    }
    is_called.initialize(true.into());
    let (readable, writable) = (readable_of!(stream), writable_of!(stream));
    if let Some(state) = &readable {
        state.constructed.set(true);
    }
    if let Some(state) = &writable {
        state.constructed.set(true);
    }
    let is_destroyed = match (&writable, &readable) {
        (Some(state), _) => state.destroyed.get(),
        (None, Some(state)) => state.destroyed.get(),
        (None, None) => false,
    };
    let is_constructed = CONSTRUCTED.with(Clone::clone);
    let emit = js::Method::member(stream, js::site!("emit"))?;
    if is_destroyed {
        emit.call(&[is_constructed, error], "stream.emit")?;
    } else if js::to_boolean(&error) {
        fail(stream, error, true)?;
    } else {
        emit.call(&[is_constructed], "stream.emit")?;
    }
    Ok(Value::Undefined)
}

/// A getter for a part of a state. Without `or`, the stream has to have the state.
macro_rules! part {
    ($state:literal, $part:literal) => {
        |call: &Call<'_>| {
            let state = js::get_v_at(call.this, js::site!($state))?;
            js::get_v_at(&state, js::site!($part))
        }
    };
    ($state:literal, $part:literal or $otherwise:expr) => {
        |call: &Call<'_>| {
            let state = js::get_v_at(call.this, js::site!($state))?;
            if js::to_boolean(&state) {
                js::get_v_at(&state, js::site!($part))
            } else {
                Ok(Value::from($otherwise))
            }
        }
    };
}

/// A setter for a part of a state that is a Boolean.
macro_rules! set_part {
    ($state:literal, $part:literal) => {
        |call: &Call<'_>| {
            let state = js::get_v_at(call.this, js::site!($state))?;
            if js::to_boolean(&state) {
                let value = js::to_boolean(call.borrowed(0)).into();
                js::put_value_at(&state, js::site!($part), value)?;
            }
            Ok(Value::Undefined)
        }
    };
}

/// A getter and a setter, by the name of their property.
type Accessors = [(&'static str, Code, Option<Code>)];

fn define_accessors(target: &Object, accessors: &Accessors) {
    for (name, get, set) in accessors {
        target.define_accessor(*name, *get, *set, Attributes::HIDDEN);
    }
}

/// Defines methods, which mostly have no name of their own in Node.
fn define_methods(target: &Object, methods: &[(&str, &str, u32, Code)]) {
    for (key, name, length, code) in methods {
        target.define_value(
            *key,
            js::native_method(*name, *length, *code),
            Attributes::ALL,
        );
    }
}

/// Gives a property of an object a second name.
fn alias(target: &Object, name: &str, other: &str) -> Completion<()> {
    let own = js::get_v(&target.into(), &name.into())?;
    target.define_value(other, own, Attributes::ALL);
    Ok(())
}

/// `_destroy(error, callback)` of streams that have nothing to do.
fn destroy_nothing(call: &Call<'_>) -> Completion {
    js::call(call.borrowed(1), &Value::Undefined, &[call.argument(0)])?;
    Ok(Value::Undefined)
}

/// What streams do with what a listener's promise is rejected with.
fn destroy_with(call: &Call<'_>) -> Completion {
    js::Method::member(call.this, js::site!("destroy"))?
        .call(&[call.argument(0)], "this.destroy")?;
    Ok(Value::Undefined)
}

/// Destroys a stream, and returns a promise for when it is closed. `is_ours` says whether an error
/// it closes with is only that it was destroyed.
fn dispose(
    stream: &Value,
    is_done: Completion,
    is_ours: fn(&Value, &Value) -> Completion<bool>,
) -> Completion {
    let mut error = Value::Undefined;
    if !js::to_boolean(&js::get_v_at(stream, js::site!("destroyed"))?) {
        error = if js::to_boolean(&is_done?) {
            Value::Null
        } else {
            errors::abort_error(None)?
        };
        js::Method::member(stream, js::site!("destroy"))?
            .call(std::slice::from_ref(&error), "this.destroy")?;
    }
    let promise = Deferred::default();
    let result = promise.promise();
    let callback = js::native_closure("", move |call| {
        let reason = call.borrowed(0);
        if js::to_boolean(reason) && !is_ours(reason, &error)? {
            promise.reject(reason.clone());
        } else {
            promise.resolve(Value::Null);
        }
        Ok(Value::Undefined)
    });
    finished::finished_any(stream, &Value::Undefined, &callback)?;
    Ok(result)
}

fn dispose_readable(call: &Call<'_>) -> Completion {
    let is_done = js::get_v_at(call.this, js::site!("readableEnded"));
    dispose(call.this, is_done, |reason, error| {
        Ok(js::is_strictly_equal(reason, error))
    })
}

fn dispose_writable(call: &Call<'_>) -> Completion {
    let is_done = js::get_v_at(call.this, js::site!("writableFinished"));
    dispose(call.this, is_done, |reason, _| {
        let name = js::get_v_at(reason, js::site!("name"))?;
        Ok(js::is_text(&name, "AbortError"))
    })
}

/// `Stream.prototype.removeListener` of readable streams.
fn remove_listener(call: &Call<'_>) -> Completion {
    let own = js::get_v_at(
        &(&classes()?.stream.prototype).into(),
        js::site!("removeListener"),
    )?;
    let result = js::call(&own, call.this, call.arguments)?;
    if js::is_text(call.borrowed(0), "readable") {
        readable::update_later(call.this);
    }
    Ok(result)
}

fn remove_all_listeners(call: &Call<'_>) -> Completion {
    let parent = (&classes()?.stream.prototype).into();
    let own = js::get_v_at(&parent, js::site!("removeAllListeners"))?;
    let result = js::call(&own, call.this, call.arguments)?;
    if call.borrowed(0).is_undefined() || js::is_text(call.borrowed(0), "readable") {
        readable::update_later(call.this);
    }
    Ok(result)
}

/// `setDefaultEncoding(encoding)`.
fn set_default_encoding(call: &Call<'_>) -> Completion {
    let given = call.borrowed(0);
    let name = match given {
        Value::String(_) => js::Method::member(given, js::site!("toLowerCase"))?
            .call(&[], "encoding.toLowerCase")?,
        other => other.clone(),
    };
    if Encoding::of_name(&name).is_none() {
        return Err(failures::unknown_encoding(given));
    }
    let state = js::get_v_at(call.this, js::site!("_writableState"))?;
    js::put_value_at(&state, js::site!("defaultEncoding"), name)?;
    Ok(call.this.clone())
}

/// `_write` of streams that only have `_writev`, if they do.
fn write_with_writev(call: &Call<'_>) -> Completion {
    if !js::to_boolean(&js::get_v_at(call.this, js::site!("_writev"))?) {
        return Err(failures::not_implemented("_write()"));
    }
    let chunk = js::object_literal(
        js::literal![js::key!("chunk"), js::key!("encoding")],
        [call.argument(0), call.argument(1)],
    );
    let chunks = js::create_array_from_list([chunk.into()]).into();
    js::Method::member(call.this, js::site!("_writev"))?
        .call(&[chunks, call.argument(2)], "this._writev")?;
    Ok(Value::Undefined)
}

/// `Writable[Symbol.hasInstance](value)`: duplex streams count too.
fn has_writable_instance(call: &Call<'_>) -> Completion {
    if js::ordinary_has_instance(call.this, call.borrowed(0))? {
        return Ok(true.into());
    }
    let is_own = call.this.as_object() == Some(&classes()?.writable.constructor);
    let value = call.borrowed(0);
    Ok((is_own && !value.is_nullish() && writable_of!(value).is_some()).into())
}

/// `_final(callback)` of transforms, which lets them flush.
fn finish_transform(call: &Call<'_>) -> Completion {
    let (stream, callback) = (call.this, call.borrowed(0));
    let finish = |stream: &Value, callback: &Value| -> Completion {
        js::Method::member(stream, js::site!("push"))?.call(&[Value::Null], "this.push")?;
        if js::to_boolean(callback) {
            js::call(callback, &Value::Undefined, &[])?;
        }
        Ok(Value::Undefined)
    };
    let flush = js::get_v_at(stream, js::site!("_flush"))?;
    if !is_function(&flush) || js::to_boolean(&js::get_v_at(stream, js::site!("destroyed"))?) {
        return finish(stream, callback);
    }
    let flushed = js::function_create(
        FunctionKind::Method,
        &js::key!(""),
        2,
        js::captured([], [stream, callback], []),
        |call| {
            let [stream, callback] = call.values();
            let error = call.borrowed(0);
            if js::to_boolean(error) {
                let error = std::slice::from_ref(error);
                if js::to_boolean(callback) {
                    js::call(callback, &Value::Undefined, error)?;
                } else {
                    js::Method::member(stream, js::site!("destroy"))?
                        .call(error, "this.destroy")?;
                }
                return Ok(Value::Undefined);
            }
            let push = js::Method::member(stream, js::site!("push"))?;
            if !call.borrowed(1).is_nullish() {
                push.call(&[call.argument(1)], "this.push")?;
            }
            push.call(&[Value::Null], "this.push")?;
            if js::to_boolean(callback) {
                js::call(callback, &Value::Undefined, &[])?;
            }
            Ok(Value::Undefined)
        },
    );
    js::call(&flush, stream, &[flushed.into()])?;
    Ok(Value::Undefined)
}

/// What transforms do when they are about to finish, which `_final` did unless it was replaced.
fn on_prefinish(call: &Call<'_>) -> Completion {
    let classes = classes()?;
    let own = js::get_v_at(call.this, js::site!("_final"))?;
    if !js::is_strictly_equal(&own, &classes.finish_transform) {
        js::call(&classes.finish_transform, call.this, &[])?;
    }
    Ok(Value::Undefined)
}

/// A static method that a part of `node:stream` has that is only there if the program names it.
macro_rules! of_part {
    ($part:literal, $api:literal, $name:literal) => {
        |call: &Call<'_>| {
            let part = required_part(&js::text!($part), $api)?;
            js::Method::member(&part, js::site!($name))?.call(call.arguments, $name)
        }
    };
}

const COMPOSE: Code = of_part!("streams/duplexify", "`stream.compose`", "compose");

/// `readable.compose(stream, options)`.
fn compose(call: &Call<'_>) -> Completion {
    let (stream, options) = (call.borrowed(0), call.borrowed(1));
    if !options.is_nullish() && (options.as_object().is_none() || is_function(options)) {
        return Err(failures::wrong_options(options));
    }
    if finished::is_stream(stream)?
        && !js::to_boolean(&js::get_v_at(stream, js::site!("writable"))?)
    {
        return Err(invalid_value("stream", stream, "must be writable"));
    }
    let part = required_part(&js::text!("streams/duplexify"), "`stream.compose`")?;
    let composed = js::Method::member(&part, js::site!("compose"))?
        .call(&[call.this.clone(), stream.clone()], "compose")?;
    if !options.is_nullish() {
        take_signal(&composed, options)?;
    }
    Ok(composed)
}

/// `Readable.wrap(source, options)`.
fn wrap(call: &Call<'_>) -> Completion {
    let source = call.borrowed(0);
    let mut object_mode = js::get_v_at(source, js::site!("readableObjectMode"))?;
    if object_mode.is_nullish() {
        object_mode = js::get_v_at(source, js::site!("objectMode"))?;
    }
    if object_mode.is_nullish() {
        object_mode = true.into();
    }
    let options = js::object_literal(js::literal![js::key!("objectMode")], [object_mode]);
    js::copy_data_properties(&options, call.borrowed(1), &[])?;
    let destroy = js::function_create(
        FunctionKind::Method,
        &js::key!("destroy"),
        2,
        js::captured([], [source], []),
        |call| {
            let [source] = call.values();
            pipeline::destroy_with(source, call.borrowed(0))?;
            js::call(call.borrowed(1), &Value::Undefined, &[call.argument(0)])
        },
    );
    options.define_value("destroy", destroy, Attributes::ALL);
    let class = (&classes()?.readable.constructor).into();
    let made = js::evaluate_new(&class, &[options.into()], "Readable")?;
    js::Method::member(&made, js::site!("wrap"))?.call(std::slice::from_ref(source), "wrap")
}

/// `duplexPair(options)`: two streams, where each reads what is written to the other.
fn duplex_pair(call: &Call<'_>) -> Completion {
    let class = (&classes()?.duplex_side.constructor).into();
    let make = || js::evaluate_new(&class, &[call.argument(0)], "DuplexSide");
    let (first, second) = (make()?, make()?);
    let other = OTHER.with(Clone::clone);
    for (stream, value) in [(&first, &second), (&second, &first)] {
        if let Value::Object(stream) = stream {
            stream.define_value(other.clone(), value.clone(), Attributes::HIDDEN);
            stream.define_value(WRITTEN.with(Clone::clone), Value::Null, Attributes::ALL);
        }
    }
    Ok(js::create_array_from_list([first, second]).into())
}

fn other_side(stream: &Value) -> Completion {
    js::get_v(stream, &OTHER.with(Clone::clone).into())
}

const SIDE_METHODS: &[(&str, &str, u32, Code)] = &[
    ("_read", "_read", 0, |call| {
        let key = WRITTEN.with(Clone::clone).into();
        let written = js::get_v(call.this, &key)?;
        if js::to_boolean(&written) {
            js::put_value(call.this, &key, Value::Null)?;
            js::call(&written, &Value::Undefined, &[])?;
        }
        Ok(Value::Undefined)
    }),
    ("_write", "_write", 3, |call| {
        let (chunk, callback) = (call.borrowed(0), call.argument(2));
        if js::is_strictly_equal(&js::get_v_at(chunk, js::site!("length"))?, 0.0) {
            js::next_tick(move || js::call(&callback, &Value::Undefined, &[]));
            return Ok(Value::Undefined);
        }
        let other = other_side(call.this)?;
        js::Method::member(&other, js::site!("push"))?.call(std::slice::from_ref(chunk), "push")?;
        js::put_value(&other, &WRITTEN.with(Clone::clone).into(), callback)?;
        Ok(Value::Undefined)
    }),
    ("_final", "_final", 1, |call| {
        let other = other_side(call.this)?;
        js::Method::member(&other, js::site!("on"))?
            .call(&[js::string!("end"), call.argument(0)], "on")?;
        js::Method::member(&other, js::site!("push"))?.call(&[Value::Null], "push")?;
        Ok(Value::Undefined)
    }),
];

const READABLE_METHODS: &[(&str, &str, u32, Code)] = &[
    ("destroy", "destroy", 2, super::destroy),
    ("_undestroy", "undestroy", 0, |call| {
        set_readable_state(call.this, &Value::Undefined, false)?;
        Ok(Value::Undefined)
    }),
    ("_destroy", "", 2, destroy_nothing),
    ("push", "", 2, readable::push),
    ("unshift", "", 2, readable::unshift),
    ("isPaused", "", 0, readable::is_paused),
    ("setEncoding", "", 1, readable::set_encoding),
    ("read", "", 1, readable::read),
    ("_read", "", 1, |_| {
        Err(failures::not_implemented("_read()"))
    }),
    ("pipe", "", 2, pipe::pipe),
    ("unpipe", "", 1, pipe::unpipe),
    ("on", "", 2, readable::on),
    ("removeListener", "", 2, remove_listener),
    ("removeAllListeners", "", 1, remove_all_listeners),
    ("resume", "", 0, readable::resume),
    ("pause", "", 0, readable::pause),
    ("wrap", "", 1, legacy::wrap),
    ("iterator", "", 1, iterate::iterator),
];

const READABLE_ACCESSORS: &Accessors = &[
    (
        "readable",
        readable::get_readable,
        Some(set_part!("_readableState", "readable")),
    ),
    (
        "readableDidRead",
        part!("_readableState", "dataEmitted"),
        None,
    ),
    ("readableAborted", readable::get_readable_aborted, None),
    (
        "readableHighWaterMark",
        part!("_readableState", "highWaterMark"),
        None,
    ),
    (
        "readableBuffer",
        part!("_readableState", "buffer" or Value::Undefined),
        None,
    ),
    (
        "readableFlowing",
        part!("_readableState", "flowing"),
        Some(|call| {
            let state = js::get_v_at(call.this, js::site!("_readableState"))?;
            if js::to_boolean(&state) {
                js::put_value_at(&state, js::site!("flowing"), call.argument(0))?;
            }
            Ok(Value::Undefined)
        }),
    ),
    ("readableLength", part!("_readableState", "length"), None),
    (
        "readableObjectMode",
        part!("_readableState", "objectMode" or false),
        None,
    ),
    (
        "readableEncoding",
        part!("_readableState", "encoding" or Value::Null),
        None,
    ),
    (
        "errored",
        part!("_readableState", "errored" or Value::Null),
        None,
    ),
    ("closed", part!("_readableState", "closed" or false), None),
    (
        "destroyed",
        part!("_readableState", "destroyed" or false),
        Some(set_part!("_readableState", "destroyed")),
    ),
    ("readableEnded", readable::emitted_end, None),
];

const OPERATORS: &[(&str, u32, Code)] = &[
    ("drop", 1, operators::drop_chunks),
    ("filter", 2, operators::filter),
    ("flatMap", 2, operators::flat_map),
    ("map", 2, operators::map),
    ("take", 1, operators::take),
    ("compose", 2, compose),
    ("every", 1, operators::every),
    ("forEach", 2, operators::for_each),
    ("reduce", 3, operators::reduce),
    ("toArray", 1, operators::to_array),
    ("some", 1, operators::some),
    ("find", 2, operators::find),
];

/// The methods that duplex streams have from `Writable`.
const WRITABLE_METHODS: &[(&str, &str, u32, Code)] = &[
    ("write", "", 3, writable::write),
    ("cork", "", 0, writable::cork),
    ("uncork", "", 0, writable::uncork),
    (
        "setDefaultEncoding",
        "setDefaultEncoding",
        1,
        set_default_encoding,
    ),
    ("_write", "", 3, write_with_writev),
    ("end", "", 3, writable::end),
    ("destroy", "", 2, super::destroy),
];

const WRITABLE_ACCESSORS: &Accessors = &[
    (
        "writable",
        writable::get_writable,
        Some(set_part!("_writableState", "writable")),
    ),
    (
        "writableFinished",
        part!("_writableState", "finished" or false),
        None,
    ),
    (
        "writableObjectMode",
        part!("_writableState", "objectMode" or false),
        None,
    ),
    (
        "writableBuffer",
        part!("_writableState", "buffered" or Value::Undefined),
        None,
    ),
    (
        "writableEnded",
        part!("_writableState", "ending" or false),
        None,
    ),
    ("writableNeedDrain", writable::get_need_drain, None),
    (
        "writableHighWaterMark",
        part!("_writableState", "highWaterMark" or Value::Undefined),
        None,
    ),
    (
        "writableCorked",
        part!("_writableState", "corked" or 0),
        None,
    ),
    (
        "writableLength",
        part!("_writableState", "length" or Value::Undefined),
        None,
    ),
    ("writableAborted", writable::get_writable_aborted, None),
];

const OWN_WRITABLE_ACCESSORS: &Accessors = &[
    (
        "errored",
        part!("_writableState", "errored" or Value::Null),
        None,
    ),
    ("closed", part!("_writableState", "closed" or false), None),
    (
        "destroyed",
        part!("_writableState", "destroyed" or false),
        Some(set_part!("_writableState", "destroyed")),
    ),
];

const DUPLEX_ACCESSORS: &Accessors = &[
    (
        "closed",
        |call| {
            let is_closed = readable_of!(call.this).is_none_or(|it| it.closed.get())
                && writable_of!(call.this).is_none_or(|it| it.closed.get());
            Ok(is_closed.into())
        },
        None,
    ),
    (
        "destroyed",
        |call| {
            let is_destroyed = readable_of!(call.this).is_some_and(|it| it.destroyed.get())
                && writable_of!(call.this).is_some_and(|it| it.destroyed.get());
            Ok(is_destroyed.into())
        },
        Some(|call| {
            let is_destroyed = js::to_boolean(call.borrowed(0));
            if let (Some(readable), Some(writable)) =
                (readable_of!(call.this), writable_of!(call.this))
            {
                readable.destroyed.set(is_destroyed);
                writable.destroyed.set(is_destroyed);
            }
            Ok(Value::Undefined)
        }),
    ),
];

const TRANSFORM_METHODS: &[(&str, &str, u32, Code)] = &[
    ("_transform", "", 3, |_| {
        Err(failures::not_implemented("_transform()"))
    }),
    ("_write", "", 3, readable::transform_write),
    ("_read", "", 0, readable::transform_read),
];

fn make_class(name: &str, parent: &Object, code: Code) -> Completion<Class> {
    let (constructor, prototype) = js::native_class(name, 1, Some(parent), code)?;
    let is_writable = Attributes {
        writable: true,
        ..Attributes::NONE
    };
    constructor.define_value("prototype", &prototype, is_writable);
    Ok(Class {
        constructor,
        prototype,
    })
}

fn make_classes() -> Completion<Classes> {
    let emitter = events::class()?;
    let stream = make_class("Stream", &emitter, construct_stream)?;
    let readable = make_class("Readable", &stream.constructor, construct_readable)?;
    let writable = make_class("Writable", &stream.constructor, construct_writable_any)?;
    let duplex = make_class("Duplex", &readable.constructor, construct_duplex)?;
    let transform = make_class("Transform", &duplex.constructor, construct_transform)?;
    let parent = &transform.constructor;
    let pass_through = make_class("PassThrough", parent, construct_pass_through)?;
    let side = |call: &Call<'_>| constructed_by(call, &classes()?.duplex_side, start_duplex);
    let duplex_side = make_class("DuplexSide", &duplex.constructor, side)?;
    let parent = js::get_v_at(&(&emitter).into(), js::site!("prototype"))?;
    let made = Classes {
        listener_count: js::get_v_at(&parent, js::site!("listenerCount"))?,
        on_prefinish: js::native_method("prefinish", 0, on_prefinish),
        finish_transform: js::native_method("final", 1, finish_transform),
        stream,
        readable,
        writable,
        duplex,
        transform,
        pass_through,
        duplex_side,
    };
    fill_stream(&made)?;
    fill_readable(&made)?;
    fill_writable(&made);
    fill_duplex(&made)?;
    let prototype = &made.transform.prototype;
    prototype.define_value("_final", made.finish_transform.clone(), Attributes::ALL);
    define_methods(prototype, TRANSFORM_METHODS);
    let pass_on = js::native_method("", 3, |call| {
        let given = [Value::Null, call.argument(0)];
        js::call(call.borrowed(2), &Value::Undefined, &given)?;
        Ok(Value::Undefined)
    });
    let prototype = &made.pass_through.prototype;
    prototype.define_value("_transform", pass_on, Attributes::ALL);
    define_methods(&made.duplex_side.prototype, SIDE_METHODS);
    Ok(made)
}

fn fill_readable(made: &Classes) -> Completion<()> {
    let Class {
        constructor,
        prototype,
    } = &made.readable;
    define_methods(prototype, READABLE_METHODS);
    alias(prototype, "on", "addListener")?;
    alias(prototype, "removeListener", "off")?;
    define_accessors(prototype, READABLE_ACCESSORS);
    prototype.define_methods(OPERATORS);
    let methods: [(Symbol, u32, Code); 3] = [
        (js::shared_symbol("nodejs.rejection"), 1, destroy_with),
        (Symbol::async_dispose(), 0, dispose_readable),
        (Symbol::async_iterator(), 0, iterate::async_iterator),
    ];
    for (symbol, length, code) in methods {
        prototype.define_value(
            symbol,
            js::native_method("", length, code),
            Attributes::HIDDEN,
        );
    }
    let class = state::READABLE_STATES.with(js::FacedClass::class);
    constructor.define_value("ReadableState", class, Attributes::ALL);
    define_methods(
        constructor,
        &[
            ("from", "", 2, iterate::readable_from),
            (
                "fromWeb",
                "",
                2,
                of_part!("streams/web", "`Readable.fromWeb`", "readableFromWeb"),
            ),
            (
                "toWeb",
                "",
                2,
                of_part!("streams/web", "`Readable.toWeb`", "readableToWeb"),
            ),
            ("wrap", "", 2, wrap),
        ],
    );
    Ok(())
}

fn fill_writable(made: &Classes) {
    let Class {
        constructor,
        prototype,
    } = &made.writable;
    define_methods(
        prototype,
        &[("pipe", "", 0, |call| {
            fail(call.this, failures::cannot_pipe().into_value(), false)?;
            Ok(Value::Undefined)
        })],
    );
    define_methods(prototype, WRITABLE_METHODS);
    prototype.define_value("_writev", Value::Null, Attributes::ALL);
    define_accessors(prototype, WRITABLE_ACCESSORS);
    define_accessors(prototype, OWN_WRITABLE_ACCESSORS);
    define_methods(
        prototype,
        &[
            ("_undestroy", "undestroy", 0, |call| {
                set_writable_state(call.this, &Value::Undefined, false)?;
                Ok(Value::Undefined)
            }),
            ("_destroy", "", 2, destroy_nothing),
        ],
    );
    let rejected = js::native_method("", 1, destroy_with);
    let rejection = js::shared_symbol("nodejs.rejection");
    prototype.define_value(rejection, rejected, Attributes::HIDDEN);
    let disposed = js::native_method("", 0, dispose_writable);
    prototype.define_value(Symbol::async_dispose(), disposed, Attributes::HIDDEN);
    let class = state::WRITABLE_STATES.with(js::FacedClass::class);
    constructor.define_value("WritableState", class, Attributes::ALL);
    let has_instance = js::native_method("value", 1, has_writable_instance);
    constructor.define_value(Symbol::has_instance(), has_instance, Attributes::NONE);
    define_methods(
        constructor,
        &[
            (
                "fromWeb",
                "",
                2,
                of_part!("streams/web", "`Writable.fromWeb`", "writableFromWeb"),
            ),
            (
                "toWeb",
                "",
                1,
                of_part!("streams/web", "`Writable.toWeb`", "writableToWeb"),
            ),
        ],
    );
}

fn fill_duplex(made: &Classes) -> Completion<()> {
    let Class {
        constructor,
        prototype,
    } = &made.duplex;
    let parent = (&made.writable.prototype).into();
    // They are the same functions.
    for (name, ..) in WRITABLE_METHODS {
        let own = js::get_v(&parent, &(*name).into())?;
        prototype.define_value(*name, own, Attributes::ALL);
    }
    prototype.define_value("_writev", Value::Null, Attributes::ALL);
    define_accessors(prototype, WRITABLE_ACCESSORS);
    define_accessors(prototype, DUPLEX_ACCESSORS);
    define_methods(
        constructor,
        &[
            (
                "fromWeb",
                "",
                2,
                of_part!("streams/web", "`Duplex.fromWeb`", "duplexFromWeb"),
            ),
            (
                "toWeb",
                "",
                1,
                of_part!("streams/web", "`Duplex.toWeb`", "duplexToWeb"),
            ),
            (
                "from",
                "",
                1,
                of_part!("streams/duplexify", "`Duplex.from`", "from"),
            ),
        ],
    );
    Ok(())
}

/// `_uint8ArrayToBuffer(chunk)`.
fn uint8_array_to_buffer(call: &Call<'_>) -> Completion {
    Ok(super::to_buffer(call.borrowed(0))?.unwrap_or_default())
}

fn is_errored(call: &Call<'_>) -> Completion {
    let stream = call.borrowed(0);
    macro_rules! is_errored {
        ($state:literal) => {{
            let state = js::get_v_at(stream, js::site!($state))?;
            js::to_boolean(&state) && js::to_boolean(&js::get_v_at(&state, js::site!("errored"))?)
        }};
    }
    Ok((is_errored!("_readableState") || is_errored!("_writableState")).into())
}

fn is_disturbed(call: &Call<'_>) -> Completion {
    let stream = call.borrowed(0);
    let is = js::to_boolean(&js::get_v_at(stream, js::site!("readableDidRead"))?)
        || js::to_boolean(&js::get_v_at(stream, js::site!("readableAborted"))?);
    Ok(is.into())
}

fn is_readable(call: &Call<'_>) -> Completion {
    let stream = call.borrowed(0);
    if !js::to_boolean(stream) {
        return Ok(stream.clone());
    }
    let own = js::get_v_at(stream, js::site!("readable"))?;
    Ok(if own.is_nullish() { Value::Null } else { own })
}

fn set_default_high_water_mark(call: &Call<'_>) -> Completion {
    let mark = check_integer(call.borrowed(1), "value", 0.0, MAX_SAFE_INTEGER)?;
    state::set_default_mark(js::to_boolean(call.borrowed(0)), mark);
    Ok(Value::Undefined)
}

/// What `node:stream` exports besides the classes.
const FUNCTIONS: &[(&str, &str, u32, Code)] = &[
    ("isDestroyed", "isDestroyed", 1, pipeline::is_destroyed),
    ("isDisturbed", "isDisturbed", 1, is_disturbed),
    ("isErrored", "isErrored", 1, is_errored),
    ("isReadable", "isReadable", 1, is_readable),
    ("isWritable", "isWritable", 1, pipeline::is_writable),
    ("duplexPair", "duplexPair", 1, duplex_pair),
    ("pipeline", "pipeline", 0, pipeline::pipeline),
    (
        "addAbortSignal",
        "addAbortSignal",
        2,
        pipeline::add_abort_signal,
    ),
    ("finished", "eos", 3, finished::when_finished),
    ("destroy", "destroyer", 2, pipeline::destroy_any),
    ("compose", "compose", 0, COMPOSE),
    (
        "setDefaultHighWaterMark",
        "setDefaultHighWaterMark",
        2,
        set_default_high_water_mark,
    ),
    (
        "getDefaultHighWaterMark",
        "getDefaultHighWaterMark",
        1,
        |call| Ok(state::default_mark(js::to_boolean(call.borrowed(0))).into()),
    ),
    ("_isUint8Array", "isUint8Array", 1, |call| {
        Ok(js::is_uint8_array(call.borrowed(0)).into())
    }),
    (
        "_uint8ArrayToBuffer",
        "_uint8ArrayToBuffer",
        1,
        uint8_array_to_buffer,
    ),
];

fn fill_stream(made: &Classes) -> Completion<()> {
    let Class {
        constructor,
        prototype,
    } = &made.stream;
    define_methods(prototype, &[("pipe", "", 2, legacy::pipe)]);
    define_methods(constructor, FUNCTIONS);
    for (name, class) in [
        ("Readable", &made.readable),
        ("Writable", &made.writable),
        ("Duplex", &made.duplex),
        ("Transform", &made.transform),
        ("PassThrough", &made.pass_through),
        ("Stream", &made.stream),
    ] {
        constructor.define_value(name, &class.constructor, Attributes::ALL);
    }
    let promises = Object::new();
    promises.define_functions(&[
        ("finished", 2, pipeline::finished_promise),
        ("pipeline", 0, pipeline::pipeline_promise),
    ]);
    // What `util.promisify` makes of the functions.
    let promisify = js::shared_symbol("nodejs.util.promisify.custom");
    for name in ["finished", "pipeline"] {
        let function = js::get_v(&constructor.into(), &name.into())?;
        let promised = js::get_v(&(&promises).into(), &name.into())?;
        if let Value::Object(function) = &function {
            function.define_value(promisify.clone(), promised, Attributes::ENUMERABLE);
        }
    }
    constructor.define_value("promises", promises, Attributes::ALL);
    let array_buffer = js::host_global_at(js::site!("ArrayBuffer"))?;
    let is_view = js::get_v_at(&array_buffer, js::site!("isView"))?;
    constructor.define_value("_isArrayBufferView", is_view, Attributes::ALL);
    Ok(())
}

/// `Stream`, which is what `node:stream` exports.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok((&classes()?.stream.constructor).into())
}

/// `node:stream/promises`.
pub fn promises(_: &Call<'_>) -> Completion {
    js::get_v_at(
        &(&classes()?.stream.constructor).into(),
        js::site!("promises"),
    )
}

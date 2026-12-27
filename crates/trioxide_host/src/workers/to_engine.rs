//! What the engine gets for the program's values: the other way round of `to_program`.

use std::collections::HashMap;

use trioxide_ecma::{
    self as js, Attributes, Completion, Cyclic, Header, Instance, Links, Object, PropertyValue,
    Value,
};
use worker::{
    js_sys::{Array, BigInt, Uint8Array},
    wasm_bindgen::JsValue,
};

use super::{
    classes::{self, ERRORS, from_class},
    engine::{self, function, get, invoke, known_symbol, make, object, write_bytes},
    proxy::{handle_of, keep_handle},
    streams,
    to_program::{EngineBlob, to_program},
};
use crate::{
    access::{call, get as get_member},
    blob::{self, Content},
    fetch::{
        body::{Bodied, Origin},
        form_data::FormData,
        headers::{HeaderList, Headers},
        request::{self, Request},
        response::Response,
    },
    url::{Part, params_class, url_class},
    web_streams::{readable::Readable, reader},
};

/// What the parts of an object have been copied to. The objects are there so that none of them goes
/// and leaves its address to another.
type Copies = HashMap<usize, (Object, JsValue)>;

/// The engine's value for one of the program's.
pub(super) fn to_engine(value: &Value) -> Completion<JsValue> {
    copy(value, &mut Copies::new())
}

fn copy(value: &Value, copies: &mut Copies) -> Completion<JsValue> {
    let own = match value {
        Value::Undefined => return Ok(JsValue::UNDEFINED),
        Value::Null => return Ok(JsValue::NULL),
        Value::Boolean(_) => return Ok(js::to_boolean(value).into()),
        Value::Number(number) => return Ok(number.get().into()),
        Value::String(text) => return Ok(engine::text(text)),
        Value::BigInt(number) => {
            let number = BigInt::new(&JsValue::from(number.to_string()));
            return Ok(number.map_or(JsValue::UNDEFINED, Into::into));
        }
        Value::Symbol(symbol) => return Ok(known_symbol(symbol)),
        Value::Object(own) => own,
    };
    if let Some(stream) = js::instance_behind::<Readable>(value) {
        return streams::from_readable(&stream);
    }
    if let Some(known) = handle_of(value) {
        return Ok(known);
    }
    if own.is_callable() {
        let made = from_function(value.clone(), None);
        keep_handle(own, &made);
        return Ok(made);
    }
    if classes::is(value, "Promise")? {
        return from_promise(value);
    }
    if classes::is(value, "Error")? {
        return from_error(value);
    }
    if js::object_kind(value) == Some("ArrayBuffer") {
        return get(&write_bytes(value), "buffer");
    }
    if js::viewed_part(value).is_some() {
        return from_view(value);
    }
    if classes::is(value, "Date")? {
        return make("Date", &[to_engine(&call!(value, "getTime"))?]);
    }
    if classes::is(value, "RegExp")? {
        let (source, flags) = (get_member!(value, "source"), get_member!(value, "flags"));
        return make("RegExp", &[to_engine(&source)?, to_engine(&flags)?]);
    }
    if js::ordinary_has_instance(&url_class()?, value)? {
        return make("URL", &[to_engine(&get_member!(value, "href"))?]);
    }
    if js::ordinary_has_instance(&params_class()?, value)? {
        return make("URLSearchParams", &[to_engine(&call!(value, "toString"))?]);
    }
    if let Some(headers) = js::instance_behind::<Headers>(value) {
        return from_header_list(&headers.list);
    }
    if let Some(request) = js::instance_behind::<Request>(value) {
        return from_request(&request, &get_member!(value, "cf"));
    }
    if let Some(response) = js::instance_behind::<Response>(value) {
        return from_response(&response);
    }
    if js::is_abort_signal(value) {
        return from_signal(value);
    }
    if let Some(blob) = from_blob(value)? {
        return Ok(blob);
    }
    if let Some(form) = js::instance_behind::<FormData>(value) {
        let own = make("FormData", &[])?;
        for (name, value) in form.all() {
            invoke(&own, "append", &[engine::text(&name), to_engine(&value)?])?;
        }
        return Ok(own);
    }
    if classes::is_target(value)? {
        let target = value.clone();
        let class = from_class(&get_member!(value, "constructor"), move |_| {
            Ok(target.clone())
        })?;
        return engine::construct(&class, &Array::new());
    }
    copy_parts(value, own, copies)
}

/// Arrays, maps, sets, and the properties of anything else.
fn copy_parts(value: &Value, own: &Object, copies: &mut Copies) -> Completion<JsValue> {
    if let Some((_, known)) = copies.get(&own.address()) {
        return Ok(known.clone());
    }
    let add = |copies: &mut Copies, made: &JsValue| {
        copies.insert(own.address(), (own.clone(), made.clone()));
    };
    if js::is_array(value)? {
        let array = Array::new();
        add(copies, &array);
        for item in js::create_list_from_array_like(value)? {
            array.push(&copy(&item, copies)?);
        }
        return Ok(array.into());
    }
    if classes::is(value, "Map")? {
        let map = make("Map", &[])?;
        add(copies, &map);
        for pair in js::iterable_to_list(value, "value")? {
            if let [key, item] = &*js::create_list_from_array_like(&pair)? {
                invoke(&map, "set", &[copy(key, copies)?, copy(item, copies)?])?;
            }
        }
        return Ok(map);
    }
    if classes::is(value, "Set")? {
        let set = make("Set", &[])?;
        add(copies, &set);
        for item in js::iterable_to_list(value, "value")? {
            invoke(&set, "add", &[copy(&item, copies)?])?;
        }
        return Ok(set);
    }
    let made = object(&[]);
    add(copies, &made);
    // The engine calls methods on its copy, but they are the program's object's.
    let mut convert = |item: &Value| {
        if item.as_callable().is_some() && handle_of(item).is_none() {
            Ok(from_function(item.clone(), Some(value.clone())))
        } else {
            copy(item, copies)
        }
    };
    let mut known = js::object_names(value)?;
    for key in &known {
        let item = convert(&js::get_v(value, &key.into())?)?;
        engine::set_text(&made, key, &item);
    }
    let end = js::object_prototype();
    let mut from = own.get_prototype_of()?;
    while let Some(prototype) = from.filter(|own| Some(own) != end.as_object()) {
        for key in classes::own_names(&prototype)? {
            let method = match prototype.get_own_property(&(&key).into())? {
                Some(js::Property {
                    value: PropertyValue::Data(method),
                    ..
                }) if key != *"constructor" && method.as_callable().is_some() => method,
                _ => continue,
            };
            if !known.contains(&key) {
                engine::set_text(&made, &key, &convert(&method)?);
                known.push(key);
            }
        }
        from = prototype.get_prototype_of()?;
    }
    Ok(made)
}

/// A function of the engine's that calls one of the program's, on `object` if that is there.
fn from_function(callback: Value, object: Option<Value>) -> JsValue {
    function(move |this, arguments| {
        let this = match &object {
            Some(object) => object.clone(),
            None => to_program(this)?,
        };
        let arguments = arguments.iter().map(to_program);
        let arguments = arguments.collect::<Completion<Vec<_>>>()?;
        to_engine(&js::call(&callback, &this, &arguments)?)
    })
}

/// The functions that settle a promise of the engine's.
struct Settling {
    header: Header,
    resolve: JsValue,
    reject: JsValue,
}

impl Cyclic for Settling {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, _: &mut Links<'_, '_>) {}
}

/// The engine's promise for what one of the program's settles with.
pub(super) fn from_promise(promise: &Value) -> Completion<JsValue> {
    let own = invoke(&engine::global("Promise")?, "withResolvers", &[])?;
    let settling = Instance::new(Settling {
        header: Header::new(),
        resolve: get(&own, "resolve")?,
        reject: get(&own, "reject")?,
    });
    let promise = js::promise_of(promise)?;
    js::when_settled(
        &promise,
        &settling,
        Value::Undefined,
        |settling, _, outcome| {
            let (settle, value) = match outcome.and_then(|value| to_engine(&value)) {
                Ok(value) => (&settling.resolve, value),
                Err(throw) => (&settling.reject, engine::to_engine_error(throw)),
            };
            let _ = engine::apply(settle, &JsValue::UNDEFINED, &Array::of1(&value));
        },
    );
    get(&own, "promise")
}

fn from_error(error: &Value) -> Completion<JsValue> {
    let (name, message) = (get_member!(error, "name"), get_member!(error, "message"));
    let own_message = to_engine(&message)?;
    if classes::is(error, "DOMException")? {
        return make("DOMException", &[own_message, to_engine(&name)?]);
    }
    let known = match &name {
        Value::String(name) => ERRORS.iter().find(|it| *name == ***it),
        _ => None,
    };
    let own = make(known.unwrap_or(&"Error"), &[own_message])?;
    if known.is_none() {
        engine::set(&own, "name", &to_engine(&name)?);
    }
    if js::object_has_own(error, &Value::from("cause"))? {
        engine::set(&own, "cause", &to_engine(&get_member!(error, "cause"))?);
    }
    if let stack @ Value::String(_) = get_member!(error, "stack") {
        engine::set(&own, "stack", &to_engine(&stack)?);
    }
    for key in js::object_names(error)? {
        let value = to_engine(&js::get_v(error, &(&key).into())?)?;
        engine::set_text(&own, &key, &value);
    }
    Ok(own)
}

fn from_view(view: &Value) -> Completion<JsValue> {
    let bytes = write_bytes(view);
    let name = if classes::is(view, "DataView")? {
        "DataView".into()
    } else {
        js::to_string(&js::get_v(view, &js::Symbol::to_string_tag().into())?)?
    };
    if name == *"Uint8Array" {
        return Ok(bytes.into());
    }
    make(&name.to_string(), &[get(&bytes, "buffer")?])
}

fn from_header_list(list: &HeaderList) -> Completion<JsValue> {
    let own = make("Headers", &[])?;
    for pair in list.separated() {
        invoke(&own, "append", &pair.each_ref().map(engine::text))?;
    }
    Ok(own)
}

/// The body of a request or response, which nothing can use again.
fn from_body(own: &dyn Bodied) -> Completion<Option<JsValue>> {
    let Some(body) = own.slot().get() else {
        return Ok(None);
    };
    if body.is_unusable() {
        return Err(js::type_error(
            "Body has already been used. It can only be used once. Use tee() first if you need to \
             read it twice.",
        ));
    }
    if let Origin::Bytes(bytes) = &body.origin {
        reader::lock(&body.stream, false)?;
        return Ok(Some(Uint8Array::from(&*bytes.take()).into()));
    }
    let stream = streams::from_readable(&body.stream)?;
    Ok(Some(match body.length {
        // Otherwise it has no `Content-Length`.
        Some(length) => {
            let through = make("FixedLengthStream", &[length.into()])?;
            invoke(&stream, "pipeThrough", &[through])?
        }
        None => stream,
    }))
}

pub(super) fn from_request(own: &Instance<Request>, cf: &Value) -> Completion<JsValue> {
    let settings = &own.settings;
    let init = object(&[
        ("method", engine::text(&settings.method)),
        ("headers", from_header_list(&settings.headers)?),
        ("redirect", settings.redirect.into()),
        ("signal", from_signal(&request::signal_of(own))?),
    ]);
    if let Some(body) = from_body(&**own)? {
        engine::set(&init, "body", &body);
    }
    if !cf.is_undefined() {
        engine::set(&init, "cf", &to_engine(cf)?);
    }
    let url = JsValue::from(settings.url.get(Part::Href).to_string());
    make("Request", &[url, init])
}

fn from_response(own: &Instance<Response>) -> Completion<JsValue> {
    let body = from_body(&**own)?;
    let reply = own.reply();
    let init = object(&[
        ("status", reply.status.into()),
        ("headers", from_header_list(&reply.headers)?),
    ]);
    // Otherwise it is the usual one for the status.
    if !reply.status_text.is_empty() {
        engine::set(&init, "statusText", &engine::text(&reply.status_text));
    }
    let extension = own.extension();
    if !extension.is_undefined() {
        for name in ["cf", "encodeBody", "webSocket"] {
            let value = js::get_v(&extension, &name.into())?;
            if !value.is_nullish() {
                engine::set(&init, name, &to_engine(&value)?);
            }
        }
    }
    make("Response", &[body.unwrap_or(JsValue::NULL), init])
}

fn from_signal(signal: &Value) -> Completion<JsValue> {
    let controller = make("AbortController", &[])?;
    let own = get(&controller, "signal")?;
    let abort = move |signal: &Value| {
        invoke(
            &controller,
            "abort",
            &[to_engine(&get_member!(signal, "reason"))?],
        )?;
        Ok(Value::Undefined)
    };
    if crate::access::is!(signal, "aborted") {
        abort(signal)?;
    } else {
        let listener = js::native_closure("abort", move |call| abort(call.this));
        let once = Object::new();
        once.define_value("once", true, Attributes::ALL);
        call!(signal, "addEventListener", "abort", listener, once);
    }
    Ok(own)
}

fn from_blob(value: &Value) -> Completion<Option<JsValue>> {
    let taken = blob::take_apart(value, |part| {
        Ok(match part {
            Content::Bytes(bytes) => Uint8Array::from(bytes).into(),
            Content::Source(source) => {
                let source = source.foreign().and_then(|it| it.downcast_ref());
                source.map_or(JsValue::UNDEFINED, |it: &EngineBlob| it.blob.clone())
            }
        })
    })?;
    let Some(taken) = taken else {
        return Ok(None);
    };
    let parts = taken.parts.into_iter().collect::<Array>().into();
    let options = object(&[("type", engine::text(&taken.kind))]);
    let Some((name, modified)) = taken.file else {
        return make("Blob", &[parts, options]).map(Some);
    };
    engine::set(&options, "lastModified", &modified.into());
    make("File", &[parts, engine::text(&name), options]).map(Some)
}

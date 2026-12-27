//! What the program gets for the engine's values.
//!
//! Values are copied, as `structuredClone` does it, and requests, responses and streams are made
//! anew. What can't be copied is a proxy: bindings, functions and everything else with a life of its
//! own.

use std::{cell::OnceCell, rc::Rc};

use trioxide_ecma::{self as js, Attributes, Completion, JsString, Value};
use worker::{
    js_sys::{self, Reflect},
    wasm_bindgen::JsValue,
};

use super::{
    classes::{self, ERRORS},
    engine::{self, Kind, from_primitive, get, get_text, invoke, items, listen, read_bytes},
    proxy::{self, remember},
    streams,
};
use crate::{
    blob::{self, Read, Source},
    common::object,
    fetch::{
        body::Body,
        form_data::{self, Append as _},
        headers::{self, HeaderList},
        request,
        response::{self, Reply},
    },
    url::{address_of, params_class, url_class},
};

/// What the parts of an object have been copied to, as one can be in it more than once.
#[derive(Default)]
struct Copies {
    /// The index of each in `own`.
    places: Option<js_sys::Map>,
    own: Vec<Value>,
}

impl Copies {
    fn find(&self, object: &JsValue) -> Option<Value> {
        let place = self.places.as_ref()?.get(object).as_f64()?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it is an index"
        )]
        self.own.get(place as usize).cloned()
    }

    fn add(&mut self, object: &JsValue, copy: Value) {
        let places = self.places.get_or_insert_with(js_sys::Map::new);
        #[expect(clippy::cast_precision_loss, reason = "there aren't that many")]
        places.set(object, &(self.own.len() as f64).into());
        self.own.push(copy);
    }
}

/// The program's value for one of the engine's.
pub(super) fn to_program(value: JsValue) -> Completion {
    copy(value, &mut Copies::default())
}

fn copy(value: JsValue, copies: &mut Copies) -> Completion {
    let value = match from_primitive(value) {
        Ok(value) => return Ok(value),
        Err(object) => object,
    };
    let name = match engine::kind(&value) {
        Kind::Array => return copy_array(&value, copies),
        Kind::Plain => return copy_object(&value, copies),
        Kind::Error => return to_error(&value),
        Kind::Function => return proxy::create(&value, true),
        Kind::Other => return proxy::create(&value, false),
        Kind::Class(name) => name,
    };
    match &*name {
        "Promise" => listen(&value, to_program),
        "ArrayBuffer" => Ok(js::array_buffer(read_bytes(&value))),
        "Uint8Array" => Ok(js::create_uint8_array(read_bytes(&value)).into()),
        "Date" => {
            let time = to_program(invoke(&value, "getTime", &[])?)?;
            classes::make(&name, &[time])
        }
        "RegExp" => {
            let (source, flags) = (get_text(&value, "source")?, get_text(&value, "flags")?);
            classes::make(&name, &[source.into(), flags.into()])
        }
        "Map" | "Set" => {
            let list = js_sys::Array::from(&value).into();
            classes::make(&name, &[copy_array(&list, copies)?])
        }
        "URL" => classes::construct(&url_class()?, &[get_text(&value, "href")?.into()]),
        "URLSearchParams" => {
            let text = to_program(invoke(&value, "toString", &[])?)?;
            classes::construct(&params_class()?, &[text])
        }
        "Headers" => {
            let list = to_header_list(&value)?;
            Ok(js::face(&headers::create(Rc::new(list), false)).into())
        }
        "Request" => to_request(&value),
        "Response" => to_response(&value),
        "ReadableStream" => remember(&value, || {
            Ok(js::face(&streams::to_readable(&value, false)))
        }),
        "WritableStream" => remember(&value, || streams::to_writable(&value)),
        "Blob" => {
            let (content, kind) = to_blob(&value)?;
            Ok(blob::of_source(content, kind))
        }
        "File" => {
            let (content, kind) = to_blob(&value)?;
            let modified = get(&value, "lastModified")?.as_f64().unwrap_or(0.0);
            let name = get_text(&value, "name")?;
            let content = blob::of_source(content, kind.clone());
            Ok(blob::create_file(
                &content,
                name,
                &kind.to_string(),
                Some(modified),
            ))
        }
        "FormData" => {
            let form = form_data::create();
            for entry in items(&value) {
                let entry = items(&entry);
                if let [name, value] = &*entry {
                    let name = js::to_string(&to_program(name.clone())?)?;
                    form.append(name, to_program(value.clone())?);
                }
            }
            Ok(js::face(&form).into())
        }
        "BigInt64Array" | "BigUint64Array" | "DataView" | "Float32Array" | "Float64Array"
        | "Int16Array" | "Int32Array" | "Int8Array" | "Uint16Array" | "Uint32Array"
        | "Uint8ClampedArray" => classes::make(&name, &[js::array_buffer(read_bytes(&value))]),
        _ => proxy::create(&value, false),
    }
}

fn copy_array(array: &JsValue, copies: &mut Copies) -> Completion {
    if let Some(known) = copies.find(array) {
        return Ok(known);
    }
    let own = js::create_array_from_list([]);
    copies.add(array, (&own).into());
    for (index, item) in items(array).into_iter().enumerate() {
        let item = copy(item, copies)?;
        own.define_value(js::PropertyKey::from_index(index), item, Attributes::ALL);
    }
    Ok(own.into())
}

fn copy_object(value: &JsValue, copies: &mut Copies) -> Completion {
    if let Some(known) = copies.find(value) {
        return Ok(known);
    }
    let own = js::Object::new();
    copies.add(value, (&own).into());
    for key in invoke_keys(value)? {
        let item = engine::checked(Reflect::get(value, &key))?;
        let key = js::to_property_key(&to_program(key)?)?;
        own.define_value(key, copy(item, copies)?, Attributes::ALL);
    }
    Ok(own.into())
}

/// The names of an object's own enumerable properties.
pub(super) fn invoke_keys(object: &JsValue) -> Completion<Vec<JsValue>> {
    let keys = invoke(
        &engine::global("Object")?,
        "keys",
        std::slice::from_ref(object),
    )?;
    Ok(items(&keys))
}

fn to_error(error: &JsValue) -> Completion {
    let (name, message) = (get_text(error, "name")?, get_text(error, "message")?);
    let class = get(error, "constructor")?;
    if js_sys::Object::is(&class, &engine::global("DOMException")?) {
        return classes::make("DOMException", &[message.into(), name.into()]);
    }
    let known = ERRORS.iter().find(|it| name == ***it);
    let mut arguments = vec![message.into()];
    if engine::checked(Reflect::has(error, &"cause".into()))? {
        let cause = to_program(get(error, "cause")?)?;
        arguments.push(object([("cause", cause)]).into());
    }
    let own = classes::make(known.unwrap_or(&"Error"), &arguments)?;
    if known.is_none()
        && let Value::Object(own) = &own
    {
        own.define_value("name", name, Attributes::HIDDEN);
    }
    Ok(own)
}

/// The names and values of a `Headers`.
pub(super) fn to_header_list(headers: &JsValue) -> Completion<HeaderList> {
    let list = HeaderList::default();
    for pair in items(headers) {
        if let [name, value] = &*items(&pair) {
            let text = |own: &JsValue| js::to_string(&to_program(own.clone())?);
            list.append(text(name)?, text(value)?);
        }
    }
    Ok(list)
}

fn to_body(object: &JsValue) -> Completion<Option<Body>> {
    let body = get(object, "body")?;
    Ok((!body.is_null()).then(|| Body::of(streams::to_readable(&body, true))))
}

fn to_request(value: &JsValue) -> Completion {
    let request = request::create_checked(
        get_text(value, "method")?,
        address_of(&get_text(value, "url")?, || "Invalid URL".into())?,
        to_header_list(&get(value, "headers")?)?,
        &get_text(value, "redirect")?,
        to_body(value)?,
    );
    let own = js::face(&request);
    let cf = get(value, "cf")?;
    if !cf.is_undefined() {
        // It is large, and few programs read it.
        let known = OnceCell::new();
        let getter = js::native_closure("get", move |_| {
            if let Some(known) = known.get() {
                return Ok(Value::clone(known));
            }
            let value = to_program(cf.clone())?;
            Ok(known.get_or_init(|| value).clone())
        });
        if let Value::Object(getter) = getter {
            own.literal_getter(&"cf".into(), getter);
        }
    }
    Ok(own.into())
}

fn to_response(value: &JsValue) -> Completion {
    let mut urls = Vec::new();
    let url = get_text(value, "url")?;
    if !url.is_empty() {
        let url = Rc::new(address_of(&url, || "Invalid URL".into())?);
        if get(value, "redirected")?.is_truthy() {
            urls.push(Rc::clone(&url));
        }
        urls.push(url);
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a status has three digits"
    )]
    let reply = Reply {
        status: get(value, "status")?.as_f64().unwrap_or(0.0) as u16,
        status_text: get_text(value, "statusText")?,
        headers: Rc::new(to_header_list(&get(value, "headers")?)?),
        urls,
        ..Reply::default()
    };
    let socket = get(value, "webSocket")?;
    let extension = if socket.is_null() || socket.is_undefined() {
        Value::Undefined
    } else {
        object([("webSocket", to_program(socket)?)]).into()
    };
    Ok(response::create_extended(reply, to_body(value)?, extension))
}

fn to_blob(blob: &JsValue) -> Completion<(Option<Rc<dyn Source>>, JsString)> {
    let content: Rc<dyn Source> = Rc::new(EngineBlob::new(blob.clone())?);
    Ok((Some(content), get_text(blob, "type")?))
}

/// Bytes in one of the engine's blobs, which are read when something needs them.
pub(super) struct EngineBlob {
    pub(super) blob: JsValue,
    length: usize,
}

impl EngineBlob {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a length is an integer"
    )]
    fn new(blob: JsValue) -> Completion<Self> {
        let length = get(&blob, "size")?.as_f64().unwrap_or(0.0) as usize;
        Ok(Self { blob, length })
    }
}

impl Source for EngineBlob {
    fn len(&self) -> usize {
        self.length
    }

    #[expect(clippy::cast_precision_loss, reason = "no blob is that large")]
    fn slice(&self, from: usize, to: usize) -> Completion<Rc<dyn Source>> {
        let part = invoke(
            &self.blob,
            "slice",
            &[(from as f64).into(), (to as f64).into()],
        )?;
        Ok(Rc::new(Self::new(part)?))
    }

    fn read(&self) -> Completion<Read> {
        let bytes = invoke(&self.blob, "arrayBuffer", &[])?;
        listen(&bytes, |bytes| {
            Ok(js::create_uint8_array(read_bytes(&bytes)).into())
        })
        .map(Read::Later)
    }

    fn foreign(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

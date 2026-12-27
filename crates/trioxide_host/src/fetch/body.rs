//! The bodies of requests and responses (Fetch Standard §2.2.4 and §5.3).

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Call, Completion, Coroutine, Cyclic, Deferred, Instance, JsString, Link, Links,
    Nullable, Value,
};

use super::{
    decoded,
    form_data::{self, Append, FormData, Part},
    headers::HeaderList,
    mime::Mime,
};
use crate::{
    access::{call, get},
    blob,
    functions::closure,
    url::{form_pairs, form_text},
    web_streams::{
        common::Member,
        readable::{self, Readable, Reads, Request, Source, Stream},
        reader, tee,
    },
    webidl::{failure, illegal_invocation, to_dom_string, to_usv_string},
};

/// Bytes that a stream gives at once.
pub(crate) struct Whole {
    bytes: RefCell<Vec<u8>>,
    /// Whether nothing needs them after the stream.
    is_read_once: bool,
}

impl Whole {
    /// The bytes for the stream.
    pub(crate) fn take(&self) -> Vec<u8> {
        if self.is_read_once {
            self.bytes.take()
        } else {
            self.bytes.borrow().clone()
        }
    }
}

/// What a body was made of. Without that it can only be read once.
#[derive(Clone, Default)]
pub(crate) enum Origin {
    #[default]
    Unknown,
    Bytes(Rc<Whole>),
    /// A form or a blob.
    Object(Value),
}

/// "A body".
pub(crate) struct Body {
    pub(crate) stream: Stream,
    pub(crate) origin: Origin,
    pub(crate) length: Option<f64>,
}

impl Body {
    /// One that nothing is known of but its stream.
    pub(crate) const fn of(stream: Stream) -> Self {
        Self {
            stream,
            origin: Origin::Unknown,
            length: None,
        }
    }

    pub(crate) fn of_bytes(bytes: Vec<u8>, is_read_once: bool) -> Self {
        let length = number(bytes.len());
        let whole = Rc::new(Whole {
            bytes: RefCell::new(bytes),
            is_read_once,
        });
        let source = Source::Whole(Rc::clone(&whole));
        Self {
            stream: readable::create(source, 0.0, Value::Undefined, true),
            origin: Origin::Bytes(whole),
            length: Some(length),
        }
    }

    pub(crate) fn is_unusable(&self) -> bool {
        self.stream.is_locked() || self.stream.is_disturbed()
    }
}

/// The body that a request or response has, if any.
#[derive(Default)]
pub(crate) struct Slot {
    stream: Link<Readable>,
    origin: RefCell<Origin>,
    length: Cell<Option<f64>>,
}

impl Slot {
    pub(crate) fn trace(&self, links: &mut Links<'_, '_>) {
        links.link(&self.stream);
        if let Origin::Object(object) = &*self.origin.borrow() {
            links.any(object);
        }
    }

    pub(crate) fn get(&self) -> Option<Body> {
        Some(Body {
            stream: self.stream.get().object()?.clone(),
            origin: self.origin.borrow().clone(),
            length: self.length.get(),
        })
    }

    /// The property `body`.
    pub(crate) fn stream(&self) -> Value {
        let stream = self.stream.get();
        stream
            .object()
            .map_or(Value::Null, |it| js::face(it).into())
    }

    /// Whether something has read from it.
    pub(crate) fn is_read(&self) -> bool {
        let stream = self.stream.get();
        stream.object().is_some_and(|it| it.is_disturbed())
    }

    pub(crate) fn is_unusable(&self) -> bool {
        self.get().is_some_and(|it| it.is_unusable())
    }
}

/// What stands behind a `Request` or a `Response`.
pub(crate) trait Bodied: Cyclic {
    fn slot(&self) -> &Slot;
    fn header_list(&self) -> &HeaderList;
}

pub(crate) fn set_body<T: Bodied>(own: &Instance<T>, body: Option<Body>) {
    let (stream, origin, length) = match body {
        Some(body) => (Nullable::of(body.stream), body.origin, body.length),
        None => (Nullable::NULL, Origin::Unknown, None),
    };
    if let Origin::Object(object) = &origin {
        own.note(object);
    }
    own.link(|it| &it.slot().stream, stream);
    let _old = own.slot().origin.replace(origin);
    own.slot().length.set(length);
}

/// "Clone" a body: `own` keeps one of the two.
pub(crate) fn clone_body<T: Bodied>(own: &Instance<T>) -> Completion<Option<Body>> {
    let Some(body) = own.slot().get() else {
        return Ok(None);
    };
    let [first, second] = tee::tee(&body.stream)?;
    own.link(|it| &it.slot().stream, Nullable::of(first));
    Ok(Some(Body {
        stream: second,
        ..body
    }))
}

/// Web IDL's `BodyInit`.
pub(crate) enum BodyInit {
    Text(JsString),
    Stream(Stream),
    /// An `ArrayBuffer` or a view.
    Bytes(Value),
    Blob(Value),
    Form(Instance<FormData>),
    Params(String),
    /// Chunks from an asynchronous iterable.
    Iterable(Value),
}

pub(crate) fn to_body_init(value: &Value, prefix: &str, argument: &str) -> Completion<BodyInit> {
    if matches!(value, Value::String(_)) {
        return Ok(BodyInit::Text(to_usv_string(value)?));
    }
    if let Some(stream) = js::instance_behind(value) {
        return Ok(BodyInit::Stream(stream));
    }
    // A blob has none unless a program gives it one.
    let is_iterable = !value.is_nullish()
        && js::to_boolean(&js::get_v(value, &js::Symbol::async_iterator().into())?);
    if blob::is_blob(value) {
        return Ok(BodyInit::Blob(value.clone()));
    }
    if is_iterable {
        return Ok(BodyInit::Iterable(value.clone()));
    }
    if js::with_bytes(value, |_| ()).is_some() {
        let buffer = js::viewed_part(value).map_or_else(|| value.clone(), |(it, ..)| it.into());
        if crate::common::is_instance(&buffer, "SharedArrayBuffer")? {
            return Err(failure("ArrayBuffer", "SharedArrayBuffer is not allowed."));
        }
        if js::to_boolean(&get!(&buffer, "resizable")) {
            let message = "Received a resizable ArrayBuffer.";
            return Err(failure("ArrayBuffer", message));
        }
        return Ok(BodyInit::Bytes(value.clone()));
    }
    if let Some(form) = js::instance_behind(value) {
        return Ok(BodyInit::Form(form));
    }
    if let Some(text) = form_text(value) {
        return Ok(BodyInit::Params(text));
    }
    Ok(BodyInit::Text(to_dom_string(value, prefix, argument)?))
}

/// "Extract" a body, and its type. `is_read_once` says that nothing needs the bytes after the stream.
pub(crate) fn extract(
    init: BodyInit,
    is_kept_alive: bool,
    is_read_once: bool,
) -> Completion<(Body, Option<JsString>)> {
    let keepalive = || js::type_error("keepalive");
    Ok(match init {
        BodyInit::Text(text) => (
            Body::of_bytes(text.to_utf8().into_owned(), is_read_once),
            Some("text/plain;charset=UTF-8".into()),
        ),
        BodyInit::Params(text) => (
            Body::of_bytes(text.into_bytes(), is_read_once),
            Some("application/x-www-form-urlencoded;charset=UTF-8".into()),
        ),
        BodyInit::Bytes(value) => {
            let bytes = js::with_bytes(&value, <[u8]>::to_vec);
            (
                Body::of_bytes(bytes.unwrap_or_default(), is_read_once),
                None,
            )
        }
        BodyInit::Stream(_) | BodyInit::Iterable(_) if is_kept_alive => return Err(keepalive()),
        BodyInit::Stream(stream) => {
            let body = Body::of(stream);
            if body.is_unusable() {
                let message = "Response body object should not be disturbed or locked";
                return Err(js::type_error(message));
            }
            (body, None)
        }
        BodyInit::Blob(value) => {
            let kind = js::to_string(&get!(&value, "type"))?;
            let body = Body {
                stream: stream_of_blob(&value)?,
                length: Some(js::to_number(&get!(&value, "size"))?),
                origin: Origin::Object(value),
            };
            (body, (!kind.is_empty()).then_some(kind))
        }
        BodyInit::Form(form) => {
            let (parts, kind) = form_data::to_multipart(&form)?;
            let mut length = 0.0;
            for part in &parts {
                length += match part {
                    Part::Bytes(bytes) => number(bytes.len()),
                    Part::File(file) => js::to_number(&get!(file, "size"))?,
                };
            }
            let body = Body {
                stream: stream_of_parts(parts),
                origin: Origin::Object(js::face(&form).into()),
                length: Some(length),
            };
            (body, Some(kind.into()))
        }
        BodyInit::Iterable(value) => (Body::of(stream_of(&value)), None),
    })
}

/// The body that a redirected request has again, if it is known what it was made of.
pub(crate) fn extract_again(origin: Origin) -> Completion<Option<Body>> {
    let init = match origin {
        Origin::Unknown => return Ok(None),
        Origin::Bytes(whole) => return Ok(Some(Body::of_bytes(whole.take(), false))),
        Origin::Object(object) => match js::instance_behind(&object) {
            Some(form) => BodyInit::Form(form),
            None => BodyInit::Blob(object),
        },
    };
    Ok(Some(extract(init, false, false)?.0))
}

#[expect(clippy::cast_precision_loss, reason = "bodies are shorter")]
const fn number(length: usize) -> f64 {
    length as f64
}

fn stream_of_blob(blob: &Value) -> Completion<Stream> {
    let stream = call!(blob, "stream");
    js::instance_behind(&stream).ok_or_else(|| js::type_error("not a stream"))
}

/// Does what the controller's `close` does, also for a reader that waits with its own buffer.
fn end(controller: &Value) -> Completion<()> {
    call!(controller, "close");
    let request = get!(controller, "byobRequest");
    if !request.is_nullish() {
        call!(&request, "respond", 0);
    }
    Ok(())
}

/// The parts of a form that are left, and the stream of the file that is read now.
struct Parts {
    left: RefCell<VecDeque<Part>>,
    current: RefCell<Option<Stream>>,
}

fn stream_of_parts(parts: Vec<Part>) -> Stream {
    let parts = Rc::new(Parts {
        left: RefCell::new(parts.into()),
        current: RefCell::default(),
    });
    let canceled = Rc::clone(&parts);
    let pull = js::native_closure("", move |call| {
        let (parts, controller) = (Rc::clone(&parts), call.argument(0));
        js::async_function_start(|coroutine| async move {
            loop {
                let current = parts.current.borrow().clone();
                if let Some(stream) = current {
                    if let Some(chunk) = next_chunk(&coroutine, &stream).await? {
                        call!(&controller, "enqueue", chunk);
                        return Ok(Value::Undefined);
                    }
                    let _ended = parts.current.take();
                }
                let next = parts.left.borrow_mut().pop_front();
                match next {
                    Some(Part::Bytes(bytes)) => {
                        call!(&controller, "enqueue", js::create_uint8_array(bytes));
                        return Ok(Value::Undefined);
                    }
                    Some(Part::File(file)) => {
                        let stream = stream_of_blob(&file)?;
                        reader::lock(&stream, false)?;
                        *parts.current.borrow_mut() = Some(stream);
                    }
                    None => {
                        end(&controller)?;
                        return Ok(Value::Undefined);
                    }
                }
            }
        })
    });
    let cancel = js::native_closure("", move |call| {
        let _left = canceled.left.take();
        let current = canceled.current.take();
        Ok(current.map_or(Value::Undefined, |it| {
            readable::cancel(&it, call.argument(0))
        }))
    });
    readable::create(Source::Own { pull, cancel }, 0.0, Value::Undefined, true)
}

/// The bytes that an asynchronous iterable gives, which can be text.
fn stream_of(iterable: &Value) -> Stream {
    let started = js::get_v(iterable, &js::Symbol::async_iterator().into())
        .and_then(|start| js::call(&start, iterable, &[]));
    let (iterator, error) = match started {
        Ok(iterator) => (iterator, None),
        Err(throw) => (Value::Undefined, Some(throw)),
    };
    let pull = closure([&iterator], |call| {
        let ([iterator], controller) = (call.values(), call.argument(0));
        let iterator = iterator.clone();
        js::async_function_start(|coroutine| async move {
            let step = call!(&iterator, "next");
            let step = coroutine.await_value(step).await?;
            let is_done = js::to_boolean(&get!(&step, "done"));
            let value = get!(&step, "value");
            if is_done {
                let end = closure([&controller], |call| {
                    let [controller] = call.values();
                    end(controller)?;
                    Ok(Value::Undefined)
                });
                let queue = js::host_global_at(js::site!("queueMicrotask"))?;
                js::call(&queue, &Value::Undefined, &[end])?;
                return Ok(Value::Undefined);
            }
            let bytes = match &value {
                Value::String(text) => js::create_uint8_array(text.to_utf8().into_owned()).into(),
                value => {
                    let class = js::host_global_at(js::site!("Uint8Array"))?;
                    js::evaluate_new(&class, std::slice::from_ref(value), "Uint8Array")?
                }
            };
            if js::with_bytes(&bytes, <[u8]>::is_empty) != Some(true) {
                call!(&controller, "enqueue", bytes);
            }
            Ok(Value::Undefined)
        })
    });
    let cancel = closure([&iterator], |call| {
        let [iterator] = call.values();
        let iterator = iterator.clone();
        js::async_function_start(|coroutine| async move {
            let result = call!(&iterator, "return");
            coroutine.await_value(result).await?;
            Ok(Value::Undefined)
        })
    });
    let stream = readable::create(Source::Own { pull, cancel }, 0.0, Value::Undefined, true);
    if let Some(throw) = error {
        readable::fail(&stream, throw.into_value());
    }
    stream
}

/// Waits for a chunk.
struct Reading {
    promise: Deferred,
    chunk: Rc<RefCell<Option<Value>>>,
}

impl Reads for Reading {
    fn chunk(&self, value: Value) {
        *self.chunk.borrow_mut() = Some(value);
        self.promise.resolve(Value::Undefined);
    }

    fn close(&self) {
        self.promise.resolve(Value::Undefined);
    }

    fn error(&self, error: Value) {
        self.promise.reject(error);
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.any(&self.promise.promise());
        if let Some(chunk) = &*self.chunk.borrow() {
            links.any(chunk);
        }
    }
}

/// The next chunk of a locked stream, or nothing at its end.
pub(crate) async fn next_chunk(
    coroutine: &Coroutine,
    stream: &Stream,
) -> Completion<Option<Value>> {
    let chunk = Rc::default();
    let promise = Deferred::new();
    let result = promise.promise();
    let reading = Reading {
        promise,
        chunk: Rc::clone(&chunk),
    };
    readable::read(stream, Request::Own(Box::new(reading)));
    coroutine.await_value(result).await?;
    Ok(chunk.take())
}

/// All the bytes of a locked stream.
pub(crate) async fn read_bytes(coroutine: &Coroutine, stream: &Stream) -> Completion<Vec<u8>> {
    let mut all = Vec::new();
    while let Some(chunk) = next_chunk(coroutine, stream).await? {
        if !js::is_uint8_array(&chunk) {
            return Err(js::type_error("Received non-Uint8Array chunk"));
        }
        js::with_bytes(&chunk, |bytes| all.extend_from_slice(bytes));
    }
    Ok(all)
}

/// What a program gets of a body's bytes.
type Convert = fn(Vec<u8>, &HeaderList) -> Completion;

/// The members that `Request` and `Response` share.
pub(crate) const fn members<T: Bodied + 'static>() -> [Member; 6] {
    [
        Member::Method("blob", 0, |call| {
            consume::<T>(call, |bytes, headers| {
                let kind = Mime::of(headers).map_or_else(String::new, |it| it.serialize());
                Ok(blob::of_bytes(bytes, &kind))
            })
        }),
        Member::Method("arrayBuffer", 0, |call| {
            consume::<T>(call, |bytes, _| Ok(js::array_buffer(bytes)))
        }),
        Member::Method("text", 0, |call| {
            consume::<T>(call, |bytes, _| Ok(decoded(&bytes).into()))
        }),
        Member::Method("json", 0, |call| {
            consume::<T>(call, |bytes, _| {
                let json = js::host_global_at(js::site!("JSON"))?;
                Ok(call!(&json, "parse", decoded(&bytes)))
            })
        }),
        Member::Method("formData", 0, |call| consume::<T>(call, to_form_data)),
        Member::Method("bytes", 0, |call| {
            consume::<T>(call, |bytes, _| Ok(js::create_uint8_array(bytes).into()))
        }),
    ]
}

#[expect(clippy::needless_pass_by_value, reason = "as the others")]
fn to_form_data(bytes: Vec<u8>, headers: &HeaderList) -> Completion {
    let kind = Mime::of(headers);
    match kind.as_ref().map(|it| it.essence.as_str()) {
        Some("multipart/form-data") => {
            let boundary = kind.as_ref().and_then(|it| it.parameter("boundary"));
            let form = form_data::parse_multipart(&bytes, boundary.unwrap_or("undefined"))?;
            let form = form.ok_or_else(|| js::type_error("Failed to parse body as FormData."))?;
            Ok(js::face(&form).into())
        }
        Some("application/x-www-form-urlencoded") => {
            let form = form_data::create();
            for [name, value] in form_pairs(&decoded(&bytes)) {
                form.append(name, value.into());
            }
            Ok(js::face(&form).into())
        }
        _ => Err(js::type_error(
            "Content-Type was not one of \"multipart/form-data\" or \
             \"application/x-www-form-urlencoded\".",
        )),
    }
}

/// "Consume" a body.
fn consume<T: Bodied + 'static>(call: &Call<'_>, convert: Convert) -> Completion {
    let own = js::instance_behind::<T>(call.this).ok_or_else(illegal_invocation);
    js::async_function_start(move |coroutine| async move {
        let own = own?;
        let body = own.slot().get();
        if body.as_ref().is_some_and(Body::is_unusable) {
            let message = "Body is unusable: Body has already been read";
            return Err(js::type_error(message).into());
        }
        // The promise that the method returns follows this one, which settles first, as in undici.
        let result = Deferred::new();
        if let Some(body) = body {
            reader::lock(&body.stream, false)?;
            let bytes = read_bytes(&coroutine, &body.stream).await;
            coroutine.await_value(Value::Undefined).await?;
            result.settle(bytes.and_then(|bytes| convert(bytes, own.header_list())));
            coroutine.await_value(Value::Undefined).await?;
        } else {
            result.settle(convert(Vec::new(), own.header_list()));
        }
        Ok(result.promise())
    })
}

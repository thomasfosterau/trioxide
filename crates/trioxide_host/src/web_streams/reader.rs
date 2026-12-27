//! `ReadableStreamDefaultReader` and `ReadableStreamBYOBReader` (Streams Standard §4.4 and §4.5).

use std::{cell::RefCell, collections::VecDeque};

use trioxide_ecma::{
    self as js, Call, Completion, Deferred, ErrorKind, Face, Header, Instance, Link, Nullable,
    Value,
};

use super::{
    bytes,
    common::{
        Class, Member, Promised, check_new, constructed, faces, invalid_state, invalid_this,
        invalid_value, nullable_object, promised, record, resolved, show_as,
    },
    readable::{self, Lock, Readable, Request, State, Stream},
};
use crate::{
    access::get,
    errors::{invalid_type, out_of_range},
};

/// What stands behind a reader of either kind.
pub(crate) struct Reader {
    header: Header,
    face: Face,
    /// The stream, until the reader releases it.
    stream: Link<Readable>,
    is_byob: bool,
    /// What `closed` is once the stream is released.
    closed: RefCell<Promised>,
}

record!(
    Reader,
    |own| if own.is_byob {
        &BYOB_FACES
    } else {
        &READER_FACES
    },
    [],
    |this, links| {
        links.link(&this.stream);
        this.closed.borrow().trace(links);
    }
);

const READER: &str = "ReadableStreamDefaultReader";
const BYOB: &str = "ReadableStreamBYOBReader";

thread_local! {
    pub(super) static READERS: Class = class(READER, |call| construct(call, false), read);
    pub(super) static BYOB_READERS: Class = class(
        BYOB,
        |call| construct(call, true),
        |call| promised(read_into(call)),
    );
}

faces! {
    READERS = READER_FACES,
    BYOB_READERS = BYOB_FACES,
}

fn class(name: &'static str, construct: js::Code, read: js::Code) -> Class {
    let is_byob = name == BYOB;
    // Functions without anything captured, so each kind has its own.
    let (closed, release, cancel, inspect): (js::Code, js::Code, js::Code, js::Code) = if is_byob {
        (
            |call| closed_of(call, true),
            |call| release_lock(call, true),
            |call| cancel_with(call, true),
            |call| show(call, true),
        )
    } else {
        (
            |call| closed_of(call, false),
            |call| release_lock(call, false),
            |call| cancel_with(call, false),
            |call| show(call, false),
        )
    };
    let members = [
        Member::Get("closed", closed),
        Member::Method("read", u32::from(is_byob), read),
        Member::Method("releaseLock", 0, release),
        Member::Method("cancel", 0, cancel),
    ];
    Class::new(name, 1, construct, &members, inspect).tagged(name)
}

/// Locks a stream for a reader, or for the library itself.
pub(crate) fn lock(stream: &Stream, is_byob: bool) -> Completion<()> {
    if stream.is_locked() {
        return Err(invalid_state("ReadableStream is locked"));
    }
    let closed = match stream.state.get() {
        State::Readable => Promised::default(),
        State::Closed => Promised::resolved(),
        State::Errored => Promised::rejected(stream.error.get()),
    };
    *stream.lock.borrow_mut() = Some(Lock {
        is_byob,
        requests: VecDeque::new(),
        closed,
    });
    Ok(())
}

/// Runs `code` once a stream that is locked closes, fails or is released.
#[cfg(feature = "web_adapters")]
pub(crate) fn when_released_or_closed<T: js::Cyclic>(
    stream: &Stream,
    own: &Instance<T>,
    code: js::StepCode<T>,
) {
    if let Some(lock) = &*stream.lock.borrow() {
        lock.closed.then(own, Value::Undefined, code);
    }
}

/// Releases a stream. Its reads that still wait fail. The result is what the `closed` of its reader
/// is from now on.
pub(crate) fn release(stream: &Stream) -> Promised {
    let Some(lock) = stream.lock.take() else {
        return Promised::default();
    };
    let error = invalid_state("Reader released").into_value();
    lock.closed.fail(error);
    if let Some(bytes) = &stream.bytes {
        bytes.release();
    }
    if !lock.requests.is_empty() {
        let releasing = invalid_state("Releasing reader").into_value();
        for request in lock.requests {
            request.error(releasing.clone());
        }
    }
    lock.closed
}

fn acquire(stream: &Stream, is_byob: bool) -> Completion<Instance<Reader>> {
    lock(stream, is_byob)?;
    let reader = Instance::new(Reader {
        header: Header::new(),
        face: Face::default(),
        stream: Link::default(),
        is_byob,
        closed: RefCell::default(),
    });
    reader.start_link(|it| &it.stream, Nullable::of(stream.clone()));
    Ok(reader)
}

fn check_bytes(stream: &Stream) -> Completion<()> {
    if stream.bytes.is_some() {
        return Ok(());
    }
    let stream = js::face(stream).into();
    let reason = "must be a byte stream";
    Err(invalid_value(
        ErrorKind::Type,
        "argument 'stream'",
        &stream,
        reason,
    ))
}

fn construct(call: &Call<'_>, is_byob: bool) -> Completion {
    let (name, classes) = if is_byob {
        (BYOB, &BYOB_READERS)
    } else {
        (READER, &READERS)
    };
    check_new(call, name)?;
    let stream = js::instance_behind::<Readable>(call.borrowed(0)).ok_or_else(|| {
        let expected = "an instance of ReadableStream";
        invalid_type("stream", expected, call.borrowed(0))
    })?;
    if is_byob && !stream.is_locked() {
        check_bytes(&stream)?;
    }
    let reader = acquire(&stream, is_byob)?;
    classes.with(|class| constructed(call, &reader, &class.prototype))
}

/// `ReadableStream.prototype.getReader`.
pub(super) fn get_reader(call: &Call<'_>) -> Completion {
    let stream = super::common::this::<Readable>(call, "ReadableStream")?;
    let options = nullable_object(call.borrowed(0), "options")?;
    let mode = get!(&options, "mode");
    let is_byob = !mode.is_undefined();
    if is_byob {
        if js::to_string(&mode)?.as_ascii() != Some("byob") {
            let what = "property 'options.mode'";
            return Err(invalid_value(ErrorKind::Type, what, &mode, "is invalid"));
        }
        if !stream.is_locked() {
            check_bytes(&stream)?;
        }
    }
    Ok(js::face(&acquire(&stream, is_byob)?).into())
}

fn this_reader(call: &Call<'_>, is_byob: bool) -> Completion<Instance<Reader>> {
    js::instance_behind::<Reader>(call.this)
        .filter(|reader| reader.is_byob == is_byob)
        .ok_or_else(|| invalid_this(if is_byob { BYOB } else { READER }))
}

impl Reader {
    fn stream(&self) -> Completion<Stream> {
        let detached = || invalid_state("The reader is not attached to a stream");
        self.stream.get().object().cloned().ok_or_else(detached)
    }
}

fn closed_promise(reader: &Reader) -> Value {
    if let Some(stream) = reader.stream.get().object()
        && let Some(lock) = &*stream.lock.borrow()
    {
        return lock.closed.promise();
    }
    reader.closed.borrow().promise()
}

fn closed_of(call: &Call<'_>, is_byob: bool) -> Completion {
    promised(this_reader(call, is_byob).map(|reader| closed_promise(&reader)))
}

fn release_lock(call: &Call<'_>, is_byob: bool) -> Completion {
    let reader = this_reader(call, is_byob)?;
    if let Some(stream) = reader.stream.get().object() {
        *reader.closed.borrow_mut() = release(stream);
        reader.link(|it| &it.stream, Nullable::default());
    }
    Ok(Value::Undefined)
}

fn cancel_with(call: &Call<'_>, is_byob: bool) -> Completion {
    let stream = this_reader(call, is_byob).and_then(|reader| reader.stream());
    promised(stream.map(|stream| readable::cancel(&stream, call.argument(0))))
}

fn show(call: &Call<'_>, is_byob: bool) -> Completion {
    let reader = this_reader(call, is_byob)?;
    let stream = reader.stream.get();
    let stream = stream.object();
    let waiting = stream.map_or(0, |it| {
        it.lock
            .borrow()
            .as_ref()
            .map_or(0, |lock| lock.requests.len())
    });
    let (name, requests) = if is_byob {
        (BYOB, "readIntoRequests")
    } else {
        (READER, "readRequests")
    };
    let properties = [
        (
            "stream",
            stream.map(|it| js::face(it).into()).unwrap_or_default(),
        ),
        (requests, waiting.into()),
        ("close", closed_promise(&reader)),
    ];
    show_as(call, name, properties)
}

fn read(call: &Call<'_>) -> Completion {
    promised(this_reader(call, false).and_then(|reader| {
        let stream = reader.stream()?;
        let promise = Deferred::new();
        let result = promise.promise();
        readable::read(&stream, Request::Promise(promise));
        Ok(result)
    }))
}

/// How much a read has to fill at least, in elements.
fn least_of(view: &Value, options: &Value) -> Completion<f64> {
    let options = nullable_object(options, "options")?;
    let min = get!(&options, "min");
    let min = if min.is_undefined() { 1.into() } else { min };
    let (buffer, _, length) = js::viewed_part(view).expect("the caller has checked it");
    if length == 0 || js::buffer_length(&buffer.into()).unwrap_or(0) == 0 {
        return Err(invalid_state(
            "View or Viewed ArrayBuffer is zero-length or detached",
        ));
    }
    let Value::Number(least) = &min else {
        return Err(invalid_type("options.min", "of type number", &min));
    };
    let least = least.get();
    let what = "property 'options.min'";
    if !least.is_finite() || least.fract() != 0.0 {
        let reason = "must be an integer";
        return Err(invalid_value(ErrorKind::Type, what, &min, reason));
    }
    if least <= 0.0 {
        let reason = "must be greater than 0";
        return Err(invalid_value(ErrorKind::Type, what, &min, reason));
    }
    let count = get!(view, "length");
    let (most, name) = match count {
        Value::Number(count) => (count.get(), "length"),
        _ => (bytes::number(length), "byteLength"),
    };
    if least > most {
        let range = format!("<= view.{name}");
        return Err(out_of_range("options.min", &range, &min));
    }
    Ok(least)
}

fn read_into(call: &Call<'_>) -> Completion {
    let reader = this_reader(call, true)?;
    let view = call.borrowed(0);
    if js::viewed_part(view).is_none() {
        return Err(invalid_type("view", bytes::VIEWS, view));
    }
    let least = least_of(view, call.borrowed(1))?;
    let stream = reader.stream()?;
    let promise = Deferred::new();
    let result = promise.promise();
    let request = Request::Promise(promise);
    stream.is_disturbed.set(true);
    if stream.state.get() == State::Errored {
        request.error(stream.error.get());
    } else {
        bytes::pull_into(&stream, view, least, request)?;
    }
    Ok(resolved(result))
}

//! `http.IncomingMessage`: a request that a server got, or the response to one of the program's.

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, FunctionKind, JsString, Object, Symbol, Value,
};

use super::{classes, lower};
use crate::{
    access::{call, get, is, put},
    net,
    streams::{self, Class, constructed_by, emit, readable_of},
};

thread_local! {
    /// The headers and trailers that a program asked for.
    static HEADERS: Symbol = Symbol::new(Some("kHeaders".into()));
    static TRAILERS: Symbol = Symbol::new(Some("kTrailers".into()));
}

/// `new IncomingMessage(socket)`.
fn construct(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.incoming, start)
}

/// Header and version metadata for initializing an unpatched `IncomingMessage` in one pass.
pub(super) struct RequestFields {
    pub minor: u8,
    pub version: Value,
    pub joins: Value,
    pub url: Value,
    pub method: Value,
    pub raw_headers: Value,
    pub is_upgrade: bool,
}

/// Does what the constructor does for a new message.
pub(super) fn start(message: &Value, socket: &Value) -> Completion<()> {
    let empty = || Value::from(js::create_array_from_list([]));
    start_with(
        message,
        socket,
        [
            Value::Null,
            Value::Null,
            Value::Null,
            empty(),
            false.into(),
            Value::Null,
            js::string!(""),
            Value::Null,
        ],
    )
}

/// Initializes an unpatched request `IncomingMessage` with its parsed head fields in a single pass,
/// avoiding a throwaway empty `rawHeaders` array and duplicate property writes.
pub(super) fn start_request(
    message: &Value,
    socket: &Value,
    fields: RequestFields,
) -> Completion<()> {
    start_with(
        message,
        socket,
        [
            1.into(),
            u32::from(fields.minor).into(),
            fields.version,
            fields.raw_headers,
            fields.joins,
            fields.is_upgrade.into(),
            fields.url,
            fields.method,
        ],
    )
}

fn start_with(message: &Value, socket: &Value, head: [Value; 8]) -> Completion<()> {
    let mark = if js::to_boolean(socket) {
        get!(socket, "readableHighWaterMark")
    } else {
        Value::Undefined
    };
    streams::start_readable_with_mark(message, &mark)?;
    if let Some(state) = readable_of!(message) {
        state.reading_more.set(true);
    }
    let [
        major,
        minor,
        version,
        raw_headers,
        joins,
        upgrade,
        url,
        method,
    ] = head;
    js::put_values_at(
        message,
        js::run!(
            "socket",
            "httpVersionMajor",
            "httpVersionMinor",
            "httpVersion",
            "complete",
            "rawHeaders",
            "rawTrailers",
            "joinDuplicateHeaders",
            "aborted",
            "upgrade",
            "url",
            "method",
            "statusCode",
            "statusMessage",
            "_consumed",
            "_dumped"
        ),
        [
            socket.clone(),
            major,
            minor,
            version,
            false.into(),
            raw_headers,
            js::create_array_from_list([]).into(),
            joins,
            false.into(),
            upgrade,
            url,
            method,
            Value::Null,
            Value::Null,
            false.into(),
            false.into(),
        ],
    )
}

/// Whether only the first header with this name counts. The values of others are joined.
fn counts_once(name: &str) -> bool {
    matches!(
        name,
        "age"
            | "authorization"
            | "content-length"
            | "content-type"
            | "etag"
            | "expires"
            | "from"
            | "host"
            | "if-modified-since"
            | "if-unmodified-since"
            | "last-modified"
            | "location"
            | "max-forwards"
            | "proxy-authorization"
            | "referer"
            | "retry-after"
            | "server"
            | "user-agent"
    )
}

/// Names in lower case and values, from a list with both in turn.
fn pairs(raw: &Value) -> Completion<Vec<(JsString, Value)>> {
    let list = js::create_list_from_array_like(raw)?;
    let (pairs, _) = list.as_chunks::<2>();
    let pair = |[name, value]: &[Value; 2]| Ok((lower(&js::to_string(name)?), value.clone()));
    pairs.iter().map(pair).collect()
}

/// The headers of a message as an object.
fn joined(raw: &Value, joins_all: bool) -> Completion<Object> {
    enum Joined {
        Text(Value),
        Cookies(Vec<Value>),
    }
    let pairs = pairs(raw)?;
    let mut index: Option<std::collections::HashMap<JsString, usize>> =
        (pairs.len() > 8).then(|| std::collections::HashMap::with_capacity(pairs.len()));
    let mut all: Vec<(JsString, Joined)> = Vec::with_capacity(pairs.len());
    for (name, value) in pairs {
        let existing = match &index {
            Some(map) => map.get(&name).map(|&slot| &mut all[slot].1),
            None => all
                .iter_mut()
                .find(|(own, _)| *own == name)
                .map(|it| &mut it.1),
        };
        match existing {
            Some(Joined::Cookies(cookies)) => cookies.push(value),
            Some(Joined::Text(text)) => {
                let known = name.as_ascii().unwrap_or_default();
                let separator = match known {
                    "cookie" => "; ",
                    _ if joins_all || !counts_once(known) => ", ",
                    _ => continue,
                };
                let both = [
                    js::to_string(text)?,
                    separator.into(),
                    js::to_string(&value)?,
                ];
                *text = both[0].concat(&both[1]).concat(&both[2]).into();
            }
            None if name.as_ascii() == Some("set-cookie") => {
                let slot = all.len();
                if let Some(map) = &mut index {
                    map.insert(name.clone(), slot);
                }
                all.push((name, Joined::Cookies(vec![value])));
            }
            // As an assignment, which this name is special for.
            None if name.as_ascii() == Some("__proto__") => {}
            None => {
                let slot = all.len();
                if let Some(map) = &mut index {
                    map.insert(name.clone(), slot);
                }
                all.push((name, Joined::Text(value)));
            }
        }
    }
    let headers = Object::new();
    for (name, value) in all {
        let value = match value {
            Joined::Text(text) => text,
            Joined::Cookies(cookies) => js::create_array_from_list(cookies).into(),
        };
        headers.define_value(&name, value, Attributes::ALL);
    }
    Ok(headers)
}

/// Every value of each header.
fn distinct(raw: &Value) -> Completion {
    let mut all: Vec<(JsString, Vec<Value>)> = Vec::new();
    for (name, value) in pairs(raw)? {
        match all.iter_mut().find(|(own, _)| *own == name) {
            Some((_, values)) => values.push(value),
            None => all.push((name, vec![value])),
        }
    }
    let headers = Object::create(None);
    for (name, values) in all {
        headers.define_value(&name, js::create_array_from_list(values), Attributes::ALL);
    }
    Ok(headers.into())
}

/// A getter for headers that are made when a program first asks for them.
macro_rules! made_once {
    ($symbol:ident, $raw:literal) => {
        |call: &Call<'_>| {
            let site = js::site!(symbol $symbol.with(Clone::clone));
            let own = js::get_v_at(call.this, site)?;
            if !own.is_nullish() {
                return Ok(own);
            }
            let made: Value =
                joined(&get!(call.this, $raw), is!(call.this, "joinDuplicateHeaders"))?.into();
            if let Value::Object(message) = call.this {
                let symbol = $symbol.with(Clone::clone);
                message.define_value(symbol, made.clone(), Attributes::HIDDEN);
            }
            Ok(made)
        }
    };
}

macro_rules! replaced {
    ($symbol:ident) => {
        |call: &Call<'_>| {
            if let Value::Object(message) = call.this {
                let symbol = $symbol.with(Clone::clone);
                message.define_value(symbol, call.argument(0), Attributes::HIDDEN);
            }
            Ok(Value::Undefined)
        }
    };
}

/// `setTimeout(delay, callback)`.
fn set_timeout(call: &Call<'_>) -> Completion {
    let (message, callback) = (call.this, call.borrowed(1));
    if js::to_boolean(callback) {
        call!(message, "on", js::string!("timeout"), callback.clone());
    }
    call!(&get!(message, "socket"), "setTimeout", call.argument(0));
    Ok(message.clone())
}

fn read(call: &Call<'_>) -> Completion {
    let message = call.this;
    if !is!(message, "_consumed") {
        if let Some(state) = readable_of!(message) {
            state.reading_more.set(false);
        }
        put!(message, "_consumed", true);
    }
    let socket = get!(message, "socket");
    if is!(&socket, "readable") {
        net::read_on(&socket)?;
    }
    Ok(Value::Undefined)
}

/// `_destroy(error, callback)`.
fn destroy(call: &Call<'_>) -> Completion {
    let (message, error, callback) = (call.this, call.argument(0), call.argument(1));
    if !is!(message, "readableEnded") || !is!(message, "complete") {
        put!(message, "aborted", true);
        emit!(message, "aborted")?;
    }
    let socket = get!(message, "socket");
    if js::to_boolean(&socket) && !is!(&socket, "destroyed") && is!(message, "aborted") {
        call!(&socket, "destroy", error.clone());
        let values = [message, &error, &callback];
        let captured = js::captured([], values, []);
        let done = js::function_create(FunctionKind::Method, &js::key!(""), 1, captured, |call| {
            let [message, error, callback] = call.values();
            let mut reason = call.argument(0);
            let is_expected = !reason.is_nullish()
                && js::is_text(&get!(&reason, "code"), "ERR_STREAM_PREMATURE_CLOSE");
            if is_expected || !js::to_boolean(&reason) {
                reason = error.clone();
            }
            finish_destroying(message, reason, callback);
            Ok(Value::Undefined)
        });
        streams::finished_once(&socket, &done.into())?;
    } else {
        finish_destroying(message, error, &callback);
    }
    Ok(Value::Undefined)
}

fn finish_destroying(message: &Value, error: Value, callback: &Value) {
    let (message, callback) = (message.clone(), callback.clone());
    js::next_tick(move || {
        // Nobody has to listen for a client that leaves.
        let count = call!(&message, "listenerCount", js::string!("error"));
        let is_heard = js::is_greater_than(&count, 0.0)?;
        let error = if is_heard { error } else { Value::Null };
        js::call(&callback, &Value::Undefined, &[error])
    });
}

/// `_dump()`: drops the rest of the body.
pub(super) fn dump(message: &Value) -> Completion<()> {
    if !is!(message, "_dumped") {
        put!(message, "_dumped", true);
        call!(message, "resume");
    }
    Ok(())
}

pub(super) fn make_class() -> Completion<Class> {
    let readable = streams::readable_class()?;
    let (constructor, prototype) =
        js::native_class("IncomingMessage", 1, Some(&readable), construct)?;
    let shown = Attributes::ALL;
    prototype.define_accessor(
        "connection",
        |call| Ok(get!(call.this, "socket")),
        Some(|call| {
            put!(call.this, "socket", call.argument(0));
            Ok(Value::Undefined)
        }),
        shown,
    );
    let headers = made_once!(HEADERS, "rawHeaders");
    prototype.define_accessor("headers", headers, Some(replaced!(HEADERS)), shown);
    let trailers = made_once!(TRAILERS, "rawTrailers");
    prototype.define_accessor("trailers", trailers, Some(replaced!(TRAILERS)), shown);
    let distinct_headers = |call: &Call<'_>| distinct(&get!(call.this, "rawHeaders"));
    prototype.define_accessor("headersDistinct", distinct_headers, None, shown);
    let distinct_trailers = |call: &Call<'_>| distinct(&get!(call.this, "rawTrailers"));
    prototype.define_accessor("trailersDistinct", distinct_trailers, None, shown);
    prototype.define_functions(&[
        ("setTimeout", 2, set_timeout),
        ("_read", 1, read),
        ("_destroy", 2, destroy),
        ("_dump", 0, |call| {
            dump(call.this)?;
            Ok(Value::Undefined)
        }),
    ]);
    Ok(Class {
        constructor,
        prototype,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_handles_duplicates_cookies_proto_and_many_headers() {
        let raw = js::create_array_from_list([
            "Host".into(),
            "first.test".into(),
            "host".into(),
            "second.test".into(),
            "Cookie".into(),
            "a=1".into(),
            "cookie".into(),
            "b=2".into(),
            "Set-Cookie".into(),
            "s=1".into(),
            "set-cookie".into(),
            "s=2".into(),
            "__proto__".into(),
            "ignored".into(),
            "X-Dup".into(),
            "one".into(),
            "x-dup".into(),
            "two".into(),
            "X-1".into(),
            "1".into(),
            "X-2".into(),
            "2".into(),
            "X-3".into(),
            "3".into(),
            "X-4".into(),
            "4".into(),
            "X-5".into(),
            "5".into(),
            "X-6".into(),
            "6".into(),
        ])
        .into();

        let headers: Value = joined(&raw, false).unwrap().into();
        let header = |name| js::get_v_at(&headers, name).unwrap();
        assert!(js::is_text(&header(js::site!("host")), "first.test"));
        assert!(js::is_text(&header(js::site!("cookie")), "a=1; b=2"));
        assert!(js::is_text(&header(js::site!("x-dup")), "one, two"));
        assert!(js::is_text(&header(js::site!("x-6")), "6"));
        let set_cookie = header(js::site!("set-cookie"));
        let list = js::create_list_from_array_like(&set_cookie).unwrap();
        assert_eq!(list.len(), 2);
        assert!(js::is_text(&list[0], "s=1"));
        assert!(js::is_text(&list[1], "s=2"));
        let own = headers.as_object().unwrap();
        assert!(
            own.get_own_property(&js::key!("__proto__"))
                .unwrap()
                .is_none()
        );
    }
}

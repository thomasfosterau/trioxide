//! `http.ServerResponse`.

use std::fmt::Write as _;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Instance, Value};

use super::{
    STATUS_CODES, classes, entries,
    head::{Given, check_name, check_value, has_word, store_head},
    outgoing::{all_headers, flush, headers_sent, start_response, write_raw},
    state::{OutgoingState, own_outgoing},
};
use crate::{
    access::{call, get, is, put},
    errors::{invalid_type, invalid_value},
    http, optional,
    streams::{Class, constructed_by, emit},
};

/// `new ServerResponse(request, options)`.
fn construct(call: &Call<'_>) -> Completion {
    constructed_by(call, &classes()?.response, |response, request| {
        let options = call.borrowed(1);
        let mark = if options.is_nullish() {
            Value::Undefined
        } else {
            get!(options, "highWaterMark")
        };
        let mark = if mark.is_nullish() {
            65536.0
        } else {
            js::to_number(&mark)?
        };
        start(response, request, mark)
    })
}

/// What the performance timeline is told of, if something observes this kind.
pub(crate) fn timeline(kind: &str) -> Completion<Option<Value>> {
    if !optional::has_timeline_observers() {
        return Ok(None);
    }
    let timeline = optional::part(&js::text!("timeline"));
    if timeline.is_undefined() {
        return Ok(None);
    }
    let is_observed = js::to_boolean(&call!(&timeline, "isObserved", kind));
    Ok(is_observed.then_some(timeline))
}

/// Does what the constructor does for a new response.
pub(super) fn start(response: &Value, request: &Value, high_water_mark: f64) -> Completion<()> {
    let is_bodyless = js::is_text(&get!(request, "method"), "HEAD");
    let [major, minor] = [
        get!(request, "httpVersionMajor"),
        get!(request, "httpVersionMinor"),
    ];
    let (should_keep_alive, use_chunked_by_default) =
        if js::is_less_than(&major, 1.0)? || js::is_less_than(&minor, 1.0)? {
            let mut coding = get!(&get!(request, "headers"), "te");
            if coding.is_nullish() {
                coding = js::string!("");
            }
            (false, has_word(&coding, "chunked")?)
        } else {
            (true, true)
        };
    let state = start_response(
        response,
        high_water_mark,
        request.clone(),
        should_keep_alive,
        use_chunked_by_default,
    )?;
    if is_bodyless {
        state.is_bodyless.set(true);
    }
    if timeline("http")?.is_some() {
        state.started_at.set(Some(js::now()));
    }
    Ok(())
}

/// Initializes a `ServerResponse` for an incoming request when `_ServerResponse` is unpatched.
pub(super) fn start_request(
    response: &Value,
    request: &Value,
    high_water_mark: f64,
    is_head: bool,
    minor: u8,
    stays_open: bool,
) -> Completion<Instance<OutgoingState>> {
    let takes_chunks = if minor < 1 {
        let mut coding = get!(&get!(request, "headers"), "te");
        if coding.is_nullish() {
            coding = js::string!("");
        }
        has_word(&coding, "chunked")?
    } else {
        true
    };
    let state = start_response(
        response,
        high_water_mark,
        request.clone(),
        stays_open,
        takes_chunks,
    )?;
    if is_head {
        state.is_bodyless.set(true);
    }
    if timeline("http")?.is_some() {
        state.started_at.set(Some(js::now()));
    }
    Ok(state)
}

/// `assignSocket(socket)`.
pub(super) fn assign(response: &Value, socket: &Value) -> Completion<()> {
    if is!(socket, "_httpMessage") {
        return Err(js::coded_error(
            ErrorKind::Error,
            "ERR_HTTP_SOCKET_ASSIGNED",
            "ServerResponse has an already assigned socket",
        ));
    }
    put!(socket, "_httpMessage", response.clone());
    put!(response, "socket", socket.clone());
    emit!(response, "socket", socket.clone())?;
    flush(response)
}

pub(super) fn detach(response: &Value, socket: &Value) -> Completion<()> {
    put!(socket, "_httpMessage", Value::Null);
    put!(response, "socket", Value::Null);
    Ok(())
}

/// Sends a head that isn't that of the response.
fn send_early(call: &Call<'_>, head: String, callback: Value) -> Completion {
    let state = own_outgoing!(call.this);
    write_raw(
        call.this,
        &state,
        [head.into(), js::string!("latin1"), callback],
    )?;
    Ok(Value::Undefined)
}

pub(super) fn write_continue(call: &Call<'_>) -> Completion {
    let head = "HTTP/1.1 100 Continue\r\n\r\n".to_owned();
    send_early(call, head, call.argument(0))?;
    own_outgoing!(call.this).is_continue_sent.set(true);
    Ok(Value::Undefined)
}

fn write_processing(call: &Call<'_>) -> Completion {
    let head = "HTTP/1.1 102 Processing\r\n\r\n".to_owned();
    send_early(call, head, call.argument(0))
}

fn write_early_hints(call: &Call<'_>) -> Completion {
    let hints = call.borrowed(0);
    if hints.as_object().is_none_or(js::Object::is_callable) {
        return Err(invalid_type("hints", "of type object", hints));
    }
    let link = get!(hints, "link");
    let links = if link.is_nullish() {
        Vec::new()
    } else if js::is_array(&link)? {
        js::create_list_from_array_like(&link)?
    } else {
        vec![link]
    };
    if links.is_empty() {
        return Ok(Value::Undefined);
    }
    let texts = links.iter().map(|it| Ok(js::to_string(it)?.to_string()));
    let links = texts.collect::<Completion<Vec<_>>>()?.join(", ");
    let mut head = format!("HTTP/1.1 103 Early Hints\r\nLink: {links}\r\n");
    for (name, value) in entries(hints)? {
        if name.as_ascii() == Some("link") {
            continue;
        }
        let own = name.clone().into();
        check_name(&own, "Header name")?;
        check_value(&own, &value)?;
        let _ = write!(head, "{name}: {}\r\n", js::to_string(&value)?);
    }
    head.push_str("\r\n");
    send_early(call, head, call.argument(1))
}

/// `_finish()`: tells the performance timeline of the request.
fn finish(call: &Call<'_>) -> Completion {
    let response = call.this;
    let state = own_outgoing!(response);
    if let Some(started_at) = state.started_at.take() {
        let timeline = optional::part(&js::text!("timeline"));
        let request = get!(response, "req");
        let keys = js::literal![js::key!("method"), js::key!("url"), js::key!("headers")];
        let parts = [
            get!(&request, "method"),
            get!(&request, "url"),
            get!(&request, "headers"),
        ];
        let request = js::object_literal(keys, parts).into();
        let detail = detail(request, response, all_headers(&state))?;
        call!(
            &timeline,
            "finish",
            "HttpRequest",
            "http",
            started_at,
            detail
        );
    }
    emit!(response, "prefinish")
}

/// What the performance timeline shows of a request and its response.
pub(crate) fn detail(request: Value, response: &Value, headers: Value) -> Completion {
    let keys = js::literal![
        js::key!("statusCode"),
        js::key!("statusMessage"),
        js::key!("headers")
    ];
    let parts = [
        get!(response, "statusCode"),
        get!(response, "statusMessage"),
        headers,
    ];
    let response = js::object_literal(keys, parts).into();
    let keys = js::literal![js::key!("req"), js::key!("res")];
    Ok(js::object_literal(keys, [request, response]).into())
}

/// Gives a response the headers that `writeHead` got, before those that it has.
fn take_headers(response: &Value, own: &Value) -> Completion<()> {
    if js::is_array(own)? {
        let mut list = js::create_list_from_array_like(own)?;
        if let Some(first) = list.first()
            && js::is_array(first)?
        {
            let mut flat = Vec::new();
            for pair in &list {
                flat.extend(js::create_list_from_array_like(pair)?);
            }
            list = flat;
        } else if list.len() % 2 != 0 {
            return Err(invalid_value("headers", own, "is invalid"));
        }
        for pair in list.chunks(2) {
            call!(response, "removeHeader", pair[0].clone());
        }
        for pair in list.chunks(2) {
            if js::to_boolean(&pair[0]) {
                let value = pair.get(1).cloned().unwrap_or_default();
                call!(response, "appendHeader", pair[0].clone(), value);
            }
        }
    } else if js::to_boolean(own) {
        for (name, value) in entries(own)? {
            if !name.is_empty() {
                call!(response, "setHeader", name, value);
            }
        }
    }
    Ok(())
}

/// `writeHead(statusCode, statusMessage, headers)`.
pub(super) fn write_head(call: &Call<'_>) -> Completion {
    let (response, reason) = (call.this, call.borrowed(1));
    let state = own_outgoing!(response);
    if is!(response, "_header") {
        return Err(headers_sent("write"));
    }
    let code = js::to_int32(call.borrowed(0))?;
    if !(100..=999).contains(&code) {
        let given = js::to_string(call.borrowed(0))?;
        return Err(js::coded_error(
            ErrorKind::Range,
            "ERR_HTTP_INVALID_STATUS_CODE",
            &format!("Invalid status code: {given}"),
        ));
    }
    let mut own = call.argument(2);
    let message = if let Value::String(reason) = reason {
        reason.clone()
    } else {
        if own.is_nullish() {
            own = reason.clone();
        }
        let given = get!(response, "statusMessage");
        if js::to_boolean(&given) {
            js::to_string(&given)?
        } else {
            let mut known = STATUS_CODES.iter();
            let known = known.find(|(own, _)| i32::from(*own) == code);
            known.map_or("unknown", |(_, text)| *text).into()
        }
    };
    put!(response, "statusMessage", message.clone());
    put!(response, "statusCode", code);
    let has_own = state.headers.borrow().is_some();
    if has_own {
        take_headers(response, &own)?;
    }
    if !http::is_value(&message) {
        let text = "Invalid character in statusMessage";
        return Err(js::coded_error(ErrorKind::Type, "ERR_INVALID_CHAR", text));
    }
    if matches!(code, 100..=199 | 204 | 304) {
        state.is_bodyless.set(true);
    }
    if state.expects_continue.get() && !state.is_continue_sent.get() {
        put!(response, "shouldKeepAlive", false);
    }
    let first_line = format!("HTTP/1.1 {code} {message}\r\n");
    let given = if has_own || !js::to_boolean(&own) {
        Given::Own
    } else {
        Given::Others(&own)
    };
    store_head(response, &state, first_line, &given)?;
    Ok(response.clone())
}

pub(super) fn make_class(outgoing: &Class) -> Completion<Class> {
    let (constructor, prototype) =
        js::native_class("ServerResponse", 2, Some(&outgoing.constructor), construct)?;
    prototype.define_value("statusCode", 200, Attributes::ALL);
    prototype.define_value("statusMessage", Value::Undefined, Attributes::ALL);
    let write_head = js::native_method("writeHead", 3, write_head);
    prototype.define_value("writeHead", write_head.clone(), Attributes::ALL);
    prototype.define_value("writeHeader", write_head, Attributes::ALL);
    prototype.define_functions(&[
        ("assignSocket", 1, |call| {
            assign(call.this, call.borrowed(0))?;
            Ok(Value::Undefined)
        }),
        ("detachSocket", 1, |call| {
            detach(call.this, call.borrowed(0))?;
            Ok(Value::Undefined)
        }),
        ("writeContinue", 1, write_continue),
        ("writeProcessing", 1, write_processing),
        ("writeEarlyHints", 2, write_early_hints),
        ("_implicitHeader", 0, |call| {
            Ok(call!(call.this, "writeHead", get!(call.this, "statusCode")))
        }),
        ("_finish", 0, finish),
    ]);
    Ok(Class {
        constructor,
        prototype,
    })
}

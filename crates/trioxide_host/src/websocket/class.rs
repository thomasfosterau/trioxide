//! The class `WebSocket`.

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Instance, JsString, Object, Throw, Value,
};

use super::connection::{
    CLOSED, CLOSING, CONNECTING, Connection, KINDS, OPEN, connection_of, open, send,
};
use crate::{
    access::{call, get},
    blob::is_blob,
    common::{construct_with, global_class, needs_new, object},
    fetch::headers::{HeaderList, fill, to_headers_init},
    functions::is_function,
    http::is_name,
    optional::provide_part,
    url::{Address, Part},
    web_events,
    webidl::{
        illegal_invocation, is_object, require_arguments, to_clamped_short, to_dom_string,
        to_sequence, to_usv_string,
    },
};

/// undici leaves out the names that its messages have.
const NAMELESS: &str = "undefined";
/// How the class shows its members.
const LISTED: Attributes = Attributes {
    writable: false,
    ..Attributes::ALL
};

#[cold]
fn syntax_error(message: &str) -> Throw {
    js::dom_exception("SyntaxError", message)
}

fn is_iterable(value: &Value) -> Completion<bool> {
    let iterator = js::Symbol::iterator().into();
    Ok(match value {
        Value::Object(value) => value.has_property(&iterator)?,
        _ => false,
    })
}

fn to_protocols(value: &Value, argument: &str) -> Completion<Vec<JsString>> {
    if is_iterable(value)? {
        return to_sequence(value, (NAMELESS, argument), None, |value, argument| {
            to_dom_string(value, NAMELESS, argument)
        });
    }
    Ok(vec![to_dom_string(value, NAMELESS, argument)?])
}

fn checked_url(text: &JsString) -> Completion<Address> {
    let Some(mut url) = Address::parse(text, None) else {
        return Err(syntax_error("TypeError: Invalid URL"));
    };
    let protocol = url.get(Part::Protocol).to_string();
    match &*protocol {
        "http:" => url.set(Part::Protocol as usize, "ws:"),
        "https:" => url.set(Part::Protocol as usize, "wss:"),
        "ws:" | "wss:" => {}
        _ => {
            let message = format!("Expected a ws: or wss: protocol, got {protocol}");
            return Err(syntax_error(&message));
        }
    }
    if url.get(Part::Href).to_string().contains('#') {
        return Err(syntax_error("Got fragment"));
    }
    Ok(url)
}

fn check_protocols(protocols: &[JsString]) -> Completion<()> {
    let mut lower: Vec<String> = protocols
        .iter()
        .map(|it| it.to_string().to_lowercase())
        .collect();
    lower.sort_unstable();
    lower.dedup();
    if lower.len() == protocols.len() && protocols.iter().all(is_name) {
        return Ok(());
    }
    Err(syntax_error("Invalid Sec-WebSocket-Protocol value"))
}

fn construct(call: &Call<'_>) -> Completion {
    needs_new(call, "WebSocket")?;
    let parent = global_class(js::host_global_at(js::site!("EventTarget")))?;
    let new_target = call.new_target.unwrap_or(call.function);
    let socket = construct_with(&parent, &[], new_target)?;
    require_arguments(call, 1, "WebSocket constructor")?;
    let own = call.borrowed(1);
    let headers = HeaderList::default();
    let mut init = None;
    let protocols = if matches!(own, Value::Undefined) {
        Vec::new()
    } else if is_object(own) && !is_iterable(own)? {
        let protocols = match get!(own, "protocols") {
            Value::Undefined => Vec::new(),
            protocols => to_protocols(&protocols, "undefined.protocols")?,
        };
        let headers = get!(own, "headers");
        if !headers.is_nullish() {
            init = Some(to_headers_init(&headers, NAMELESS, "undefined.headers")?);
        }
        protocols
    } else {
        to_protocols(own, NAMELESS)?
    };
    let url = checked_url(&to_usv_string(call.borrowed(0))?)?;
    check_protocols(&protocols)?;
    if let Some(init) = init {
        fill(&headers, init)?;
    }
    open(&socket, url, protocols, &headers)?;
    Ok(socket.into())
}

fn this(call: &Call<'_>) -> Completion<Instance<Connection>> {
    connection_of(call.this).ok_or_else(illegal_invocation)
}

fn close(call: &Call<'_>) -> Completion {
    let connection = this(call)?;
    let code = match call.borrowed(0) {
        Value::Undefined => None,
        code => Some(to_clamped_short(code)?),
    };
    let reason = match call.borrowed(1) {
        Value::Undefined => JsString::empty(),
        reason => to_usv_string(reason)?,
    };
    if code.is_some_and(|code| !matches!(code, 1000 | 3000..=4999)) {
        return Err(js::dom_exception("InvalidAccessError", "invalid code"));
    }
    let length = reason.to_string().len();
    if length > 123 {
        let message = format!("Reason must be less than 123 bytes; received {length}");
        return Err(syntax_error(&message));
    }
    connection.close(code, &reason)?;
    Ok(Value::Undefined)
}

fn send_data(call: &Call<'_>) -> Completion {
    let connection = this(call)?;
    require_arguments(call, 1, "WebSocket.send")?;
    let data = call.borrowed(0);
    let is_bytes = js::with_bytes(data, |_| ()).is_some()
        && js::object_kind(data) != Some("SharedArrayBuffer");
    let is_binary = is_bytes || is_blob(data);
    if is_binary {
        send(&connection, data)?;
    } else {
        send(&connection, &to_usv_string(data)?.into())?;
    }
    Ok(Value::Undefined)
}

/// The value of the `on…` property of [`KINDS`] at this place.
fn handler<const INDEX: usize>(call: &Call<'_>) -> Completion {
    Ok(match this(call)?.handlers[INDEX].get() {
        Value::Undefined => Value::Null,
        handler => handler,
    })
}

fn set_handler<const INDEX: usize>(call: &Call<'_>) -> Completion {
    let connection = this(call)?;
    let before = connection.handlers[INDEX].get();
    if !before.is_nullish() {
        call!(call.this, "removeEventListener", KINDS[INDEX], before);
    }
    let handler = call.borrowed(0);
    let is_handler = is_function(handler);
    let own = if is_handler {
        handler.clone()
    } else {
        Value::Null
    };
    connection.link_value(|it| &it.handlers[INDEX], own);
    if is_handler {
        call!(call.this, "addEventListener", KINDS[INDEX], handler.clone());
    }
    Ok(Value::Undefined)
}

fn binary_type(call: &Call<'_>) -> Completion {
    let wants_buffers = this(call)?.wants_buffers.get();
    Ok(if wants_buffers { "arraybuffer" } else { "blob" }.into())
}

fn set_binary_type(call: &Call<'_>) -> Completion {
    let wants_buffers = js::is_text(call.borrowed(0), "arraybuffer");
    this(call)?.wants_buffers.set(wants_buffers);
    Ok(Value::Undefined)
}

fn make_class() -> Completion<Object> {
    let parent = js::host_global_at(js::site!("EventTarget"))?;
    let (class, prototype) = js::native_class("WebSocket", 1, parent.as_object(), construct)?;
    prototype.define_functions(&[("close", 0, close), ("send", 1, send_data)]);
    let listed = LISTED;
    prototype.define_accessor(
        "readyState",
        |call| Ok(u32::from(this(call)?.state.get()).into()),
        None,
        listed,
    );
    prototype.define_accessor(
        "bufferedAmount",
        |call| Ok(this(call)?.buffered.get().into()),
        None,
        listed,
    );
    prototype.define_accessor(
        "url",
        |call| Ok(this(call)?.url.get(Part::Href).into()),
        None,
        listed,
    );
    prototype.define_accessor(
        "extensions",
        |call| Ok(this(call)?.extensions.borrow().clone().into()),
        None,
        listed,
    );
    prototype.define_accessor(
        "protocol",
        |call| Ok(this(call)?.protocol.borrow().clone().into()),
        None,
        listed,
    );
    prototype.define_accessor("onopen", handler::<0>, Some(set_handler::<0>), listed);
    prototype.define_accessor("onerror", handler::<1>, Some(set_handler::<1>), listed);
    prototype.define_accessor("onclose", handler::<2>, Some(set_handler::<2>), listed);
    prototype.define_accessor("onmessage", handler::<3>, Some(set_handler::<3>), listed);
    prototype.define_accessor("binaryType", binary_type, Some(set_binary_type), listed);
    let constant = Attributes {
        writable: false,
        enumerable: true,
        configurable: false,
    };
    for (name, value) in [
        ("CONNECTING", CONNECTING),
        ("OPEN", OPEN),
        ("CLOSING", CLOSING),
        ("CLOSED", CLOSED),
    ] {
        for owner in [&class, &prototype] {
            owner.define_value(name, u32::from(value), constant);
        }
    }
    let tag = Attributes {
        writable: false,
        ..Attributes::HIDDEN
    };
    prototype.define_value(js::Symbol::to_string_tag(), "WebSocket", tag);
    js::set_clone_steps(&prototype, Value::Null);
    Ok(class)
}

/// `internal/websocket`: makes `WebSocket` global.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let class = Value::from(make_class()?);
        js::define_library_global("WebSocket", &class, Attributes::HIDDEN);
        let [message_event, close_event] = web_events::classes();
        let part = object([
            ("CloseEvent", close_event),
            ("MessageEvent", message_event),
            ("WebSocket", class),
        ]);
        provide_part(js::text!("websocket"), part.into());
        Object::new()
    });
    Ok(exports.into())
}

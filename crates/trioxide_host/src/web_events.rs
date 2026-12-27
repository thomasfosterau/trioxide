//! The events of `WebSocket` (<https://websockets.spec.whatwg.org>), and `MessageEvent` of HTML,
//! which is a global.

use trioxide_ecma::{
    self as js, Attributes, Call, Code, Completion, JsString, Object, Value, events::EventFlags,
};

use crate::{
    common::needs_new,
    optional::part,
    webidl::{
        failure, illegal_invocation, require_arguments, require_dictionary, show, to_dom_string,
        to_integer, to_sequence, to_usv_string,
    },
};

/// Converts a member of a dictionary, which is `undefined` where its default counts, for a message
/// with these names.
type Convert = fn(&Value, (&str, &str)) -> Completion;

/// A class of events.
struct Kind {
    name: &'static str,
    /// What it has besides what all events have.
    members: &'static [(&'static str, Convert, Code)],
}

struct Class {
    constructor: Object,
    prototype: Object,
}

/// The getter of a member of an event, by the name of the class and its place.
macro_rules! member {
    ($class:literal, $index:literal) => {
        |call| {
            let member = js::events::event_member(call.this, $class, $index);
            member.ok_or_else(illegal_invocation)
        }
    };
}

#[expect(clippy::unnecessary_wraps, reason = "it's a `Convert`")]
fn any(value: &Value, _: (&str, &str)) -> Completion {
    Ok(value.clone())
}

/// `null` where nothing was given.
fn defined(value: Value) -> Value {
    match value {
        Value::Undefined => Value::Null,
        value => value,
    }
}

#[expect(clippy::unnecessary_wraps, reason = "it's a `Convert`")]
fn flag(value: &Value, _: (&str, &str)) -> Completion {
    Ok(js::to_boolean(value).into())
}

fn text(value: &Value, _: (&str, &str)) -> Completion {
    Ok(match value {
        Value::Undefined => JsString::empty(),
        value => to_usv_string(value)?,
    }
    .into())
}

fn dom_text(value: &Value, (prefix, argument): (&str, &str)) -> Completion {
    Ok(match value {
        Value::Undefined => JsString::empty(),
        value => to_dom_string(value, prefix, argument)?,
    }
    .into())
}

fn unsigned<const BITS: i32>(value: &Value, _: (&str, &str)) -> Completion {
    Ok(match value {
        Value::Undefined => 0.into(),
        value => to_integer(value, BITS)?.into(),
    })
}

fn port(value: &Value, (prefix, argument): (&str, &str)) -> Completion {
    // Only programs with message ports have what tells them apart.
    let is_port = part(&js::text!("messaging/is_port"));
    if !is_port.is_undefined()
        && js::to_boolean(&js::call(
            &is_port,
            &Value::Undefined,
            std::slice::from_ref(value),
        )?)
    {
        return Ok(value.clone());
    }
    let message = format!(
        "Expected {argument} (\"{}\") to be an instance of MessagePort.",
        show(value)?
    );
    Err(failure(prefix, &message))
}

fn frozen_list(values: Vec<Value>) -> Completion {
    let list = js::create_array_from_list(values);
    js::freeze(&list)?;
    Ok(list.into())
}

const MESSAGE: Kind = Kind {
    name: "MessageEvent",
    members: &[
        (
            "data",
            |value, _| Ok(defined(value.clone())),
            member!("MessageEvent", 0),
        ),
        ("origin", text, member!("MessageEvent", 1)),
        ("lastEventId", dom_text, member!("MessageEvent", 2)),
        (
            "source",
            |value, names| match value {
                Value::Undefined | Value::Null => Ok(Value::Null),
                value => port(value, names),
            },
            member!("MessageEvent", 3),
        ),
        (
            "ports",
            |value, names| {
                frozen_list(match value {
                    Value::Undefined | Value::Null => Vec::new(),
                    value => to_sequence(value, names, None, |value, name| {
                        port(value, (names.0, name))
                    })?,
                })
            },
            member!("MessageEvent", 4),
        ),
    ],
};

const CLOSE: Kind = Kind {
    name: "CloseEvent",
    members: &[
        ("wasClean", flag, member!("CloseEvent", 0)),
        ("code", unsigned::<16>, member!("CloseEvent", 1)),
        ("reason", text, member!("CloseEvent", 2)),
    ],
};

const ERROR: Kind = Kind {
    name: "ErrorEvent",
    members: &[
        ("message", dom_text, member!("ErrorEvent", 0)),
        ("filename", text, member!("ErrorEvent", 1)),
        ("lineno", unsigned::<32>, member!("ErrorEvent", 2)),
        ("colno", unsigned::<32>, member!("ErrorEvent", 3)),
        ("error", any, member!("ErrorEvent", 4)),
    ],
};

thread_local! {
    static MESSAGES: Class = make_class(&MESSAGE, |call| {
        MESSAGES.with(|class| construct(call, &MESSAGE, class))
    });
    static CLOSES: Class = make_class(&CLOSE, |call| {
        CLOSES.with(|class| construct(call, &CLOSE, class))
    });
    static ERRORS: Class = make_class(&ERROR, |call| {
        ERRORS.with(|class| construct(call, &ERROR, class))
    });
}

fn make_class(kind: &'static Kind, code: Code) -> Class {
    let parent = js::host_global_at(js::site!("Event")).unwrap_or_default();
    let Ok((constructor, prototype)) = js::native_class(kind.name, 1, parent.as_object(), code)
    else {
        unreachable!("the library's classes come before a program can replace what they extend")
    };
    let attributes = Attributes {
        writable: false,
        ..Attributes::ALL
    };
    for &(name, _, get) in kind.members {
        prototype.define_accessor(name, get, None, attributes);
    }
    if kind.name == MESSAGE.name {
        prototype.define_functions(&[("initMessageEvent", 1, init_message_event)]);
    }
    let tag = Attributes {
        writable: false,
        ..Attributes::HIDDEN
    };
    prototype.define_value(js::Symbol::to_string_tag(), kind.name, tag);
    js::set_clone_steps(&prototype, Value::Null);
    Class {
        constructor,
        prototype,
    }
}

fn construct(call: &Call<'_>, kind: &Kind, class: &Class) -> Completion {
    needs_new(call, kind.name)?;
    let prefix = format!("{} constructor", kind.name);
    require_arguments(call, 1, &prefix)?;
    let own = to_dom_string(call.borrowed(0), &prefix, "type")?;
    let init = call.borrowed(1);
    if !init.is_nullish() {
        require_dictionary(init, &prefix)?;
    }
    let read = |name: &str| match init {
        Value::Object(_) => js::get_v(init, &name.into()),
        _ => Ok(Value::Undefined),
    };
    let flags = EventFlags {
        bubbles: js::to_boolean(&read("bubbles")?),
        is_cancelable: js::to_boolean(&read("cancelable")?),
        is_composed: js::to_boolean(&read("composed")?),
    };
    let mut members = Vec::with_capacity(kind.members.len());
    for (name, convert, _) in kind.members {
        // Without a dictionary there are no defaults, as in undici.
        members.push(if matches!(init, Value::Null) {
            Value::Undefined
        } else {
            convert(&read(name)?, (&prefix, &format!("eventInitDict.{name}")))?
        });
    }
    let prototype = js::prototype_for(call, &class.prototype)?;
    Ok(js::events::create_event(
        prototype, own, flags, kind.name, members,
    ))
}

/// As in undici, this makes another event.
fn init_message_event(call: &Call<'_>) -> Completion {
    if js::events::event_member(call.this, MESSAGE.name, 0).is_none() {
        return Err(illegal_invocation());
    }
    require_arguments(call, 1, "MessageEvent.initMessageEvent")?;
    let init = Object::new();
    let names = [
        "bubbles",
        "cancelable",
        "data",
        "origin",
        "lastEventId",
        "source",
        "ports",
    ];
    for (index, name) in names.into_iter().enumerate() {
        init.define_value(name, call.argument(index + 1), Attributes::ALL);
    }
    let class = MESSAGES.with(|it| (&it.constructor).into());
    js::evaluate_new(&class, &[call.argument(0), init.into()], "MessageEvent")
}

/// An event of a class with these members, for the library.
fn create(class: &Class, name: &'static str, kind: &str, members: Vec<Value>) -> Value {
    let flags = EventFlags::default();
    js::events::create_event(class.prototype.clone(), kind.into(), flags, name, members)
}

/// `new MessageEvent(type, { data, origin, ports })`.
#[cfg(any(feature = "messaging", feature = "websocket"))]
pub(crate) fn message_event(
    kind: &str,
    data: Value,
    origin: JsString,
    ports: Vec<Value>,
) -> Completion {
    let empty = JsString::empty().into();
    let members = vec![
        defined(data),
        origin.into(),
        empty,
        Value::Null,
        frozen_list(ports)?,
    ];
    Ok(MESSAGES.with(|class| create(class, MESSAGE.name, kind, members)))
}

#[cfg(feature = "websocket")]
pub(crate) fn close_event(was_clean: bool, code: u16, reason: JsString) -> Value {
    let members = vec![was_clean.into(), u32::from(code).into(), reason.into()];
    CLOSES.with(|class| create(class, CLOSE.name, "close", members))
}

#[cfg(feature = "websocket")]
pub(crate) fn error_event(reason: &str) -> Value {
    let error = js::error_object(js::ErrorKind::Error, reason).into();
    let empty = JsString::empty().into();
    let members = vec![reason.into(), empty, 0.into(), 0.into(), error];
    ERRORS.with(|class| create(class, ERROR.name, "error", members))
}

/// The classes `MessageEvent` and `CloseEvent`.
#[cfg(feature = "websocket")]
pub(crate) fn classes() -> [Value; 2] {
    [&MESSAGES, &CLOSES].map(|it| it.with(|class| (&class.constructor).into()))
}

/// `internal/websocket/events`: makes `MessageEvent` global.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let class = MESSAGES.with(|it| Value::from(&it.constructor));
        js::define_library_global("MessageEvent", &class, Attributes::HIDDEN);
        Object::new()
    });
    Ok(exports.into())
}

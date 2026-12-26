//! `DOMException` (Web IDL), and errors with a `code` as Node throws them.

use crate::{
    Attributes, Call, Completion, JsString, Object, PrivateElement, PrivateName, Throw, Value,
    builtins::Slots,
    error,
    function::get_prototype_from_constructor,
    get_v_at,
    inspect::{Options, inspect_with},
    key,
    realm::{Intrinsics, intrinsics},
    site, to_string,
};

/// The names with a legacy code, which counts from 1. Gaps are codes nothing uses any more.
const NAMES: [(&str, &str); 25] = [
    ("IndexSizeError", "INDEX_SIZE_ERR"),
    ("", "DOMSTRING_SIZE_ERR"),
    ("HierarchyRequestError", "HIERARCHY_REQUEST_ERR"),
    ("WrongDocumentError", "WRONG_DOCUMENT_ERR"),
    ("InvalidCharacterError", "INVALID_CHARACTER_ERR"),
    ("", "NO_DATA_ALLOWED_ERR"),
    ("NoModificationAllowedError", "NO_MODIFICATION_ALLOWED_ERR"),
    ("NotFoundError", "NOT_FOUND_ERR"),
    ("NotSupportedError", "NOT_SUPPORTED_ERR"),
    ("InUseAttributeError", "INUSE_ATTRIBUTE_ERR"),
    ("InvalidStateError", "INVALID_STATE_ERR"),
    ("SyntaxError", "SYNTAX_ERR"),
    ("InvalidModificationError", "INVALID_MODIFICATION_ERR"),
    ("NamespaceError", "NAMESPACE_ERR"),
    ("InvalidAccessError", "INVALID_ACCESS_ERR"),
    ("", "VALIDATION_ERR"),
    ("TypeMismatchError", "TYPE_MISMATCH_ERR"),
    ("SecurityError", "SECURITY_ERR"),
    ("NetworkError", "NETWORK_ERR"),
    ("AbortError", "ABORT_ERR"),
    ("URLMismatchError", "URL_MISMATCH_ERR"),
    ("QuotaExceededError", "QUOTA_EXCEEDED_ERR"),
    ("TimeoutError", "TIMEOUT_ERR"),
    ("InvalidNodeTypeError", "INVALID_NODE_TYPE_ERR"),
    ("DataCloneError", "DATA_CLONE_ERR"),
];

thread_local! {
    static NAME: PrivateName = PrivateName::new("name");
    static MESSAGE: PrivateName = PrivateName::new("message");
}

fn initialize(prototype: Object, message: JsString, name: JsString) -> Object {
    let exception =
        Object::with_slots(Some(prototype), Slots::Error(std::cell::RefCell::default()));
    let header = match (name.to_string(), message.to_string()) {
        (name, message) if message.is_empty() => name,
        (name, message) => format!("{name}: {message}"),
    };
    error::set_stack(&exception, error::stack(&header).into());
    NAME.with(|key| exception.set_private_element(key, PrivateElement::Field(name.into())));
    MESSAGE.with(|key| exception.set_private_element(key, PrivateElement::Field(message.into())));
    exception
}

/// A new `DOMException`.
pub(crate) fn create(name: &str, message: &str) -> Value {
    let prototype = intrinsics().dom_exception_prototype.clone();
    initialize(prototype, message.into(), name.into()).into()
}

/// Whether an error is a `DOMException`.
pub(crate) fn is_exception(error: &Object) -> bool {
    NAME.with(|key| error.private_element(key)).is_some()
}

/// The name and the message of a `DOMException`, or `None` for another error.
pub(crate) fn parts(error: &Object) -> Option<(JsString, JsString)> {
    let slot = |key: &PrivateName| match error.private_element(key) {
        Some(PrivateElement::Field(Value::String(text))) => Some(text),
        _ => None,
    };
    Some((NAME.with(slot)?, MESSAGE.with(slot)?))
}

/// The `DOMException` with this name and message.
pub(crate) fn from_parts(name: JsString, message: JsString) -> Object {
    initialize(intrinsics().dom_exception_prototype.clone(), message, name)
}

/// A copy of a `DOMException`, or `None` for another error.
pub(crate) fn copy(error: &Object) -> Option<Object> {
    parts(error).map(|(name, message)| from_parts(name, message))
}

/// Throws a `DOMException`.
pub(crate) fn throw(name: &str, message: &str) -> Throw {
    Throw::new(create(name, message))
}

fn slot(
    call: &Call<'_>,
    which: &'static std::thread::LocalKey<PrivateName>,
) -> Completion<JsString> {
    let element = call
        .this
        .as_object()
        .and_then(|exception| which.with(|name| exception.private_element(name)));
    match element {
        Some(PrivateElement::Field(Value::String(text))) => Ok(text),
        _ => Err(invalid_this("DOMException")),
    }
}

fn code_of(name: &JsString) -> usize {
    let name = name.to_string();
    NAMES
        .iter()
        .position(|(own, _)| !own.is_empty() && *own == name)
        .map_or(0, |index| index + 1)
}

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.dom_exception_prototype;
    let constructor = realm.constructor("DOMException", 0, prototype, |call| {
        let Some(new_target) = call.new_target else {
            return Err(needs_new("DOMException"));
        };
        let prototype =
            get_prototype_from_constructor(new_target, &intrinsics().dom_exception_prototype)?;
        let message = match call.argument(0) {
            Value::Undefined => JsString::empty(),
            message => to_string(&message)?,
        };
        let options = call.argument(1);
        let (name, cause) = if let Value::Object(object) = &options {
            let cause = if object.has_property(&key!("cause"))? {
                Some(get_v_at(&options, site!("cause"))?)
            } else {
                None
            };
            (get_v_at(&options, site!("name"))?, cause)
        } else {
            (options, None)
        };
        let name = match name {
            Value::Undefined => "Error".into(),
            name => to_string(&name)?,
        };
        let exception = initialize(prototype, message, name);
        if let Some(cause) = cause {
            exception.define(key!("cause"), cause, Attributes::HIDDEN);
        }
        Ok(exception.into())
    });
    prototype.getter("name", |call| Ok(slot(call, &NAME)?.into()));
    prototype.getter("message", |call| Ok(slot(call, &MESSAGE)?.into()));
    prototype.getter("code", |call| Ok(code_of(&slot(call, &NAME)?).into()));
    prototype.enumerate(&["name", "message", "code"]);
    prototype.to_string_tag("DOMException");
    for (index, (_, constant)) in NAMES.iter().enumerate() {
        for object in [prototype, &constructor] {
            object.define(
                *constant,
                (index + 1).into(),
                Attributes {
                    enumerable: true,
                    ..Attributes::NONE
                },
            );
        }
    }
}

/// Gives an error the `code` Node gives it, which its stack shows too.
fn with_code(throw: Throw, name: &str, code: &str, message: &str) -> Throw {
    if let Value::Object(error) = throw.value() {
        let stack = error::stack(&format!("{name} [{code}]: {message}"));
        error::set_stack(error, stack.into());
        error.define(key!("code"), code.into(), Attributes::ALL);
    }
    throw
}

/// A `TypeError` with a `code`.
pub(crate) fn type_error(code: &str, message: &str) -> Throw {
    with_code(error::type_error(message), "TypeError", code, message)
}

/// `ERR_OUT_OF_RANGE`.
pub(crate) fn out_of_range(name: &str, range: &str, received: &Value) -> Throw {
    let received = inspect_with(received, Options::default());
    let message =
        format!("The value of \"{name}\" is out of range. It must be {range}. Received {received}");
    let error = error::range_error(&message);
    with_code(error, "RangeError", "ERR_OUT_OF_RANGE", &message)
}

/// An `Error` with a `code`.
pub(crate) fn plain_error(code: &str, message: &str) -> Throw {
    with_code(error::error(message), "Error", code, message)
}

/// `ERR_INVALID_THIS`.
pub(crate) fn invalid_this(name: &str) -> Throw {
    // Node leaves "type" out for this one.
    let kind = if name == "DOMException" { "" } else { "type " };
    type_error(
        "ERR_INVALID_THIS",
        &format!("Value of \"this\" must be of {kind}{name}"),
    )
}

/// The error for calling one of Node's own classes.
pub(crate) fn needs_new(name: &str) -> Throw {
    error::type_error(&format!(
        "Class constructor {name} cannot be invoked without 'new'"
    ))
}

/// `ERR_INVALID_ARG_TYPE`: `expected` is such as `argument must be of type object`.
pub(crate) fn invalid_argument(name: &str, expected: &str, received: &Value) -> Throw {
    let message = format!("The \"{name}\" {expected}. Received {}", describe(received));
    type_error("ERR_INVALID_ARG_TYPE", &message)
}

/// `determineSpecificType`.
fn describe(value: &Value) -> String {
    let shallow = Options {
        depth: Some(-1),
        ..Options::default()
    };
    match value {
        Value::Undefined => "undefined".into(),
        Value::Null => "null".into(),
        Value::Object(object) if object.is_callable() => {
            match crate::function::function_name(object) {
                name if name.is_empty() => "function ".into(),
                name => format!("function {name}"),
            }
        }
        Value::Object(object) => match crate::inspect::constructor_name(object) {
            Some(name) => format!("an instance of {name}"),
            None => inspect_with(value, shallow),
        },
        Value::String(text) if text.len() > 28 => {
            let start = String::from_utf16_lossy(&text.to_units()[..25]);
            format!(
                "type string ({}...')",
                inspect_with(&start.into(), Options::default()).trim_end_matches('\'')
            )
        }
        value => {
            let mut text = inspect_with(value, Options::default());
            if text.chars().count() > 28 {
                text = text.chars().take(25).chain("...".chars()).collect();
            }
            format!("type {} ({text})", primitive_type(value))
        }
    }
}

fn primitive_type(value: &Value) -> &'static str {
    match value {
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Boolean(_) => "boolean",
        Value::BigInt(_) => "bigint",
        _ => "symbol",
    }
}

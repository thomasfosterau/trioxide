//! The conversions of Web IDL (<https://webidl.spec.whatwg.org>) that the classes of `fetch` and
//! `WebSocket` use, with the messages of undici, whose classes are Node's.

use trioxide_ecma::{
    self as js, Attributes, Call, Code, Completion, ErrorKind, JsString, Object, Throw, Value,
};

use crate::{access::get, functions::is_function};

#[cold]
pub(crate) fn failure(prefix: &str, message: &str) -> Throw {
    js::type_error(&format!("{prefix}: {message}"))
}

#[cold]
pub(crate) fn not_convertible(prefix: &str, argument: &str, types: &[&str]) -> Throw {
    let all = if types.len() == 1 { "" } else { " one of" };
    let message = format!(
        "{argument} could not be converted to{all}: {}.",
        types.join(", ")
    );
    failure(prefix, &message)
}

#[cold]
pub(crate) fn illegal_invocation() -> Throw {
    js::coded_error(ErrorKind::Type, "ERR_INVALID_THIS", "Illegal invocation")
}

/// What stands behind `this`.
pub(crate) fn this<T: 'static>(call: &Call<'_>) -> Completion<js::Instance<T>> {
    js::instance_behind(call.this).ok_or_else(illegal_invocation)
}

pub(crate) fn require_arguments(call: &Call<'_>, least: usize, name: &str) -> Completion<()> {
    let length = call.arguments.len();
    if length >= least {
        return Ok(());
    }
    let only = if length == 0 { "" } else { " only" };
    let plural = if least == 1 { "" } else { "s" };
    let message = format!("{least} argument{plural} required, but{only} {length} found.");
    Err(failure(name, &message))
}

pub(crate) fn show(value: &Value) -> Completion<String> {
    Ok(match value {
        Value::Object(_) => js::inspect(value),
        Value::String(text) => format!("\"{text}\""),
        _ => shown_text(value)?,
    })
}

/// What `String(value)` returns.
fn shown_text(value: &Value) -> Completion<String> {
    match value {
        Value::Symbol(_) => Ok(js::inspect(value)),
        _ => Ok(js::to_string(value)?.to_string()),
    }
}

pub(crate) fn to_dom_string(value: &Value, prefix: &str, argument: &str) -> Completion<JsString> {
    if matches!(value, Value::Symbol(_)) {
        let message = format!("{argument} is a symbol, which cannot be converted to a DOMString.");
        return Err(failure(prefix, &message));
    }
    js::to_string(value)
}

pub(crate) fn to_byte_string(value: &Value, prefix: &str, argument: &str) -> Completion<JsString> {
    let text = to_dom_string(value, prefix, argument)?;
    if text.as_ascii().is_some() {
        return Ok(text);
    }
    let units = text.to_units();
    let Some(index) = units.iter().position(|unit| *unit > 255) else {
        return Ok(text);
    };
    Err(js::type_error(&format!(
        "Cannot convert argument to a ByteString because the character at index {index} has a value \
         of {} which is greater than 255.",
        units[index]
    )))
}

pub(crate) fn to_usv_string(value: &Value) -> Completion<JsString> {
    let text = js::to_string(value)?;
    if text.is_well_formed() {
        return Ok(text);
    }
    Ok(text.to_string().into())
}

/// An unsigned integer of so many bits. As in undici, a negative number stays negative.
pub(crate) fn to_integer(value: &Value, bits: i32) -> Completion<f64> {
    let number = js::to_number(value)?.trunc();
    Ok(if number.is_finite() {
        number % f64::from(bits).exp2()
    } else {
        0.0
    })
}

/// `[Clamp] unsigned short`.
pub(crate) fn to_clamped_short(value: &Value) -> Completion<u16> {
    let number = js::to_number(value)?.round_ties_even();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "`as` clamps"
    )]
    Ok(number as u16)
}

pub(crate) const fn is_object(value: &Value) -> bool {
    matches!(value, Value::Object(_))
}

/// The values of an iterable. `iterator` is its `Symbol.iterator`.
pub(crate) fn to_sequence<T>(
    value: &Value,
    (prefix, argument): (&str, &str),
    iterator: Option<Value>,
    mut convert: impl FnMut(&Value, &str) -> Completion<T>,
) -> Completion<Vec<T>> {
    if !is_object(value) {
        let message = format!("{argument} ({}) is not iterable.", show(value)?);
        return Err(failure(prefix, &message));
    }
    let not_iterable = || failure(prefix, &format!("{argument} is not iterable."));
    let iterator = match iterator {
        Some(iterator) => iterator,
        None => js::get_v(value, &js::Symbol::iterator().into())?,
    };
    if iterator.is_nullish() {
        return Err(not_iterable());
    }
    let values = js::call(&iterator, value, &[])?;
    if values.is_nullish() || !is_function(&get!(&values, "next")) {
        return Err(not_iterable());
    }
    let mut converted = Vec::new();
    loop {
        let step = js::Method::member(&values, js::site!("next"))?.call(&[], "values.next")?;
        let is_done = js::to_boolean(&get!(&step, "done"));
        let next = get!(&step, "value");
        if is_done {
            return Ok(converted);
        }
        let name = format!("{argument}[{}]", converted.len());
        converted.push(convert(&next, &name)?);
    }
}

/// Throws unless a value that isn't null or undefined can be a dictionary.
pub(crate) fn require_dictionary(value: &Value, prefix: &str) -> Completion<()> {
    if is_object(value) {
        return Ok(());
    }
    let message = format!(
        "Expected {} to be one of: Null, Undefined, Object.",
        shown_text(value)?
    );
    Err(failure(prefix, &message))
}

/// The one of an enumeration's values that `value` is.
pub(crate) fn require_allowed(
    value: &JsString,
    allowed: &'static [&'static str],
    prefix: &str,
) -> Completion<&'static str> {
    let own = value.as_ascii();
    let found = allowed.iter().copied().find(|it| own == Some(*it));
    found.ok_or_else(|| {
        let message = format!(
            "{value} is not an accepted type. Expected one of {}.",
            allowed.join(", ")
        );
        failure(prefix, &message)
    })
}

/// Shows an object of a class as its name and some properties, for a call of
/// `[inspect.custom](depth, options, inspect)`. `depth` is how deep if the options don't say.
pub(crate) fn show_as(
    call: &Call<'_>,
    name: &str,
    properties: &Object,
    depth: Option<f64>,
) -> Completion {
    let options = Object::new();
    js::copy_data_properties(&options, call.borrowed(1), &[])?;
    if get!(call.borrowed(1), "depth").is_nullish() {
        let depth = depth.map_or_else(|| call.argument(0), Value::from);
        options.define_value("depth", depth, Attributes::ALL);
    }
    let shown = js::call(
        call.borrowed(2),
        &Value::Undefined,
        &[properties.into(), options.into()],
    )?;
    Ok(format!("{name} {}", js::to_string(&shown)?).into())
}

/// Gives a class the members of an iterable interface: `keys`, `values`, `entries` and `forEach`.
pub(crate) fn define_iterable(prototype: &Object, [keys, values, entries, for_each]: [Code; 4]) {
    prototype.define_functions(&[
        ("keys", 0, keys),
        ("values", 0, values),
        ("entries", 0, entries),
        ("forEach", 1, for_each),
    ]);
    if let Ok(entries) = js::get_v_at(&prototype.into(), js::site!("entries")) {
        prototype.define_value(js::Symbol::iterator(), entries, Attributes::HIDDEN);
    }
}

/// The method `forEach` of an iterable interface, whose pairs `at` gives by index.
pub(crate) fn for_each(
    call: &Call<'_>,
    name: &str,
    at: impl Fn(usize) -> Option<(Value, Value)>,
) -> Completion {
    require_arguments(call, 1, &format!("{name}.forEach"))?;
    let callback = call.borrowed(0);
    if !is_function(callback) {
        let message = format!(
            "Failed to execute 'forEach' on '{name}': parameter 1 is not of type 'Function'."
        );
        return Err(js::type_error(&message));
    }
    let this = match call.borrowed(1) {
        Value::Undefined => js::Realm::current().global(),
        this => this.clone(),
    };
    let mut index = 0;
    while let Some((key, value)) = at(index) {
        js::call(callback, &this, &[value, key, call.this.clone()])?;
        index += 1;
    }
    Ok(Value::Undefined)
}

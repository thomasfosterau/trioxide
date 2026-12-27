//! The names of the system's errors, by their numbers.

use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::{
    errors::{self, DESCRIPTIONS},
    os,
};

/// Those that are libuv's own, and so have the same number everywhere.
const OWN: [(&str, i32); 18] = [
    ("EAI_ADDRFAMILY", -3000),
    ("EAI_AGAIN", -3001),
    ("EAI_BADFLAGS", -3002),
    ("EAI_CANCELED", -3003),
    ("EAI_FAIL", -3004),
    ("EAI_FAMILY", -3005),
    ("EAI_MEMORY", -3006),
    ("EAI_NODATA", -3007),
    ("EAI_NONAME", -3008),
    ("EAI_OVERFLOW", -3009),
    ("EAI_SERVICE", -3010),
    ("EAI_SOCKTYPE", -3011),
    ("EAI_BADHINTS", -3013),
    ("EAI_PROTOCOL", -3014),
    ("ECHARSET", -4080),
    ("EFTYPE", -4028),
    ("EOF", -4095),
    ("UNKNOWN", -4094),
];

/// libuv's number for an error.
fn number_of(name: &str) -> Option<i32> {
    let own = OWN.iter().find(|(own, _)| *own == name);
    own.map(|(_, number)| *number)
        .or_else(|| os::number_of_error(name))
}

/// The number, the name and the description of each error that the system has.
fn known() -> impl Iterator<Item = (i32, &'static str, &'static str)> {
    let numbered = |(name, description): &(&'static str, &'static str)| {
        Some((number_of(name)?, *name, *description))
    };
    DESCRIPTIONS.iter().filter_map(numbered)
}

fn check(value: &Value) -> Completion<f64> {
    let Value::Number(number) = value else {
        return Err(errors::invalid_type("err", "of type number", value));
    };
    let number = number.get();
    let is_safe = js::is_integer(number) && number.abs() <= errors::MAX_SAFE_INTEGER;
    if number >= 0.0 || !is_safe {
        return Err(errors::out_of_range("err", "a negative integer", value));
    }
    Ok(number)
}

fn find(number: f64) -> Option<(&'static str, &'static str)> {
    // The last one of those with the same number.
    let found = known().filter(|(own, ..)| f64::from(*own).total_cmp(&number).is_eq());
    found
        .last()
        .map(|(_, name, description)| (name, description))
}

/// `getSystemErrorMap()`.
pub(super) fn map(_: &Call<'_>) -> Completion {
    let entries = known().map(|(number, name, description)| {
        let entry = js::create_array_from_list([name.into(), description.into()]);
        js::create_array_from_list([number.into(), entry.into()]).into()
    });
    let entries = js::create_array_from_list(entries).into();
    js::evaluate_new(&js::host_global_at(js::site!("Map"))?, &[entries], "Map")
}

/// `getSystemErrorMessage(number)`.
pub(super) fn message(call: &Call<'_>) -> Completion {
    let found = find(check(call.borrowed(0))?);
    Ok(found.map_or(Value::Undefined, |(_, description)| description.into()))
}

/// `getSystemErrorName(number)`.
pub(super) fn name(call: &Call<'_>) -> Completion {
    let number = check(call.borrowed(0))?;
    Ok(match find(number) {
        Some((name, _)) => name.into(),
        None => format!("Unknown system error {}", js::number_to_string(number)).into(),
    })
}

//! `native:optional`: the parts of Node's modules that only some programs have. A program is only
//! compiled with those it names somewhere (`OPTIONAL` in `trioxide_translate`), and they add
//! themselves here.

use std::cell::RefCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

thread_local! {
    static PARTS: RefCell<Vec<(js::JsString, Value)>> = const { RefCell::new(Vec::new()) };
}

/// A part, or `undefined` if the program doesn't have it.
pub(crate) fn part(name: &js::JsString) -> Value {
    PARTS.with_borrow(|parts| {
        let found = parts.iter().find(|(own, _)| own == name);
        found.map(|(_, part)| part.clone()).unwrap_or_default()
    })
}

/// A part that `api` needs.
pub(crate) fn required_part(name: &js::JsString, api: &str) -> Completion {
    let part = part(name);
    if part.is_undefined() {
        let message = format!("Compiled programs only have {api} if they name it in their source");
        return Err(js::coded_error(
            ErrorKind::Error,
            "ERR_METHOD_NOT_IMPLEMENTED",
            &message,
        ));
    }
    Ok(part)
}

/// Adds a part, or replaces it.
pub(crate) fn provide_part(name: js::JsString, part: Value) {
    PARTS.with_borrow_mut(|parts| {
        parts.retain(|(own, _)| *own != name);
        parts.push((name, part));
    });
}

fn provide(call: &Call<'_>) -> Completion {
    provide_part(js::to_string(call.borrowed(0))?, call.argument(1));
    Ok(Value::Undefined)
}

fn provided(call: &Call<'_>) -> Completion {
    Ok(part(&js::to_string(call.borrowed(0))?))
}

fn required(call: &Call<'_>) -> Completion {
    let api = js::to_string(call.borrowed(1))?.to_string();
    required_part(&js::to_string(call.borrowed(0))?, &api)
}

/// The map of Node's modules that something in the program requires, for
/// `process.getBuiltinModule`.
pub(crate) fn built_in_modules() -> Completion {
    js::get_v_at(&exports_object()?.into(), js::site!("builtInModules"))
}

fn exports_object() -> Completion<Object> {
    Ok(crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[
            ("provide", 2, provide),
            ("provided", 1, provided),
            ("required", 2, required),
        ]);
        let map = js::evaluate_new(&js::host_global_at(js::site!("Map"))?, &[], "Map")?;
        exports.define_value("builtInModules", map, Attributes::ALL);
        exports
    }))
}

/// The functions that add and find parts, and that map.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(exports_object()?.into())
}

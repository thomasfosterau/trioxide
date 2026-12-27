//! `util.deprecate`, and the functions that `node:util` only has for old programs.

use std::cell::RefCell;

use trioxide_ecma::{self as js, Attributes, Call, Code, Completion, FunctionKind, Object, Value};

use super::types::{is_error, is_kind};
use crate::{
    common::{get, is_function, is_object, process},
    errors, warning,
};

thread_local! {
    /// The codes that the program was warned of.
    static WARNED: RefCell<Vec<js::JsString>> = const { RefCell::new(Vec::new()) };
}

/// Whether a code comes for the first time.
fn is_new(code: &Value) -> bool {
    let Value::String(code) = code else {
        return true;
    };
    WARNED.with_borrow_mut(|warned| {
        let is_new = !warned.contains(code);
        if is_new {
            warned.push(code.clone());
        }
        is_new
    })
}

/// What `deprecate` returns: it warns, once, and then does what the original does.
fn deprecated(call: &Call<'_>) -> Completion {
    let [has_warned] = call.captures();
    let [original, message, code] = call.values();
    if !js::to_boolean(&has_warned.value()) && !js::to_boolean(&get(&process()?, "noDeprecation")?)
    {
        has_warned.initialize(true.into());
        if is_new(code) {
            warning::deprecated(message, code, call.function.into())?;
        }
    }
    let Some(new_target) = call.new_target else {
        return js::call(original, call.this, call.arguments);
    };
    match original.as_constructor() {
        Some(original) => Ok(original.construct(call.arguments, new_target)?.into()),
        None => Err(js::type_error("target is not a constructor")),
    }
}

/// `deprecate(original, message, code)`.
pub(crate) fn deprecate(original: &Value, message: &Value, code: &Value) -> Completion {
    if !code.is_undefined() {
        errors::check_string(code, "code")?;
    }
    let has_warned = js::Binding::new(false.into());
    let captures = js::captured([&has_warned], [original, message, code], []);
    let name = js::key!("deprecated");
    let function = js::function_create(FunctionKind::Normal, &name, 0, captures, deprecated);
    let Value::Object(object) = original else {
        return Err(js::type_error(
            "Object prototype may only be an Object or null",
        ));
    };
    function.set_prototype_of(Some(object.clone()))?;
    let prototype = js::get_v_at(original, js::site!("prototype"))?;
    let result = Value::from(&function);
    if js::to_boolean(&prototype) {
        js::put_value_at(&result, js::site!("prototype"), prototype)?;
    }
    if let Some(length) = object.get_own_property(&js::key!("length"))? {
        function.define_own_property(&js::key!("length"), length.into())?;
    }
    Ok(result)
}

/// `util.deprecate(original, message, code)`.
pub(super) fn deprecate_function(call: &Call<'_>) -> Completion {
    deprecate(call.borrowed(0), call.borrowed(1), call.borrowed(2))
}

/// `internal/util/deprecate`.
pub fn deprecates(_: &Call<'_>) -> Completion {
    Ok(crate::exports!({
        let own = Object::new();
        own.define_functions(&[("deprecate", 3, deprecate_function)]);
        own
    })
    .into())
}

/// The name, the code of the warning, what to use instead, and the function.
const CHECKS: &[(&str, &str, &str, Code)] = &[
    (
        "isBoolean",
        "DEP0045",
        "`typeof arg === \"boolean\"`",
        |call| Ok(matches!(call.borrowed(0), Value::Boolean(_)).into()),
    ),
    ("isBuffer", "DEP0046", "`Buffer.isBuffer()`", |call| {
        Ok(is_buffer(call.borrowed(0))?.into())
    }),
    ("isDate", "DEP0047", "`arg instanceof Date`", |call| {
        Ok(is_kind(call.borrowed(0), &["Date"]).into())
    }),
    (
        "isError",
        "DEP0048",
        "`ObjectPrototypeToString(e) === \"[object Error]\" || e instanceof Error`",
        |call| Ok(is_error(call.borrowed(0))?.into()),
    ),
    (
        "isFunction",
        "DEP0049",
        "`typeof arg === \"function\"`",
        |call| Ok(is_function(call.borrowed(0)).into()),
    ),
    ("isNull", "DEP0050", "`arg === null`", |call| {
        Ok(call.borrowed(0).is_null().into())
    }),
    (
        "isNullOrUndefined",
        "DEP0051",
        "`arg === null || arg === undefined`",
        |call| Ok(call.borrowed(0).is_nullish().into()),
    ),
    (
        "isNumber",
        "DEP0052",
        "`typeof arg === \"number\"`",
        |call| Ok(matches!(call.borrowed(0), Value::Number(_)).into()),
    ),
    (
        "isObject",
        "DEP0053",
        "`arg !== null && typeof arg === \"object\"`",
        |call| Ok(is_object(call.borrowed(0)).into()),
    ),
    (
        "isPrimitive",
        "DEP0054",
        "`arg === null || (typeof arg !== \"object\" && typeof arg !== \"function\")`",
        |call| Ok(call.borrowed(0).as_object().is_none().into()),
    ),
    ("isRegExp", "DEP0055", "`arg instanceof RegExp`", |call| {
        Ok(is_kind(call.borrowed(0), &["RegExp"]).into())
    }),
    (
        "isString",
        "DEP0056",
        "`typeof arg === \"string\"`",
        |call| Ok(matches!(call.borrowed(0), Value::String(_)).into()),
    ),
    ("isSymbol", "DEP0057", "`arg === \"symbol\"`", |call| {
        Ok(matches!(call.borrowed(0), Value::Symbol(_)).into())
    }),
    ("isUndefined", "DEP0058", "`arg === undefined`", |call| {
        Ok(call.borrowed(0).is_undefined().into())
    }),
];
/// Node's messages differ in their spaces.
const SPACED: [&str; 5] = ["isBoolean", "isString", "isSymbol", "isDate", "isFunction"];

/// `Buffer.isBuffer(value)`, for programs that have buffers.
fn is_buffer(value: &Value) -> Completion<bool> {
    let class = get(&js::host_global(), "Buffer")?;
    if !is_function(&class) {
        return Ok(false);
    }
    let check = js::Method::member(&class, js::site!("isBuffer"))?;
    let found = check.call(std::slice::from_ref(value), "Buffer.isBuffer")?;
    Ok(js::to_boolean(&found))
}

/// `_extend(target, source)`.
fn extend(call: &Call<'_>) -> Completion {
    let (target, source) = (call.borrowed(0), call.borrowed(1));
    if is_object(source) {
        for name in js::object_names(source)?.iter().rev() {
            let key = js::to_property_key(name)?;
            js::put_value(target, &key, js::get_v(source, &key)?)?;
        }
    }
    Ok(target.clone())
}

/// `log(…)`: like `console.log`, after the time.
fn log(call: &Call<'_>) -> Completion {
    let class = js::host_global_at(js::site!("Date"))?;
    let now = js::evaluate_new(&class, &[], "Date")?;
    let part = |name: &str| {
        let own = js::call(&get(&now, name)?, &now, &[])?;
        Ok(js::number_to_uint32(js::to_number(&own)?))
    };
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let time = format!(
        "{} {} {:02}:{:02}:{:02}",
        part("getDate")?,
        months[part("getMonth")? as usize % 12],
        part("getHours")?,
        part("getMinutes")?,
        part("getSeconds")?
    );
    let console = js::host_global_at(js::site!("console"))?;
    let text = js::format(call.arguments)?;
    js::Method::member(&console, js::site!("log"))?
        .call(&["%s - %s".into(), time.into(), text.into()], "console.log")?;
    Ok(Value::Undefined)
}

/// Defines the functions for old programs on the exports of `node:util`.
pub(super) fn define(own: &Object) -> Completion<()> {
    let add = |name: &str, original: &Value, message: &str, code: &str| {
        let function = deprecate(original, &message.into(), &code.into())?;
        own.define_value(name, function, Attributes::ALL);
        Ok(())
    };
    let array = js::host_global_at(js::site!("Array"))?;
    let is_array = js::get_v_at(&array, js::site!("isArray"))?;
    add(
        "isArray",
        &is_array,
        "The `util.isArray` API is deprecated. Please use `Array.isArray()` instead.",
        "DEP0044",
    )?;
    for (name, code, instead, check) in CHECKS {
        let space = if SPACED.contains(name) { "  " } else { " " };
        let message =
            format!("The `util.{name}` API is deprecated.{space}Please use {instead} instead.");
        add(name, &js::native_method(*name, 1, *check), &message, code)?;
    }
    add(
        "_extend",
        &js::native_method("_extend", 2, extend),
        "The `util._extend` API is deprecated. Please use Object.assign() instead.",
        "DEP0060",
    )?;
    add(
        "log",
        &js::native_method("log", 0, log),
        "The `util.log API is deprecated. Please use console.log() with a custom formatter or a \
         third-party logger instead.",
        "DEP0059",
    )
}

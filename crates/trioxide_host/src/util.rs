//! `node:util`, and what the rest of the library uses of it.

pub(crate) mod colors;
pub(crate) mod comparisons;
mod debuglog;
pub(crate) mod deprecate;
pub(crate) mod diff;
mod mime;
mod parse_args;
mod parse_env;
pub(crate) mod promises;
mod style;
mod system_errors;
pub(crate) mod types;

pub use colors::colors;
#[cfg(feature = "terminal")]
pub(crate) use colors::define_depths;
pub use comparisons::comparisons;
pub use deprecate::deprecates;
#[cfg(feature = "env_file")]
pub(crate) use parse_env::variables;
use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object, Value};
pub use types::{all_types, types};

use crate::{
    common::{get, is_object, object},
    errors,
};

/// `util.inspect`, which others get too, as the methods with which values show themselves do.
fn inspect_function() -> Object {
    crate::exports!(make_inspect())
}

fn make_inspect() -> Object {
    let function = js::native_method("inspect", 2, inspect_as_told);
    let Value::Object(own) = &function else {
        return Object::new();
    };
    let custom = js::shared_symbol("nodejs.util.inspect.custom");
    own.define_value("custom", custom, Attributes::ALL);
    own.define_accessor(
        "defaultOptions",
        |_| Ok(default_options().into()),
        Some(set_default_options),
        Attributes::NONE,
    );
    if let Ok(colors) = style::colors() {
        own.define_value("colors", colors, Attributes::ALL);
    }
    own.define_value("styles", style::styles(), Attributes::ALL);
    js::set_inspect_function(own);
    own.clone()
}

/// The options that apply where a program gives none, once it asks for them.
fn default_options() -> Object {
    crate::exports!({
        let options = object([
            ("showHidden", false.into()),
            ("depth", 2.into()),
            ("colors", false.into()),
            ("customInspect", true.into()),
            ("showProxy", false.into()),
            ("maxArrayLength", 100.into()),
            ("maxStringLength", 10_000.into()),
            ("breakLength", 80.into()),
            ("compact", 3.into()),
            ("sorted", false.into()),
            ("getters", false.into()),
            ("numericSeparator", false.into()),
        ]);
        // An object that nothing else has can always be sealed.
        let _ = options.prevent_extensions();
        js::set_inspect_defaults(&options);
        options
    })
}

fn set_default_options(call: &Call<'_>) -> Completion {
    let given = call.borrowed(0);
    errors::check_object(given, "options")?;
    let options = default_options().into();
    for name in js::object_names(given)? {
        let key = js::to_property_key(&name)?;
        js::put_value(&options, &key, js::get_v(given, &key)?)?;
    }
    Ok(Value::Undefined)
}

/// `inspect(value, options)`, or as it was once, with `showHidden`, `depth` and `colors`.
fn inspect_as_told(call: &Call<'_>) -> Completion {
    let [value, options, depth, colors] = [0, 1, 2, 3].map(|index| call.borrowed(index));
    let is_older = matches!(options, Value::Boolean(_)) || call.arguments.len() > 2;
    if !is_older {
        return Ok(js::inspect_with_options(value, options)?.into());
    }
    let all = Object::new();
    for (name, value) in [("depth", depth), ("colors", colors)] {
        if !value.is_undefined() {
            all.define_value(name, value.clone(), Attributes::ALL);
        }
    }
    match options {
        Value::Boolean(_) => all.define_value("showHidden", options.clone(), Attributes::ALL),
        options => js::copy_data_properties(&all, options, &[])?,
    }
    Ok(js::inspect_with_options(value, &all.into())?.into())
}

/// `formatWithOptions(options, …)`.
fn format_as_told(call: &Call<'_>) -> Completion {
    let options = call.borrowed(0);
    if !is_object(options) {
        return Err(errors::invalid_type(
            "inspectOptions",
            "of type object",
            options,
        ));
    }
    format_with_options(call)
}

/// `inherits(constructor, parent)`.
fn inherits(call: &Call<'_>) -> Completion {
    let (constructor, parent) = (call.borrowed(0), call.borrowed(1));
    for (value, name) in [(constructor, "ctor"), (parent, "superCtor")] {
        if value.is_nullish() {
            return Err(errors::invalid_type(name, "of type function", value));
        }
    }
    let above = js::get_v_at(parent, js::site!("prototype"))?;
    if above.is_undefined() {
        return Err(errors::invalid_type(
            "superCtor.prototype",
            "of type object",
            &above,
        ));
    }
    if let Value::Object(constructor) = constructor {
        constructor.define_value("super_", parent.clone(), Attributes::HIDDEN);
    }
    let Value::Object(prototype) = js::get_v_at(constructor, js::site!("prototype"))? else {
        return Err(js::type_error(
            "Object.setPrototypeOf called on null or undefined",
        ));
    };
    let above = match above {
        Value::Object(above) => Some(above),
        Value::Null => None,
        _ => {
            return Err(js::type_error(
                "Object prototype may only be an Object or null",
            ));
        }
    };
    if !prototype.set_prototype_of(above)? {
        return Err(js::type_error("Cyclic __proto__ value"));
    }
    Ok(Value::Undefined)
}

/// `stripVTControlCharacters(text)`.
fn strip_control_characters(call: &Call<'_>) -> Completion {
    let text = errors::check_string(call.borrowed(0), "str")?;
    if !["\u{1b}", "\u{9b}"]
        .iter()
        .any(|start| text.index_of(&JsString::from(*start), 0).is_some())
    {
        return Ok(text.clone().into());
    }
    // The codes of terminals, after `ansi-regex`.
    let text = js::regexp_replace!(
        r"[\u001B\u009B][[\]()#;?]*(?:(?:(?:(?:;[-a-zA-Z\d\/\#&.:=?%@~_]+)*|[a-zA-Z\d]+(?:;[-a-zA-Z\d\/\#&.:=?%@~_]*)*)?(?:\u0007|\u001B\u005C|\u009C))|(?:(?:\d{1,4}(?:;\d{0,4})*)?[\dA-PR-TZcf-nq-uy=><~]))",
        "g",
        None,
        text,
        &"".into(),
        true
    )?;
    Ok(text.into())
}

/// `toUSVString(text)`.
fn to_well_formed(call: &Call<'_>) -> Completion {
    let text = js::to_string(call.borrowed(0))?;
    if text.is_well_formed() {
        return Ok(text.into());
    }
    Ok(String::from_utf16_lossy(&text.to_units()).into())
}

/// `node:util`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(crate::exports!(make_exports()?).into())
}

fn make_exports() -> Completion<Object> {
    let own = Object::new();
    deprecate::define(&own)?;
    own.define_functions(&[
        ("callbackify", 1, promises::callbackify),
        ("debuglog", 2, debuglog::debuglog),
        ("deprecate", 3, deprecate::deprecate_function),
        ("format", 0, format),
        ("styleText", 2, style::style_text),
        ("formatWithOptions", 1, format_as_told),
        ("getSystemErrorMap", 0, system_errors::map),
        ("getSystemErrorName", 1, system_errors::name),
        ("getSystemErrorMessage", 1, system_errors::message),
        ("inherits", 2, inherits),
        ("isDeepStrictEqual", 2, comparisons::is_deep_strict_equal),
        ("promisify", 1, promises::promisify),
        ("stripVTControlCharacters", 1, strip_control_characters),
        ("toUSVString", 1, to_well_formed),
        ("aborted", 2, promises::aborted),
        ("parseEnv", 1, parse_env::parse_env),
        ("parseArgs", 0, parse_args::parse_args),
        ("diff", 2, diff::diff),
        // Errors of compiled programs don't say where SIGINT came.
        ("setTraceSigInt", 1, |call| {
            errors::check_boolean(call.borrowed(0), "enable")?;
            Ok(Value::Undefined)
        }),
    ]);
    let value = own.clone().into();
    let debuglog = get(&value, "debuglog")?;
    own.define_value("debug", debuglog, Attributes::ALL);
    if let Value::Object(promisify) = get(&value, "promisify")? {
        promisify.define_value("custom", promises::custom(), Attributes::ALL);
    }
    own.define_value("inspect", inspect_function(), Attributes::ALL);
    own.define_value("types", types::object(), Attributes::ALL);
    let global = js::host_global();
    for name in ["TextDecoder", "TextEncoder"] {
        own.define_value(name, get(&global, name)?, Attributes::ALL);
    }
    mime::define(&own);
    // What `promisify` makes of the timers.
    let promised = crate::timers::promises_object().into();
    for name in ["setTimeout", "setImmediate"] {
        if let Value::Object(timer) = get(&global, name)? {
            let own = get(&promised, name)?;
            timer.define_value(promises::custom(), own, Attributes::CONFIGURABLE);
        }
    }
    Ok(own)
}

/// `util.inspect(value, options)`.
pub fn inspect(call: &Call<'_>) -> Completion {
    Ok(js::inspect_with_options(&call.argument(0), &call.argument(1))?.into())
}

/// `util.format(…)`.
pub fn format(call: &Call<'_>) -> Completion {
    Ok(js::format(call.arguments)?.into())
}

/// `util.formatWithOptions(options, …)`.
pub fn format_with_options(call: &Call<'_>) -> Completion {
    let values = call.arguments.get(1..).unwrap_or_default();
    Ok(js::format_with_options(&call.argument(0), values)?.into())
}

/// `string_width(text)`: the columns it takes in a terminal.
pub fn string_width(call: &Call<'_>) -> Completion {
    Ok(js::string_width(&crate::text(call, 0)?.to_string()).into())
}

/// `format_duration(milliseconds)`, as `console.timeEnd` shows it.
pub fn format_duration(call: &Call<'_>) -> Completion {
    let Value::Number(milliseconds) = call.argument(0) else {
        return Ok(Value::Undefined);
    };
    Ok(js::format_duration(milliseconds.get()).into())
}

/// `format_table(data, columns, options)`, as `console.table` shows it.
pub fn format_table(call: &Call<'_>) -> Completion {
    Ok(js::format_table(&call.argument(0), &call.argument(1), &call.argument(2))?.into())
}

/// `set_defaults(options)`: the options that apply where a program gives none.
pub fn set_defaults(call: &Call<'_>) -> Completion {
    if let Value::Object(options) = &call.argument(0) {
        js::set_inspect_defaults(options);
    }
    Ok(Value::Undefined)
}

/// `set_inspect(function)`: what a value's own inspecting method gets to inspect others with.
pub fn set_inspect(call: &Call<'_>) -> Completion {
    if let Value::Object(function) = &call.argument(0) {
        js::set_inspect_function(function);
    }
    Ok(Value::Undefined)
}

/// `kind(value)`: what kind of object a value is, whatever its prototype says.
pub fn kind(call: &Call<'_>) -> Completion {
    Ok(js::object_kind(&call.argument(0)).map_or(Value::Undefined, Value::from))
}

/// `set_clone_steps(prototype, steps)`: how the objects of a class of the library are cloned.
pub fn set_clone_steps(call: &Call<'_>) -> Completion {
    if let Value::Object(prototype) = &call.argument(0) {
        js::set_clone_steps(prototype, call.argument(1));
    }
    Ok(Value::Undefined)
}

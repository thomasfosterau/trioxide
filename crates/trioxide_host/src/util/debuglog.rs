//! `util.debuglog`: messages that only show if `NODE_DEBUG` lists their section.

use std::cell::OnceCell;

use trioxide_ecma::{self as js, Attributes, Call, Completion, FunctionKind, Object, Value};

use super::colors::has_colors;
use crate::common::{is_function, process, write_to};

/// Whether a text is as a pattern says, in which `*` stands for anything.
fn fits(pattern: &str, text: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else {
        return pattern == text;
    };
    let Some(text) = text.strip_prefix(start) else {
        return false;
    };
    (0..=text.len())
        .filter_map(|at| text.get(at..))
        .any(|text| fits(rest, text))
}

/// Whether `NODE_DEBUG` lists a section. Only what it is the first time counts.
fn is_listed(section: &str) -> Completion<bool> {
    thread_local!(static LIST: OnceCell<Vec<String>> = const { OnceCell::new() });
    if LIST.with(|list| list.get().is_none()) {
        let env = js::get_v_at(&process()?, js::site!("env"))?;
        let list = match js::get_v_at(&env, js::site!("NODE_DEBUG"))? {
            Value::String(list) if !list.is_empty() => {
                let list = list.to_string().to_lowercase();
                list.split(',').map(str::to_owned).collect()
            }
            _ => Vec::new(),
        };
        LIST.with(|own| own.get_or_init(|| list).len());
    }
    let section = section.to_lowercase();
    Ok(LIST.with(|list| {
        let list = list.get().map(Vec::as_slice).unwrap_or_default();
        list.iter().any(|pattern| fits(pattern, &section))
    }))
}

/// Writes a message for the section in the function's first value.
fn write(call: &Call<'_>) -> Completion {
    let [section] = call.values();
    let process = process()?;
    let stderr = js::get_v_at(&process, js::site!("stderr"))?;
    let options = Object::new();
    options.define_value("colors", has_colors(&stderr)?, Attributes::ALL);
    let options = options.into();
    let message = js::format_with_options(&options, call.arguments)?;
    let id = js::get_v_at(&process, js::site!("pid"))?;
    let id = js::inspect_with_options(&id, &options)?;
    write_to(
        &stderr,
        &format!("{} {id}: {message}\n", js::to_string(section)?),
    )?;
    Ok(Value::Undefined)
}

fn warn_of_secrets(section: &str) -> Completion<()> {
    if !matches!(section, "HTTP" | "HTTP2") {
        return Ok(());
    }
    let message = format!(
        "Setting the NODE_DEBUG environment variable to '{}' can expose sensitive data (such as \
         passwords, tokens and authentication headers) in the resulting log.",
        section.to_lowercase()
    );
    js::Method::member(&process()?, js::site!("emitWarning"))?
        .call(&[message.into()], "process.emitWarning")?;
    Ok(())
}

/// Defines the getter `enabled` of a function for a section.
fn define_enabled(function: &Object, section: &Value) -> Completion<()> {
    let getter = crate::common::closure("get enabled", [section], |call| {
        let [section] = call.values();
        Ok(is_listed(&js::to_string(section)?.to_string())?.into())
    });
    let property = js::PropertyDescriptor {
        get: Some(getter),
        enumerable: Some(true),
        configurable: Some(true),
        ..js::PropertyDescriptor::default()
    };
    js::define_property_or_throw(function, &js::key!("enabled"), property)
}

/// `debuglog(section, ready)`.
pub(super) fn debuglog(call: &Call<'_>) -> Completion {
    let section = js::to_string(call.borrowed(0))?.to_string().to_uppercase();
    let section = Value::from(section);
    let is_ready = js::Binding::new(false.into());
    let logger = js::function_create(
        FunctionKind::Method,
        &js::key!("logger"),
        0,
        js::captured([&is_ready], [&section, call.borrowed(1)], []),
        |call| {
            let [is_ready] = call.captures();
            let [section, ready] = call.values();
            let name = js::to_string(section)?.to_string();
            let is_listed = is_listed(&name)?;
            let is_first = !js::to_boolean(&is_ready.value());
            is_ready.initialize(true.into());
            if !is_first && !is_listed {
                return Ok(Value::Undefined);
            }
            let debug = crate::common::closure(
                "debug",
                [section],
                if is_listed {
                    write
                } else {
                    |_| Ok(Value::Undefined)
                },
            );
            if is_first {
                if is_listed {
                    warn_of_secrets(&name)?;
                }
                if is_function(ready)
                    && let Value::Object(own) = &debug
                {
                    define_enabled(own, section)?;
                    js::call(ready, &Value::Undefined, std::slice::from_ref(&debug))?;
                }
            }
            js::call(&debug, &Value::Undefined, call.arguments)
        },
    );
    define_enabled(&logger, &section)?;
    Ok(logger.into())
}

//! `native:warning`: `process.emitWarning`, also for modules that `node:process` itself needs.

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

use crate::errors::{self, check_string};

fn is_function(value: &Value) -> bool {
    value.as_object().is_some_and(Object::is_callable)
}

/// `emitWarning(warning, type, code, constructor)`, or with an object of options.
fn emit(call: &Call<'_>) -> Completion {
    let warning = call.borrowed(0);
    let [mut kind, mut code, mut constructor] = [1, 2, 3].map(|index| call.argument(index));
    let mut detail = Value::Undefined;
    if is_function(&kind) {
        (kind, code, constructor) = ("Warning".into(), Value::Undefined, kind);
    } else if kind.as_object().is_some() && !js::is_array(&kind)? {
        let options = kind;
        let get = |name: &str| js::get_v(&options, &name.into());
        constructor = get("ctor")?;
        code = get("code")?;
        if let text @ Value::String(_) = get("detail")? {
            detail = text;
        }
        kind = get("type")?;
        if !js::to_boolean(&kind) {
            kind = "Warning".into();
        }
    }
    if !kind.is_undefined() {
        check_string(&kind, "type")?;
    }
    if is_function(&code) {
        (code, constructor) = (Value::Undefined, code);
    } else if !code.is_undefined() {
        check_string(&code, "code")?;
    }
    let warning = match warning {
        Value::String(text) => {
            let constructor = if js::to_boolean(&constructor) {
                constructor
            } else {
                call.function.into()
            };
            made(text, &kind, code, detail, constructor)?
        }
        Value::Object(_) if js::object_kind(warning) == Some("Error") => warning.clone(),
        _ => {
            return Err(errors::invalid_type(
                "warning",
                "of type string or an instance of Error",
                warning,
            ));
        }
    };
    send(warning)?;
    Ok(Value::Undefined)
}

/// An error for the text of a warning.
fn made(
    text: &js::JsString,
    kind: &Value,
    code: Value,
    detail: Value,
    constructor: Value,
) -> Completion {
    let class = js::host_global_at(js::site!("Error"))?;
    let error = js::evaluate_new(&class, &[text.clone().into()], "Error")?;
    let name = if js::to_boolean(kind) {
        kind.clone()
    } else {
        "Warning".into()
    };
    if let Value::Object(error) = &error {
        error.define_value("name", name, Attributes::ALL);
        for (name, value) in [("code", code), ("detail", detail)] {
            if !value.is_undefined() {
                error.define_value(name, value, Attributes::ALL);
            }
        }
    }
    js::Method::member(&class, js::site!("captureStackTrace"))?
        .call(&[error.clone(), constructor], "Error.captureStackTrace")?;
    Ok(error)
}

/// Shows a warning and tells the program of it, once what runs now is done.
fn send(warning: Value) -> Completion<()> {
    let process = js::host_global_at(js::site!("process"))?;
    let is_set = |name: &str| Ok(js::to_boolean(&js::get_v(&process, &name.into())?));
    let name = js::get_v_at(&warning, js::site!("name"))?;
    let is_deprecation = matches!(&name, Value::String(name) if *name == *"DeprecationWarning");
    if is_deprecation && is_set("noDeprecation")? {
        return Ok(());
    }
    let throws = is_deprecation && is_set("throwDeprecation")?;
    let task = js::native_closure("", move |_| {
        if throws {
            return Err(js::Throw::new(warning.clone()));
        }
        show(&warning, is_deprecation)?;
        Ok(Value::Undefined)
    });
    js::Method::member(&process, js::site!("nextTick"))?.call(&[task], "process.nextTick")?;
    Ok(())
}

fn show(warning: &Value, is_deprecation: bool) -> Completion<()> {
    let process = js::host_global_at(js::site!("process"))?;
    let get = |name: &str| js::get_v(&process, &name.into());
    let is_traced = js::to_boolean(&get("traceProcessWarnings")?)
        || (is_deprecation && js::to_boolean(&get("traceDeprecation")?));
    let stack = js::get_v_at(warning, js::site!("stack"))?;
    let shown = if is_traced && js::to_boolean(&stack) {
        &stack
    } else {
        warning
    };
    let code = js::get_v_at(warning, js::site!("code"))?;
    let code = if js::to_boolean(&code) {
        format!("[{}] ", js::to_string(&code)?)
    } else {
        String::new()
    };
    let id = js::to_string(&get("pid")?)?;
    write(
        &process,
        &format!("(node:{id}) {code}{}\n", js::to_string(shown)?),
    )?;
    if let Value::String(detail) = js::get_v_at(warning, js::site!("detail"))? {
        write(&process, &format!("{detail}\n"))?;
    }
    let emit = get("emit")?;
    if !emit.is_nullish() {
        js::call(&emit, &process, &["warning".into(), warning.clone()])?;
    }
    Ok(())
}

fn write(process: &Value, text: &str) -> Completion<()> {
    let stderr = js::get_v_at(process, js::site!("stderr"))?;
    js::Method::member(&stderr, js::site!("write"))?
        .call(&[text.into()], "process.stderr.write")?;
    Ok(())
}

/// A warning that something is deprecated, which `source` stands for in its stack.
#[cfg(any(
    feature = "async_hooks",
    feature = "dns",
    feature = "url",
    feature = "util"
))]
pub(crate) fn deprecated(message: &Value, code: &Value, source: Value) -> Completion<()> {
    let kind = "DeprecationWarning".into();
    let arguments = if code.is_undefined() {
        vec![message.clone(), kind, source]
    } else {
        vec![message.clone(), kind, code.clone(), source]
    };
    let process = js::host_global_at(js::site!("process"))?;
    let own = js::get_v_at(&process, js::site!("emitWarning"))?;
    let own = if own.is_nullish() {
        js::get_v_at(&exports_object().into(), js::site!("emitWarning"))?
    } else {
        own
    };
    js::call(&own, &process, &arguments)?;
    Ok(())
}

pub(crate) fn exports_object() -> Object {
    crate::exports!({
        let exports = Object::new();
        exports.define_functions(&[("emitWarning", 4, emit)]);
        exports
    })
}

/// `emitWarning`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(exports_object().into())
}

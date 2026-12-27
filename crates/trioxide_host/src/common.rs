//! What the modules of the library that are Rust need of the program's objects.

use trioxide_ecma::{self as js, Completion, FunctionKind, Object, Value};

/// Whether a value can be called.
pub(crate) fn is_function(value: &Value) -> bool {
    value.as_callable().is_some()
}

/// Whether a value is an object that isn't a function: `typeof` is `"object"` and it isn't `null`.
pub(crate) fn is_object(value: &Value) -> bool {
    value.as_object().is_some_and(|it| !it.is_callable())
}

/// The global `process`.
pub(crate) fn process() -> Completion {
    js::host_global_at(js::site!("process"))
}

/// A property, by a name that isn't always the same.
pub(crate) fn get(value: &Value, name: &str) -> Completion {
    js::get_v(value, &name.into())
}

/// A property of its own, or `undefined`.
pub(crate) fn own(value: &Value, name: &str) -> Completion {
    if js::object_has_own(value, &Value::from(name))? {
        get(value, name)
    } else {
        Ok(Value::Undefined)
    }
}

/// Calls the method of the prototype of a built-in class on a value.
pub(crate) fn call_built_in(class: &str, method: &str, this: &Value) -> Completion {
    let class = get(&js::host_global(), class)?;
    let prototype = js::get_v_at(&class, js::site!("prototype"))?;
    js::call(&get(&prototype, method)?, this, &[])
}

/// Whether a value is an instance of a global class, if there is one.
pub(crate) fn is_instance(value: &Value, class: &str) -> Completion<bool> {
    let class = get(&js::host_global(), class)?;
    Ok(is_function(&class) && js::instanceof_operator(value, &class)?)
}

/// Writes text to a stream.
pub(crate) fn write_to(stream: &Value, text: &str) -> Completion<()> {
    js::Method::member(stream, js::site!("write"))?.call(&[text.into()], "stream.write")?;
    Ok(())
}

/// A function that has values, which `code` finds with `Call::values`.
pub(crate) fn closure<const N: usize>(name: &str, values: [&Value; N], code: js::Code) -> Value {
    let captures = js::captured([], values, []);
    js::function_create(FunctionKind::Method, &name.into(), 0, captures, code).into()
}

/// An object with these properties, as from a literal.
pub(crate) fn object<const N: usize>(properties: [(&str, Value); N]) -> Object {
    let object = Object::new();
    for (name, value) in properties {
        object.define_value(name, value, js::Attributes::ALL);
    }
    object
}

//! Functions that Node's modules give to programs, and what they do with those of programs.

use trioxide_ecma::{
    self as js, Call, Completion, Cyclic, FunctionKind, Instance, Kept, Nullable, PropertyKey,
    Value,
};

/// A function that keeps `instance` and runs `code`.
pub(crate) fn function_of<T: Cyclic>(
    name: &PropertyKey,
    length: u32,
    instance: &Instance<T>,
    code: fn(&Call<'_>) -> Completion,
) -> Value {
    let kept = Kept::of_cyclic(&Nullable::of(instance.clone()));
    let captured = js::captured([], [], [kept]);
    js::function_create(FunctionKind::Method, name, length, captured, code).into()
}

pub(crate) fn is_function(value: &Value) -> bool {
    value.as_object().is_some_and(js::Object::is_callable)
}

/// A function without a name that has `values`, which the collector can see.
#[cfg(any(
    feature = "duplexify",
    feature = "http1",
    feature = "tls",
    feature = "web_transfer"
))]
pub(crate) fn closure<const N: usize>(values: [&Value; N], code: js::Code) -> Value {
    let captured = js::captured([], values, []);
    js::function_create(FunctionKind::Method, &js::key!(""), 0, captured, code).into()
}

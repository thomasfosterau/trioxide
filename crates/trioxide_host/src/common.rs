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

/// The new object that a constructor is for, or `this` if that is an instance already.
pub(crate) fn made_by(call: &js::Call<'_>, class: &Object) -> Completion {
    let class: Value = class.into();
    if call.new_target.is_none() && js::ordinary_has_instance(&class, call.this)? {
        return Ok(call.this.clone());
    }
    let prototype = js::get_v_at(&class, js::site!("prototype"))?;
    let prototype = prototype.as_object().cloned().unwrap_or_default();
    Ok(Object::create(Some(js::prototype_for(call, &prototype)?)).into())
}

/// Throws if a class is called without `new`.
pub(crate) fn needs_new(call: &js::Call<'_>, name: &str) -> Completion<()> {
    if call.new_target.is_some() {
        return Ok(());
    }
    let message = format!("Class constructor {name} cannot be invoked without 'new'");
    Err(js::type_error(&message))
}

/// `ERR_ILLEGAL_CONSTRUCTOR`, for the classes of the web that only the library makes objects of.
#[cold]
pub(crate) fn illegal_constructor() -> js::Throw {
    let kind = js::ErrorKind::Type;
    js::coded_error(kind, "ERR_ILLEGAL_CONSTRUCTOR", "Illegal constructor")
}

/// `ERR_INVALID_THIS`.
#[cold]
pub(crate) fn invalid_this(name: &str) -> js::Throw {
    let message = format!("Value of \"this\" must be of type {name}");
    js::coded_error(js::ErrorKind::Type, "ERR_INVALID_THIS", &message)
}

/// What `util.inspect` shows for an object of a class of the web, as its method under
/// `nodejs.util.inspect.custom`: the name of the class and some of its properties.
pub(crate) fn show_as(name: &str, properties: &Object, call: &js::Call<'_>) -> Completion {
    let given = call.borrowed(1);
    let options = Object::new();
    js::copy_data_properties(&options, given, &[])?;
    let depth = match js::get_v_at(given, js::site!("depth"))? {
        depth if depth.is_nullish() => Value::Null,
        depth => (js::to_number(&depth)? - 1.0).into(),
    };
    options.define_value("depth", depth, js::Attributes::ALL);
    let shown = js::call(
        call.borrowed(2),
        &Value::Undefined,
        &[properties.into(), options.into()],
    )?;
    Ok(format!("{name} {}", js::to_string(&shown)?).into())
}

/// Names an interface of the web.
pub(crate) fn name_interface(prototype: &Object, name: &str) {
    let tag = js::Symbol::to_string_tag();
    prototype.define_value(tag, name, js::Attributes::CONFIGURABLE);
}

/// `new` of the class above one that is made with `new`, whose prototype the object gets.
pub(crate) fn construct_with(
    parent: &Object,
    arguments: &[Value],
    new_target: &Object,
) -> Completion<Object> {
    if !parent.is_constructor() {
        return Err(js::type_error("Super constructor is not a constructor"));
    }
    parent.construct(arguments, new_target)
}

/// The class that a global names.
pub(crate) fn global_class(name: Completion) -> Completion<Object> {
    let class = name?;
    let class = class.as_object().cloned();
    class.ok_or_else(|| js::type_error("Super constructor is not a constructor"))
}

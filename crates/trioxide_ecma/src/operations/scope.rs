//! Names that are properties of objects: those of `with` statements (Object Environment Records,
//! ECMA-262 §9.1.1.2), and the global object for the variables of scripts (§9.1.1.4).

use super::{object::not_defined, sloppy};
use crate::{
    Attributes, Completion, Object, PropertyDescriptor, PropertyKey, PropertyValue, Symbol, Value,
    define_property_or_throw, error, is_strictly_equal, put_value, realm::intrinsics, to_boolean,
};

/// `ResolveBinding`: the first of `objects`, innermost first, that has a name.
pub fn find_binding(objects: &[&Value], key: &PropertyKey) -> Completion<Option<Value>> {
    for value in objects {
        if let Value::Object(object) = value
            && has_binding(object, key)?
        {
            return Ok(Some((*value).clone()));
        }
    }
    Ok(None)
}

/// `WithBaseObject`: `this` for a function found in `object`, which is one of `objects` if it is of
/// a `with`, and otherwise has what `eval` declared.
pub fn with_base_object(object: Value, objects: &[&Value]) -> Value {
    if objects.iter().any(|it| is_strictly_equal(*it, &object)) {
        object
    } else {
        Value::Undefined
    }
}

/// `HasBinding`: whether an object has a name that its `Symbol.unscopables` doesn't exclude.
fn has_binding(object: &Object, key: &PropertyKey) -> Completion<bool> {
    if !object.has_property(key)? {
        return Ok(false);
    }
    let unscopables = PropertyKey::Symbol(Symbol::unscopables());
    let Value::Object(unscopables) = object.get(&unscopables, &object.into())? else {
        return Ok(true);
    };
    Ok(!to_boolean(&unscopables.get(key, &(&unscopables).into())?))
}

/// `GetBindingValue`: the value of a name that [`find_binding`] found in `object`, which may have
/// lost it since.
pub fn get_binding_value(object: &Value, key: &PropertyKey, is_strict: bool) -> Completion {
    let Value::Object(of) = object else {
        return Ok(Value::Undefined);
    };
    if of.has_property(key)? {
        return of.get(key, object);
    }
    if is_strict {
        return Err(not_defined(key));
    }
    Ok(Value::Undefined)
}

/// `SetMutableBinding`: assigns a name that [`find_binding`] found in `object`.
pub fn set_mutable_binding(
    object: &Value,
    key: &PropertyKey,
    value: Value,
    is_strict: bool,
) -> Completion<()> {
    let Value::Object(of) = object else {
        return Ok(());
    };
    let still_exists = of.has_property(key)?;
    if !is_strict {
        return sloppy::put_value(object, key, value);
    }
    if !still_exists {
        return Err(not_defined(key));
    }
    put_value(object, key, value)
}

/// The value of a global variable, or `undefined` if there is none.
pub fn global_or_undefined(key: &PropertyKey) -> Completion {
    if let Some(value) = read_script_variable(key) {
        return value;
    }
    let global = &intrinsics().global;
    global.get(key, &global.into())
}

/// The value of what a script that is evaluated declares with `let`, `const` or `class`.
#[cfg(feature = "interpret")]
pub(super) use crate::interpret::{
    assign_script_variable, is_script_variable, read_script_variable,
};

/// Nothing is evaluated without the interpreter.
#[cfg(not(feature = "interpret"))]
mod no_scripts {
    use crate::{Completion, PropertyKey, Value};

    /// Nothing needs a script's variables without the interpreter.
    pub fn share_script_scope(_: &[Value]) {}

    #[inline]
    pub fn is_script_variable(_: &PropertyKey) -> bool {
        false
    }

    #[inline]
    pub fn read_script_variable(_: &PropertyKey) -> Option<Completion> {
        None
    }

    #[inline]
    pub fn assign_script_variable(_: &PropertyKey, value: Value) -> Result<Completion<()>, Value> {
        Err(value)
    }
}
#[cfg(not(feature = "interpret"))]
pub use no_scripts::share_script_scope;
#[cfg(not(feature = "interpret"))]
pub(super) use no_scripts::{assign_script_variable, is_script_variable, read_script_variable};

/// `GlobalDeclarationInstantiation`: declares what a script does, before it runs. `lexical` are the
/// names of its `let`s, `const`s and classes, which aren't properties of the global object.
pub fn instantiate_script<const N: usize>(
    lexical: &[PropertyKey],
    variables: &[PropertyKey],
    functions: [(PropertyKey, Value); N],
) -> Completion<()> {
    let global = &intrinsics().global;
    for key in lexical {
        // `HasRestrictedGlobalProperty`
        let own = global.get_own_property(key)?;
        if own.is_some_and(|it| !it.attributes.configurable) || is_script_variable(key) {
            return Err(redeclared(key));
        }
    }
    let function_keys = functions.iter().map(|(key, _)| key);
    for key in function_keys.chain(variables) {
        if is_script_variable(key) {
            return Err(redeclared(key));
        }
    }
    for (key, _) in &functions {
        if !can_declare_function(global, key)? {
            return Err(cannot_declare(key));
        }
    }
    for key in variables {
        if global.get_own_property(key)?.is_none() && !global.is_extensible()? {
            return Err(cannot_declare(key));
        }
    }
    for (key, function) in functions {
        // `CreateGlobalFunctionBinding`
        let own = global.get_own_property(&key)?;
        let is_new = own.is_none_or(|it| it.attributes.configurable);
        let descriptor = PropertyDescriptor {
            value: Some(function.clone()),
            writable: is_new.then_some(true),
            enumerable: is_new.then_some(true),
            configurable: is_new.then_some(false),
            ..PropertyDescriptor::default()
        };
        define_property_or_throw(global, &key, descriptor)?;
        put_value(&global.into(), &key, function)?;
    }
    for key in variables {
        // `CreateGlobalVarBinding`
        if global.get_own_property(key)?.is_none() {
            let attributes = Attributes {
                configurable: false,
                ..Attributes::ALL
            };
            let descriptor = PropertyDescriptor::data(Value::Undefined, attributes);
            define_property_or_throw(global, key, descriptor)?;
        }
    }
    Ok(())
}

/// `CanDeclareGlobalFunction`
fn can_declare_function(global: &Object, key: &PropertyKey) -> Completion<bool> {
    let Some(own) = global.get_own_property(key)? else {
        return global.is_extensible();
    };
    let is_plain = matches!(own.value, PropertyValue::Data(_))
        && own.attributes.writable
        && own.attributes.enumerable;
    Ok(is_plain || own.attributes.configurable)
}

fn redeclared(key: &PropertyKey) -> crate::Throw {
    error::syntax_error(&format!(
        "Identifier '{}' has already been declared",
        key.to_js_string()
    ))
}

fn cannot_declare(key: &PropertyKey) -> crate::Throw {
    error::type_error(&format!(
        "Identifier '{}' cannot be declared as a global",
        key.to_js_string()
    ))
}

//! `GlobalDeclarationInstantiation` and `EvalDeclarationInstantiation` (ECMA-262 §16.1.7,
//! §19.2.1.3).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use rustc_hash::FxHashMap;

use super::{
    code::{Layout, LayoutKind, VariableKind},
    machine::{Reference, Scope},
    names::{Lexical, Variables},
    outside,
};
use crate::{
    Attributes, Binding, Completion, Object, Property, PropertyDescriptor, PropertyKey, Throw,
    Value, error, realm::intrinsics,
};

/// What scripts declare with `let`, `const` and `class`: the declarative part of a realm's
/// global environment.
#[derive(Debug, Default)]
pub(crate) struct ScriptScope {
    evaluated: RefCell<FxHashMap<PropertyKey, (Binding, VariableKind)>>,
    /// Those of compiled scripts.
    compiled: RefCell<Vec<Scope>>,
    /// Whether there is anything, which global variables ask each time.
    is_used: Cell<bool>,
}

pub(super) fn script_variable(key: &PropertyKey) -> Option<Reference> {
    let scope = &intrinsics().script_scope;
    if !scope.is_used.get() {
        return None;
    }
    if let Some((binding, kind)) = scope.evaluated.borrow().get(key).cloned() {
        return Some(Reference::Single(binding, kind));
    }
    let compiled = scope.compiled.borrow();
    if compiled.is_empty() || matches!(key, PropertyKey::Symbol(_)) {
        return None;
    }
    let name = key.to_js_string().to_string();
    compiled.iter().find_map(|it| {
        let (slot, kind) = it.layout.position(&name)?;
        Some(Reference::Slot(it.clone(), slot, kind))
    })
}

/// Whether a script declares a variable that isn't a property of the global object.
#[inline]
pub(crate) fn is_script_variable(key: &PropertyKey) -> bool {
    intrinsics().script_scope.is_used.get() && script_variable(key).is_some()
}

/// The value of such a variable, for compiled code.
#[inline]
pub(crate) fn read_script_variable(key: &PropertyKey) -> Option<Completion> {
    if !intrinsics().script_scope.is_used.get() {
        return None;
    }
    script_variable(key)?.variable(key)
}

/// Assigns such a variable, or gives the value back.
pub(crate) fn assign_script_variable(
    key: &PropertyKey,
    value: Value,
) -> Result<Completion<()>, Value> {
    let Some(variable) = script_variable(key) else {
        return Err(value);
    };
    Ok(match variable {
        Reference::Slot(.., VariableKind::Const) | Reference::Single(_, VariableKind::Const) => {
            let read = variable.variable(key).unwrap_or(Ok(Value::Undefined));
            read.and_then(|_| crate::assign_to_constant())
        }
        Reference::Slot(scope, slot, _) => scope.set(slot, value),
        Reference::Single(binding, _) => binding.set(&key.to_js_string().to_string(), value),
        _ => unreachable!("scripts declare no others"),
    })
}

/// Lets code that is evaluated use what a compiled script declares with `let`, `const` and `class`.
/// The texts and functions are those of [`evaluate_in_scopes`](super::evaluate_in_scopes).
pub fn share_script_scope(variables: &[Value]) {
    let scope = &intrinsics().script_scope;
    scope.compiled.borrow_mut().extend(outside::read(variables));
    scope.is_used.set(true);
}

pub(super) fn initialize_script(key: &PropertyKey, value: Value) {
    if let Some(Reference::Single(binding, _)) = script_variable(key) {
        binding.initialize_shared(value);
    }
}

/// Where the variables of a script or `eval` go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Destination {
    /// A scope of its own, for strict code in `eval`.
    Own,
    /// The global object. Those that `eval` declares can be deleted.
    Global { deletable: bool },
    /// The scope with this index, which is of a function around the `eval`.
    Function(usize),
}

impl Destination {
    pub(super) fn of_eval(outer: &[Rc<Layout>], is_strict: bool) -> Self {
        if is_strict {
            return Self::Own;
        }
        let is_evaluated = |it: &Rc<Layout>| {
            matches!(
                it.kind,
                LayoutKind::Evaluated | LayoutKind::EvaluatedParameters
            )
        };
        match outer.iter().rposition(is_evaluated) {
            Some(scope) => Self::Function(scope),
            None => Self::Global { deletable: true },
        }
    }
}

fn redeclared(name: &str) -> Throw {
    error::syntax_error(&format!("Identifier '{name}' has already been declared"))
}

/// Whether a `var` would be in conflict with what is declared between it and where it goes.
fn is_taken(name: &str, destination: Destination, outer: &[Rc<Layout>]) -> bool {
    let from = match destination {
        Destination::Own => return false,
        Destination::Global { .. } => {
            if script_variable(&name.into()).is_some() {
                return true;
            }
            0
        }
        Destination::Function(scope) => scope + 1,
    };
    outer[from..].iter().any(|layout| {
        let found = layout.position(name);
        found.is_some_and(|(_, kind)| kind != VariableKind::Catch)
    })
}

/// Checks everything that can be wrong with the declarations, so that nothing is declared if
/// something is. Drops the functions in blocks that can't be variables.
pub(super) fn check(
    variables: &mut Variables<'_, '_>,
    lexical: &[Lexical<'_>],
    destination: Destination,
    outer: &[Rc<Layout>],
    is_script: bool,
) -> Completion<()> {
    let global = &intrinsics().global;
    if is_script {
        for (name, _) in lexical {
            let key = PropertyKey::from(*name);
            let is_restricted = global
                .get_own_property(&key)?
                .is_some_and(|it| !it.attributes.configurable);
            if is_restricted || script_variable(&key).is_some() {
                return Err(redeclared(name));
            }
        }
    }
    for name in &variables.names.0 {
        if is_taken(name, destination, outer) {
            return Err(redeclared(name));
        }
    }
    let is_global = matches!(destination, Destination::Global { .. });
    if is_global {
        for name in &variables.names.0 {
            let key = PropertyKey::from(*name);
            let is_function = variables
                .functions
                .iter()
                .any(|it| it.id.as_ref().is_some_and(|id| id.name == *name));
            let allowed = if is_function {
                can_declare_function(global, &key)?
            } else {
                can_declare_variable(global, &key)?
            };
            if !allowed {
                return Err(error::type_error(&format!(
                    "Identifier '{name}' has already been declared"
                )));
            }
        }
    }
    let mut allowed = Vec::new();
    for (name, position) in std::mem::take(&mut variables.block_functions) {
        let is_allowed = !is_taken(name, destination, outer)
            && (!is_global || can_declare_function(global, &name.into())?)
            // The script's own `let` was looked at before.
            && (!is_script || !lexical.iter().any(|(own, _)| *own == name));
        if is_allowed {
            allowed.push((name, position));
        }
    }
    variables.block_functions = allowed;
    if is_script {
        let script_scope = &intrinsics().script_scope;
        script_scope
            .is_used
            .set(script_scope.is_used.get() || !lexical.is_empty());
        let mut scope = script_scope.evaluated.borrow_mut();
        for (name, kind) in lexical {
            scope.insert((*name).into(), (Binding::uninitialized(), *kind));
        }
    }
    Ok(())
}

/// `CanDeclareGlobalVar`.
fn can_declare_variable(global: &Object, key: &PropertyKey) -> Completion<bool> {
    Ok(global.get_own_property(key)?.is_some() || global.is_extensible()?)
}

/// `CanDeclareGlobalFunction`.
fn can_declare_function(global: &Object, key: &PropertyKey) -> Completion<bool> {
    let Some(existing) = global.get_own_property(key)? else {
        return global.is_extensible();
    };
    let is_plain = matches!(existing.value, crate::PropertyValue::Data(_))
        && existing.attributes.writable
        && existing.attributes.enumerable;
    Ok(existing.attributes.configurable || is_plain)
}

/// Declares a variable, or a function with its value.
pub(super) fn declare(
    key: &PropertyKey,
    function: Option<Value>,
    destination: Destination,
    scopes: &[Scope],
) -> Completion<()> {
    let attributes = |deletable| Attributes {
        configurable: deletable,
        ..Attributes::ALL
    };
    match destination {
        Destination::Own => unreachable!("they are in slots"),
        Destination::Global { deletable } => {
            let global = &intrinsics().global;
            let existing = global.get_own_property(key)?;
            let Some(function) = function else {
                if existing.is_none() && global.is_extensible()? {
                    let property = Property::data(Value::Undefined, attributes(deletable));
                    global.define_own_property(key, property.into())?;
                }
                return Ok(());
            };
            let descriptor = if existing.is_none_or(|it| it.attributes.configurable) {
                PropertyDescriptor::data(function.clone(), attributes(deletable))
            } else {
                PropertyDescriptor {
                    value: Some(function.clone()),
                    ..PropertyDescriptor::default()
                }
            };
            crate::define_property_or_throw(global, key, descriptor)?;
            crate::put_value(&global.into(), key, function)
        }
        Destination::Function(scope) => {
            if let Some((scope, slot)) = own_variable(key, scope, scopes) {
                if let Some(function) = function {
                    scope.set(slot, function)?;
                }
                return Ok(());
            }
            let object = scopes[scope].binding.value();
            let object = object.as_object().expect("it holds the variables");
            match function {
                Some(function) => crate::create_data_property_or_throw(object, key, function),
                None if object.get_own_property(key)?.is_none() => {
                    crate::create_data_property_or_throw(object, key, Value::Undefined)
                }
                None => Ok(()),
            }
        }
    }
}

/// A variable that the function around an `eval` declares itself.
fn own_variable<'s>(
    key: &PropertyKey,
    evaluated: usize,
    scopes: &'s [Scope],
) -> Option<(&'s Scope, u16)> {
    if scopes[evaluated].layout.kind == LayoutKind::EvaluatedParameters {
        return None;
    }
    let name = key.to_js_string().to_string();
    for scope in scopes[..evaluated].iter().rev() {
        if let Some((slot, _)) = scope.layout.position(&name) {
            return Some((scope, slot));
        }
        if scope.layout.starts_variables {
            return None;
        }
    }
    None
}

/// Gives the variable for a function in a block that function.
pub(super) fn put(
    key: &PropertyKey,
    value: Value,
    destination: Destination,
    scopes: &[Scope],
) -> Completion<()> {
    match destination {
        Destination::Own => unreachable!("sloppy code only"),
        Destination::Global { .. } => {
            let global = Value::from(&intrinsics().global);
            crate::sloppy::put_value(&global, key, value)
        }
        Destination::Function(evaluated) => {
            if let Some((scope, slot)) = own_variable(key, evaluated, scopes) {
                return scope.set(slot, value);
            }
            crate::sloppy::put_value(&scopes[evaluated].binding.value(), key, value)
        }
    }
}

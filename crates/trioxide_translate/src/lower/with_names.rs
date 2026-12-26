//! Names that the objects of `with` statements may have (ECMA-262 §9.1.1.2).

use std::fmt::Write as _;

use oxc_ast::ast::{Expression, IdentifierReference};

use super::{Ex, Lowerer, assign::Place, quote};
use crate::{direct_evals::SCOPE, with_statements::ScopedName};

impl<'a> Lowerer<'_, 'a> {
    /// `ResolveBinding`: code for the object that has the name, as an `Option<js::Value>`.
    fn find_binding(&mut self, it: &ScopedName<'_, 'a>) -> String {
        let objects = it.objects.iter();
        let objects: Vec<String> = objects.map(|it| self.expression(it).by_ref()).collect();
        format!(
            "js::find_binding(&[{}], &{})?",
            objects.join(", "),
            key(it.name)
        )
    }

    /// The value of the variable that the name is if no object has it.
    fn variable_value(&mut self, id: &IdentifierReference<'a>) -> Ex {
        match self.symbol(id) {
            Some(symbol) => self.read(symbol),
            None => self.read_global(&id.name),
        }
    }

    /// Code for what the name means. `found` makes it from `object`, and otherwise it is
    /// `variable`.
    fn either(&mut self, it: &ScopedName<'_, 'a>, found: &str, variable: &str) -> String {
        let binding = self.find_binding(it);
        format!("(match {binding} {{ Some(object) => {found}, None => {variable} }})")
    }

    fn get_binding_value(&self, object: &str, key: &str) -> String {
        let is_strict = !self.is_sloppy();
        format!("js::get_binding_value({object}, &{key}, {is_strict})?")
    }

    pub(super) fn read_scoped(&mut self, it: &ScopedName<'_, 'a>) -> Ex {
        let variable = self.variable_value(it.variable).owned();
        let found = self.get_binding_value("&object", &key(it.name));
        Ex::value(self.either(it, &found, &variable))
    }

    /// The value that `typeof` gets, which is `undefined` for a variable that doesn't exist.
    pub(super) fn typeof_scoped(&mut self, it: &ScopedName<'_, 'a>) -> Ex {
        let variable = match self.symbol(it.variable) {
            None if !matches!(it.name, "undefined" | "NaN" | "Infinity" | "arguments") => {
                format!("js::global_or_undefined(&{})?", key(it.name))
            }
            _ => self.variable_value(it.variable).owned(),
        };
        let found = self.get_binding_value("&object", &key(it.name));
        Ex::value(self.either(it, &found, &variable))
    }

    pub(super) fn delete_scoped(&mut self, it: &ScopedName<'_, 'a>) -> Ex {
        let variable = self.delete_variable(it.variable);
        let found = format!("js::sloppy::delete_property(&object, &{})?", key(it.name));
        Ex::boolean(self.either(it, &found, &variable)).simple()
    }

    /// As a `js::Callee`: the object of a `with` that has the name is `this`.
    pub(super) fn scoped_callee(&mut self, it: &ScopedName<'_, 'a>) -> String {
        let variable = self.variable_value(it.variable).owned();
        let function = self.get_binding_value("&object", &key(it.name));
        let is_with = |it: &&&Expression<'a>| !is_scope(it);
        let mut objects = it.objects.iter().filter(is_with).peekable();
        let this = if objects.peek().is_none() {
            "js::Value::Undefined".to_owned()
        } else if objects.clone().count() == it.objects.len() {
            "object".to_owned()
        } else {
            let objects: Vec<String> = objects.map(|it| self.expression(it).by_ref()).collect();
            format!("js::with_base_object(object, &[{}])", objects.join(", "))
        };
        self.either(
            it,
            &format!("js::Callee {{ function: {function}, this: {this} }}"),
            &format!("js::Callee {{ function: {variable}, this: js::Value::Undefined }}"),
        )
    }

    /// The name as what an assignment assigns.
    pub(super) fn scoped_place(&mut self, it: &ScopedName<'_, 'a>, out: &mut String) -> Place {
        let binding = self.find_binding(it);
        let found = self.temporary("found");
        let _ = write!(out, "let {found} = {binding};");
        let variable = self.named_place(it.variable);
        Place::Scoped(found, key(it.name), Box::new(variable))
    }

    /// `GetValue` of [`Place::Scoped`], where the variable's value is `variable`.
    pub(super) fn get_scoped(&self, found: &str, key: &str, variable: &Ex) -> Ex {
        let object = self.temporary("scope_object");
        let get = self.get_binding_value(&object, key);
        let variable = variable.owned();
        Ex::value(format!(
            "(match &{found} {{ Some({object}) => {get}, None => {variable} }})"
        ))
    }

    /// `PutValue` of [`Place::Scoped`], as a statement.
    pub(super) fn put_scoped(
        &mut self,
        found: &str,
        key: &str,
        variable: &Place,
        value: &Ex,
    ) -> String {
        let object = self.temporary("scope_object");
        let new = self.temporary("scope_value");
        let is_strict = !self.is_sloppy();
        let put = self.put(variable, &Ex::value(new.clone()));
        let value = value.owned();
        format!(
            "{{ let {new} = {value}; match &{found} {{ Some({object}) => {{ js::set_mutable_binding({object}, &{key}, {new}, {is_strict})?; }} None => {{ {put} }} }} }}"
        )
    }
}

/// Whether this is the object for what `eval` declares.
fn is_scope(it: &Expression<'_>) -> bool {
    matches!(it, Expression::Identifier(id) if id.name.starts_with(SCOPE))
}

fn key(name: &str) -> String {
    format!("js::key!({})", quote(name))
}

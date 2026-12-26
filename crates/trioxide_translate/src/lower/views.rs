//! Strings that a loop reads code units of. Before the loop, the generated code finds out once how
//! the string keeps them, and `text[i]`, `text.charCodeAt(i)` and `text.length` are then what they are
//! for a slice.

use std::fmt::Write as _;

use oxc_ast::ast::{
    ArrowFunctionExpression, BindingIdentifier, Class, ComputedMemberExpression, Expression,
    Function, Statement, StaticMemberExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_syntax::{scope::ScopeFlags, symbol::SymbolId};

use super::{Lowerer, Stored};
use crate::analysis::{FrameId, Storage, Type};

/// A variable for the code units of a string.
pub(super) struct View {
    symbol: SymbolId,
    frame: FrameId,
    name: String,
}

impl<'a> Lowerer<'_, 'a> {
    /// If this is a loop that reads code units of strings that stay the same, opens a block that has
    /// them at hand, and returns how many there are.
    pub(super) fn view_strings(
        &mut self,
        statement: &Statement<'a>,
        out: &mut String,
    ) -> Option<usize> {
        if !statement.is_iteration_statement() {
            return None;
        }
        let mut finder = Finder {
            scoping: &self.module.scoping,
            read: Vec::new(),
            declared: Vec::new(),
        };
        finder.visit_statement(statement);
        let mut found = Vec::new();
        for symbol in finder.read {
            let is_viewed = self
                .views
                .iter()
                .any(|it| it.symbol == symbol && it.frame == self.frame);
            let is_text = self.variable(symbol).is_some_and(|it| {
                let is_here = it.is_held() && it.frame == self.frame;
                let is_binding = matches!(it.storage, Storage::Shared | Storage::Static);
                it.ty == Type::String && (is_here || is_binding) && !it.is_checked
            });
            if is_text
                && !is_viewed
                && !finder.declared.contains(&symbol)
                && !self.module.scoping.symbol_is_mutated(symbol)
            {
                found.push(symbol);
            }
        }
        if found.is_empty() {
            return None;
        }
        out.push_str("{ ");
        for symbol in &found {
            let name = self.unique("units");
            let text = self.read(*symbol);
            // A binding gives out a copy, which has the same memory.
            let is_temporary = text.tag.is_some()
                || self
                    .variable(*symbol)
                    .is_some_and(|it| matches!(it.storage, Storage::Shared | Storage::Static));
            let text = text.operand();
            let _ = if is_temporary {
                write!(
                    out,
                    "let {name}_of = {text}; let {name} = {name}_of.units(); "
                )
            } else {
                write!(out, "let {name} = {text}.units(); ")
            };
            self.views.push(View {
                symbol: *symbol,
                frame: self.frame,
                name,
            });
        }
        Some(found.len())
    }

    /// The code units of this string, if they are at hand.
    pub(super) fn view(&self, text: &Expression<'a>) -> Option<Stored> {
        let Expression::Identifier(id) = text else {
            return None;
        };
        let symbol = self.symbol(id)?;
        let mut views = self.views.iter();
        let view = views.find(|it| it.symbol == symbol && it.frame == self.frame)?;
        Some(Stored {
            place: view.name.clone(),
            ..Stored::default()
        })
    }
}

/// Finds the variables that a loop, without the functions in it, reads code units of.
struct Finder<'s> {
    scoping: &'s Scoping,
    read: Vec<SymbolId>,
    declared: Vec<SymbolId>,
}

impl Finder<'_> {
    fn read(&mut self, text: &Expression<'_>) {
        if let Expression::Identifier(id) = text
            && let Some(reference) = id.reference_id.get()
            && let Some(symbol) = self.scoping.get_reference(reference).symbol_id()
            && !self.read.contains(&symbol)
        {
            self.read.push(symbol);
        }
    }
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.declared.extend(it.symbol_id.get());
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        self.read(&it.object);
        walk::walk_computed_member_expression(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if matches!(
            it.property.name.as_str(),
            "charCodeAt" | "charAt" | "codePointAt"
        ) {
            self.read(&it.object);
        }
        walk::walk_static_member_expression(self, it);
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _: &Class<'a>) {}
}

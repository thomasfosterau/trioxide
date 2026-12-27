//! Array and object literals that start with a copy of what nothing uses afterwards.
//!
//! `list = [...list, value]`, `this.items = [...this.items, value]` and the accumulator of
//! `reduce((all, it) => ({ ...all, [it.id]: it }), {})` copy a list or dictionary, and then drop
//! the original. Where nothing else has a reference to that, which the runtime checks, the literal
//! takes it over instead (`js::Renewed`).

use std::fmt::Write as _;

use oxc_ast::ast::{
    ArrayExpression, ArrayExpressionElement, AssignmentExpression, AssignmentTarget,
    CallExpression, Expression, IdentifierReference, ObjectExpression, ObjectPropertyKind,
    UnaryExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_syntax::{node::NodeId, operator::UnaryOperator, symbol::SymbolId};

use super::{Ex, Kind, Lowerer, structs::stored_element};
use crate::{
    analysis::{Storage, Type},
    structs::{InstanceType, Part, parts},
};

/// What a literal spreads first, if it is an array or object.
fn first_spread<'e, 'a>(literal: &'e Expression<'a>) -> Option<(NodeId, &'e Expression<'a>)> {
    match literal.without_parentheses() {
        Expression::ArrayExpression(it) => match it.elements.first()? {
            ArrayExpressionElement::SpreadElement(first) => {
                Some((it.node_id.get(), &first.argument))
            }
            _ => None,
        },
        Expression::ObjectExpression(it) => match it.properties.first()? {
            ObjectPropertyKind::SpreadProperty(first) => Some((it.node_id.get(), &first.argument)),
            _ => None,
        },
        _ => None,
    }
}

/// The expressions that a literal evaluates after what it spreads first, unless it has methods.
fn others<'e, 'a>(literal: &'e Expression<'a>) -> Option<Vec<&'e Expression<'a>>> {
    let mut all = Vec::new();
    match literal.without_parentheses() {
        Expression::ArrayExpression(it) => {
            all.extend(it.elements.iter().skip(1).filter_map(|it| match it {
                ArrayExpressionElement::SpreadElement(it) => Some(&it.argument),
                it => it.as_expression(),
            }));
        }
        Expression::ObjectExpression(it) => {
            for property in it.properties.iter().skip(1) {
                match property {
                    ObjectPropertyKind::SpreadProperty(it) => all.push(&it.argument),
                    ObjectPropertyKind::ObjectProperty(it) => {
                        all.extend(it.key.as_expression());
                        all.push(&it.value);
                    }
                    ObjectPropertyKind::MethodProperty(_) => return None,
                }
            }
        }
        _ => return None,
    }
    Some(all)
}

/// Finds uses of a variable that could do more than read its elements or properties.
struct OtherUses<'s> {
    scoping: &'s Scoping,
    symbol: SymbolId,
    is_found: bool,
}

impl OtherUses<'_> {
    fn is_it(&self, it: &Expression<'_>) -> bool {
        matches!(it, Expression::Identifier(it) if self.is_reference(it))
    }

    fn is_reference(&self, it: &IdentifierReference<'_>) -> bool {
        let reference = it.reference_id.get();
        reference.is_some_and(|it| self.scoping.get_reference(it).symbol_id() == Some(self.symbol))
    }
}

impl<'a> Visit<'a> for OtherUses<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.is_found |= self.is_reference(it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        self.is_found |= it.operator == UnaryOperator::Delete;
        walk::walk_unary_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(callee) = &it.callee
            && self.is_it(&callee.object)
        {
            let name = &*callee.property.name;
            self.is_found |= !matches!(name, "at" | "includes" | "indexOf" | "join" | "slice");
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_expression(&mut self, it: &Expression<'a>) {
        match it {
            Expression::StaticMemberExpression(it) if self.is_it(&it.object) => {}
            Expression::ComputedMemberExpression(it) if self.is_it(&it.object) => {
                self.visit_expression(&it.expression);
            }
            // They go on later, or run several times.
            Expression::AwaitExpression(_)
            | Expression::YieldExpression(_)
            | Expression::FunctionExpression(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::ClassExpression(_) => self.is_found = true,
            it => walk::walk_expression(self, it),
        }
    }
}

impl<'a> Lowerer<'_, 'a> {
    /// Remembers that a literal which a function returns may take over what it copies.
    pub(super) fn renew_returned(&mut self, literal: &Expression<'a>) {
        if let Some((node, Expression::Identifier(id))) = first_spread(literal)
            && let Some(symbol) = self.symbol(id)
            && self.is_of_function(symbol, node)
            && self.can_renew(symbol, literal)
        {
            self.renewed.push(node);
        }
    }

    /// The same for one that is assigned to what holds the original. Returns whether it may.
    pub(super) fn renew_assigned(&mut self, it: &AssignmentExpression<'a>) -> bool {
        let Some((node, from)) = first_spread(&it.right) else {
            return false;
        };
        let can_renew = match (&it.left, from) {
            (AssignmentTarget::AssignmentTargetIdentifier(id), Expression::Identifier(from)) => {
                let symbol = self.symbol(id);
                symbol.is_some_and(|symbol| {
                    self.symbol(from) == Some(symbol) && self.can_renew(symbol, &it.right)
                })
            }
            (
                AssignmentTarget::StaticMemberExpression(target),
                Expression::StaticMemberExpression(from),
            ) => {
                self.text(target.span) == self.text(from.span)
                    && self
                        .instance_field(&from.object, &from.property.name)
                        .is_some()
                    && self.is_quiet(&from.object)
                    && self.are_calm(others(&it.right))
            }
            (
                AssignmentTarget::PrivateFieldExpression(target),
                Expression::PrivateFieldExpression(from),
            ) => {
                self.text(target.span) == self.text(from.span)
                    && self.is_quiet(&from.object)
                    && self.are_calm(others(&it.right))
            }
            _ => false,
        };
        if can_renew {
            self.renewed.push(node);
        }
        can_renew
    }

    /// Whether what follows the copy of a variable in a literal can't see that there is none.
    fn can_renew(&self, symbol: SymbolId, literal: &Expression<'a>) -> bool {
        let analysis = &self.module.analysis;
        let Some(variable) = self.variable(symbol) else {
            return false;
        };
        if variable.is_checked
            || analysis.local_lists.contains(&symbol)
            || analysis.arrays.contains(&symbol)
        {
            return false;
        }
        let Some(others) = others(literal) else {
            return false;
        };
        match variable.storage {
            Storage::Local if variable.frame == self.frame => {
                let mut uses = OtherUses {
                    scoping: &self.module.scoping,
                    symbol,
                    is_found: false,
                };
                for it in others {
                    uses.visit_expression(it);
                }
                !uses.is_found
            }
            Storage::Shared | Storage::Static => self.are_calm(Some(others)),
            _ => false,
        }
    }

    fn are_calm(&self, all: Option<Vec<&Expression<'a>>>) -> bool {
        all.is_some_and(|all| all.iter().all(|it| self.is_calm(it)))
    }

    /// Whether evaluating this runs no other code of the program and changes no object.
    fn is_calm(&self, whole: &Expression<'a>) -> bool {
        match whole.without_parentheses() {
            Expression::BooleanLiteral(_) | Expression::NullLiteral(_) => true,
            Expression::ArrayExpression(it) => it
                .elements
                .iter()
                .all(|it| it.as_expression().is_some_and(|it| self.is_calm(it))),
            Expression::ObjectExpression(it) => it.properties.iter().all(|it| match it {
                ObjectPropertyKind::ObjectProperty(it) => {
                    it.key.as_expression().is_none() && self.is_calm(&it.value)
                }
                _ => false,
            }),
            Expression::TemplateLiteral(it) => it.expressions.iter().all(|it| {
                let ty = self.type_of(it).defined();
                matches!(ty, Type::String | Type::Number | Type::Boolean) && self.is_calm(it)
            }),
            Expression::UnaryExpression(it) => {
                it.operator == UnaryOperator::LogicalNot && self.is_calm(&it.argument)
            }
            Expression::ConditionalExpression(it) => [&it.test, &it.consequent, &it.alternate]
                .iter()
                .all(|it| self.is_calm(it)),
            whole => self.is_quiet(whole),
        }
    }

    /// Where the list or dictionary is that a literal may take over: code before and after one
    /// that uses it, and a reference to it.
    fn renewed_place(
        &mut self,
        node: NodeId,
        from: &Expression<'a>,
        ty: InstanceType,
    ) -> Option<super::Stored> {
        if !self.renewed.contains(&node) || self.structure(ty.of).0.is_opened {
            return None;
        }
        let original = self.expression(from);
        let is_same =
            matches!(original.ty, Type::Instance(it) if it.of == ty.of && !it.is_nullable);
        let is_lent =
            matches!(original.kind, Kind::Variable(Some(_))) && original.borrows.is_some();
        let is_variable = matches!(from, Expression::Identifier(_));
        let is_kept = matches!(original.kind, Kind::Variable(Some(_))) || original.stored.is_some();
        (is_same && !is_lent && (!is_variable || is_kept)).then(|| original.place())
    }

    /// `[...list, …]`, if it may take over the list.
    pub(super) fn renewed_list(
        &mut self,
        it: &ArrayExpression<'a>,
        ty: InstanceType,
        element: Type,
    ) -> Option<Ex> {
        let [ArrayExpressionElement::SpreadElement(first), others @ ..] = &it.elements[..] else {
            return None;
        };
        let around = self.renewed_place(it.node_id.get(), &first.argument, ty)?;
        let others: Vec<_> = others
            .iter()
            .filter_map(|it| match it {
                ArrayExpressionElement::SpreadElement(it) => Some((&it.argument, true)),
                it => it.as_expression().map(|it| (it, false)),
            })
            .collect();
        let start = self.temporary("start");
        let values = self.temporary("values");
        let new = if others.iter().any(|(_, is_spread)| *is_spread) {
            self.spread_values(others.into_iter(), element, false)
        } else {
            let stored = stored_element(element);
            let others = others
                .iter()
                .map(|(it, _)| self.expression(it).represented_as(stored));
            let others: Vec<String> = others.collect();
            format!("[{}]", others.join(", "))
        };
        let place = &around.place;
        let code = format!(
            "{{ let {start} = {}; let {values} = {new}; {} }}",
            around.wrap(&format!("{place}.renewed_list()")),
            around.wrap(&format!("{start}.with_values(&{place}, {values})?")),
        );
        Some(Ex::instance(code, ty))
    }

    /// `{ ...record, [name]: value }`, if it may take over the dictionary.
    pub(super) fn renewed_record(
        &mut self,
        it: &ObjectExpression<'a>,
        ty: InstanceType,
        stored: Type,
    ) -> Option<Ex> {
        let all = parts(it)?;
        let [Part::Spread(from), property] = all[..] else {
            return None;
        };
        if !self.renewed.contains(&it.node_id.get()) || matches!(property, Part::Spread(_)) {
            return None;
        }
        let around = self.renewed_place(it.node_id.get(), from, ty)?;
        let start = self.temporary("start");
        let name = self.temporary("value");
        let place = &around.place;
        let mut code = format!(
            "{{ let {start} = {}; ",
            around.wrap(&format!("{place}.renewed_record()"))
        );
        let (key, value) = match property {
            Part::Property(key, value) => (self.plain_key(ty, key), value),
            Part::Computed(key, value) => (self.record_place(ty, key, &[value], &mut code), value),
            Part::Spread(_) => return None,
        };
        let value = self.expression(value).represented_as(stored);
        let set = around.wrap(&format!("{start}.with_property(&{place}, {key}, {name})?"));
        let _ = write!(code, "let {name} = {value}; {set} }}}}");
        Some(Ex::instance(code, ty))
    }
}

//! Strings that the program makes only to look at, which need no memory of their own: parts of
//! others, and short ones. The variables that have them are references to a `js::StackText`.

use oxc_ast::{AstKind, ast::Expression};
use oxc_span::GetSpan;
use oxc_syntax::{
    node::NodeId,
    operator::{BinaryOperator, LogicalOperator},
    symbol::SymbolId,
};

use super::{
    Ex, Lowerer,
    writers::{codes, is_written},
};
use crate::{
    analysis::{Type, Variable},
    globals::GlobalFunction,
    structs::MapMethod,
};

/// How many calls deep to follow what is done with a parameter.
const DEEPEST: u32 = 3;

/// What an expression does with a String.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    /// Looks at it.
    Look,
    /// Can keep it.
    Keep,
}

impl Lowerer<'_, '_> {
    /// The declaration of the variable `name` that has the String `value` on the stack, if that is
    /// one that can save an allocation.
    pub(super) fn stacked(&mut self, name: &str, value: &Ex) -> Option<String> {
        if let Some(cut) = &value.cut {
            let (method, arguments) = (cut.method, &cut.arguments);
            let place = self.temporary(&format!("{name}_place"));
            let (own, text) = if cut.is_lasting {
                (String::new(), cut.text.clone())
            } else {
                let whole = self.temporary(&format!("{name}_whole"));
                (format!("let {whole} = {}; ", cut.text), format!("&{whole}"))
            };
            return Some(format!(
                "{own}let mut {place} = js::StackText::new(); let {name} = {place}.{method}({text}, {arguments});"
            ));
        }
        let parts = value.parts.as_ref().filter(|it| !is_written(it))?;
        let parts = codes(parts);
        let place = self.temporary(&format!("{name}_place"));
        Some(format!(
            "let mut {place} = js::StackText::new(); let {name} = {place}.concat(&[{parts}])?;"
        ))
    }

    /// Whether the program only looks at the String that a variable has, or mostly.
    pub(super) fn is_looked_at(&self, symbol: SymbolId, variable: Variable) -> bool {
        variable.stored() == Type::String
            && !variable.is_checked
            && self.is_private(symbol)
            && self.is_worth_it(symbol)
    }

    /// Whether a direct function of this module only looks at the String that a parameter has.
    pub(super) fn looks_only_at(&self, parameter: SymbolId) -> bool {
        self.is_only_looked_at(parameter, DEEPEST)
    }

    fn is_worth_it(&self, symbol: SymbolId) -> bool {
        let scoping = &self.module.scoping;
        let mut kept = scoping
            .get_resolved_references(symbol)
            .map(oxc_semantic::Reference::node_id)
            .filter(|node| self.use_of(*node, DEEPEST) == Use::Keep);
        let Some(first) = kept.next() else {
            return true;
        };
        // Then that makes the copy which the declaration doesn't.
        kept.next().is_none() && self.is_occasional(first, scoping.symbol_declaration(symbol))
    }

    /// Whether `node`, which is in the scope of what `declaration` declares, runs at most once for
    /// each time that does, and not always.
    fn is_occasional(&self, node: NodeId, declaration: NodeId) -> bool {
        let nodes = &self.module.nodes;
        // The declarator, the declaration, and what that is in.
        let block = nodes.parent_id(nodes.parent_id(declaration));
        let mut is_conditional = false;
        let mut inner = node;
        for outer in nodes.ancestor_ids(node) {
            if outer == block {
                break;
            }
            let span = nodes.kind(inner).span();
            match nodes.kind(outer) {
                kind if kind.is_iteration_statement() || kind.is_function_like() => return false,
                AstKind::IfStatement(it) => is_conditional |= it.test.span() != span,
                AstKind::ConditionalExpression(it) => is_conditional |= it.test.span() != span,
                AstKind::LogicalExpression(it) => is_conditional |= it.left.span() != span,
                AstKind::SwitchCase(_) => is_conditional = true,
                _ => {}
            }
            inner = outer;
        }
        is_conditional
    }

    /// What the expression around `node`, a String, does with that.
    fn use_of(&self, node: NodeId, depth: u32) -> Use {
        let (nodes, scoping) = (&self.module.nodes, &self.module.scoping);
        let analysis = &self.module.analysis;
        let is_it = |other: &Expression<'_>| other.node_id() == node;
        let looks = match nodes.parent_kind(node) {
            AstKind::StaticMemberExpression(it) => {
                it.property.name == "length"
                    || matches!(nodes.parent_kind(it.node_id.get()), AstKind::CallExpression(call)
                        if analysis.string_call(scoping, call).is_some_and(|(_, method)| method.rust != "clone"))
            }
            AstKind::ComputedMemberExpression(it) => {
                is_it(&it.object)
                    || !matches!(
                        nodes.parent_kind(it.node_id.get()),
                        AstKind::AssignmentExpression(_)
                    ) && analysis.record(&it.object).is_some()
            }
            AstKind::BinaryExpression(it) => {
                it.operator.is_equality()
                    || it.operator.is_compare()
                    || it.operator == BinaryOperator::Addition
            }
            AstKind::LogicalExpression(it) => {
                is_it(&it.left) && it.operator == LogicalOperator::And
            }
            AstKind::TemplateLiteral(_)
            | AstKind::UnaryExpression(_)
            | AstKind::IfStatement(_)
            | AstKind::SwitchStatement(_) => true,
            AstKind::ConditionalExpression(it) => is_it(&it.test),
            AstKind::CallExpression(it) => {
                let index = it.arguments.iter().position(|it| it.node_id() == node);
                if let Some((_, function)) = analysis.direct_call(it) {
                    index.is_some_and(|index| {
                        function.count() > index && {
                            let (symbol, ty) = analysis.parameter(function, index);
                            ty == Type::String && self.is_only_looked_at(symbol, depth)
                        }
                    })
                } else if let Some((_, method)) = analysis.map_call(it) {
                    matches!(method, MapMethod::Get | MapMethod::Has | MapMethod::Delete)
                } else {
                    index.is_some()
                        && (analysis.string_call(scoping, it).is_some()
                            || analysis.pattern_test(scoping, it).is_some()
                            || analysis.held_exec(scoping, it).is_some()
                            || matches!(
                                analysis.global_call(scoping, it),
                                Some(
                                    GlobalFunction::Number
                                        | GlobalFunction::ParseFloat
                                        | GlobalFunction::ParseInt
                                )
                            ))
                }
            }
            _ => false,
        };
        if looks { Use::Look } else { Use::Keep }
    }

    /// Whether a direct function only looks at the String that a parameter has.
    fn is_only_looked_at(&self, parameter: SymbolId, depth: u32) -> bool {
        let analysis = &self.module.analysis;
        let mut uses = self.module.scoping.get_resolved_references(parameter);
        depth > 0
            && analysis.by_reference.contains(&parameter)
            && self.is_private(parameter)
            && uses.all(|it| self.use_of(it.node_id(), depth - 1) == Use::Look)
    }
}

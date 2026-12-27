//! Variables that give away what they hold.
//!
//! `const node = new Node(); this.last = node;` needs no second reference to the node where
//! nothing uses the variable afterwards. Besides counting it, the collector would have to look at
//! what was counted twice and then once.

use oxc_ast::{AstKind, ast::IdentifierReference};
use oxc_syntax::{
    node::NodeId,
    operator::AssignmentOperator,
    symbol::{SymbolFlags, SymbolId},
};

use super::{Ex, Kind, Lender, Lowerer};
use crate::analysis::{Storage, Type};

impl<'a> Lowerer<'_, 'a> {
    /// Notes that a variable is declared to hold a reference to something in `value`, so that
    /// what that is part of has to stay in its own variable.
    pub(super) fn lend(&mut self, value: &Ex) {
        if let Some(Lender::Variable(symbol)) = value.lender() {
            self.lenders.insert(symbol);
        }
    }

    /// What an identifier reads, given away if nothing uses its variable afterwards.
    pub(super) fn given_away(&mut self, it: &IdentifierReference<'a>, value: Ex) -> Ex {
        let Kind::Variable(Some(symbol)) = value.kind else {
            return value;
        };
        let is_counted = matches!(value.ty, Type::Any | Type::Instance(_) | Type::Mixed(_));
        if !is_counted
            || value.borrows.is_some()
            || !self.is_last_use(symbol, value.ty, it.node_id.get())
        {
            return value;
        }
        self.empty.insert(symbol);
        Ex {
            kind: Kind::Owned,
            ..value
        }
    }

    /// Whether a node reads a variable of the function for the last time, to pass on or keep what
    /// it holds.
    fn is_last_use(&self, symbol: SymbolId, ty: Type, node: NodeId) -> bool {
        let (nodes, scoping) = (&self.module.nodes, &self.module.scoping);
        let is_kept = match nodes.parent_kind(node) {
            AstKind::AssignmentExpression(it) => {
                it.operator == AssignmentOperator::Assign && it.right.node_id() == node
            }
            AstKind::ObjectProperty(it) => it.value.node_id() == node,
            // Untyped arguments are looked at where they are.
            // Some functions only borrow what they get. Then the variable still has it, which the
            // collector has to know wherever the function waits.
            AstKind::CallExpression(it) => {
                ty != Type::Any && it.callee.node_id() != node && !self.may_wait(node)
            }
            AstKind::NewExpression(it) => it.callee.node_id() != node && !self.may_wait(node),
            AstKind::VariableDeclarator(_) | AstKind::ArrayExpression(_) => true,
            _ => false,
        };
        let is_own = self.variable(symbol).is_some_and(|it| {
            it.storage == Storage::Local && it.frame == self.frame && !it.is_checked
        });
        let flags = scoping.symbol_flags(symbol);
        if !is_kept
            || !is_own
            || !flags.intersects(SymbolFlags::BlockScopedVariable)
            || self.is_slot(symbol)
            || self.lenders.contains(&symbol)
            || self.module.analysis.on_stack.parameters.contains(&symbol)
            || !self.is_of_function(symbol, node)
        {
            return false;
        }
        // What a loop runs again could use it again, unless that declares it.
        let scope = scoping.get_node_id(scoping.symbol_scope_id(symbol));
        let mut statement = None;
        for around in nodes.ancestor_ids(node) {
            let kind = nodes.kind(around);
            if statement.is_none() && (kind.is_statement() || kind.is_declaration()) {
                statement = Some(around);
            }
            if matches!(kind, AstKind::ForStatement(_)) {
                return false;
            }
            if around == scope {
                break;
            }
            if matches!(
                kind,
                AstKind::ForInStatement(_)
                    | AstKind::ForOfStatement(_)
                    | AstKind::WhileStatement(_)
                    | AstKind::DoWhileStatement(_)
            ) {
                return false;
            }
        }
        let Some(statement) = statement else {
            return false;
        };
        scoping.get_resolved_references(symbol).all(|other| {
            let other = other.node_id();
            other == node
                || self.is_of_function(symbol, other)
                    && (other < node && !nodes.ancestor_ids(other).any(|it| it == statement)
                        || self.is_instead(node, other))
        })
    }

    /// Whether the function that a node is in is async or a generator.
    fn may_wait(&self, node: NodeId) -> bool {
        let mut around = self.module.nodes.ancestor_kinds(node);
        around
            .find_map(|it| match it {
                AstKind::Function(it) => Some(it.r#async || it.generator),
                AstKind::ArrowFunctionExpression(it) => Some(it.r#async),
                _ => None,
            })
            .unwrap_or(true)
    }

    /// Whether `other`, which comes after `node`, only runs if that doesn't: it is in the `else` of
    /// an `if` that has `node`.
    fn is_instead(&self, node: NodeId, other: NodeId) -> bool {
        let nodes = &self.module.nodes;
        let is_in = |it: NodeId, part: NodeId| {
            it == part || nodes.ancestor_ids(it).any(|around| around == part)
        };
        other > node
            && nodes
                .ancestor_ids(node)
                .any(|around| match nodes.kind(around) {
                    AstKind::IfStatement(it) => {
                        is_in(node, it.consequent.node_id())
                            && it
                                .alternate
                                .as_ref()
                                .is_some_and(|it| is_in(other, it.node_id()))
                    }
                    _ => false,
                })
    }
}

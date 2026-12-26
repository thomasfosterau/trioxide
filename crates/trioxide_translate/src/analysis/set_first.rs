//! Variables without a first value that nothing reads before they get one, like
//!
//! ```js
//! let size;
//! if (isLarge) size = 9;
//! else size = 1;
//! ```
//!
//! They are never seen to be `undefined`. The pass that inlines functions makes such variables of
//! their parameters.

use oxc_ast::{
    AstKind,
    ast::{AssignmentTarget, Expression, Statement},
};
use oxc_semantic::{AstNodes, Scoping};
use oxc_syntax::{node::NodeId, operator::AssignmentOperator, symbol::SymbolId};

/// Whether everything that reads a variable comes after an assignment to it that always runs
/// before.
pub(super) fn is_set_first(symbol: SymbolId, scoping: &Scoping, nodes: &AstNodes<'_>) -> bool {
    let assigned = Assigned { symbol, scoping };
    scoping
        .get_resolved_references(symbol)
        .filter(|reference| reference.is_read())
        .all(|reference| assigned.comes_before(reference.node_id(), nodes))
}

struct Assigned<'s> {
    symbol: SymbolId,
    scoping: &'s Scoping,
}

impl Assigned<'_> {
    /// Whether an assignment always runs before the expression `node` does.
    fn comes_before(&self, node: NodeId, nodes: &AstNodes<'_>) -> bool {
        let mut child = node;
        for (id, parent) in nodes.ancestors_enumerated(node) {
            let kind = parent.kind();
            let is_after = match kind {
                AstKind::SequenceExpression(it) => {
                    let before = it.expressions.iter();
                    before
                        .take_while(|it| it.node_id() != child)
                        .any(|it| self.is_in(it))
                }
                AstKind::BlockStatement(it) => self.is_in_one_before(&it.body, child),
                AstKind::FunctionBody(it) => self.is_in_one_before(&it.statements, child),
                AstKind::Program(it) => self.is_in_one_before(&it.body, child),
                _ => false,
            };
            if is_after {
                return true;
            }
            if matches!(
                kind,
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) | AstKind::Class(_)
            ) {
                return false;
            }
            child = id;
        }
        false
    }

    fn is_in_one_before(&self, statements: &[Statement<'_>], child: NodeId) -> bool {
        statements
            .iter()
            .take_while(|it| it.node_id() != child)
            .any(|it| self.always_runs(it))
    }

    /// Whether an assignment has run once a statement ends as usual.
    fn always_runs(&self, statement: &Statement<'_>) -> bool {
        match statement {
            Statement::ExpressionStatement(it) => self.is_in(&it.expression),
            Statement::BlockStatement(it) => it.body.iter().any(|it| self.always_runs(it)),
            Statement::IfStatement(it) => it.alternate.as_ref().is_some_and(|alternate| {
                self.always_runs(&it.consequent) && self.always_runs(alternate)
            }),
            Statement::ReturnStatement(_)
            | Statement::ThrowStatement(_)
            | Statement::BreakStatement(_)
            | Statement::ContinueStatement(_) => true,
            _ => false,
        }
    }

    /// Whether an expression is an assignment, or several of which one is.
    fn is_in(&self, expression: &Expression<'_>) -> bool {
        match expression {
            Expression::ParenthesizedExpression(it) => self.is_in(&it.expression),
            Expression::SequenceExpression(it) => it.expressions.iter().any(|it| self.is_in(it)),
            Expression::AssignmentExpression(it) => {
                it.operator == AssignmentOperator::Assign
                    && matches!(&it.left, AssignmentTarget::AssignmentTargetIdentifier(id)
                    if id.reference_id.get().is_some_and(|it| {
                        self.scoping.get_reference(it).symbol_id() == Some(self.symbol)
                    }))
            }
            _ => false,
        }
    }
}

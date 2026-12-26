//! Finds where `text[i]` and `text.charCodeAt(i)` read inside the string if `i` isn't negative,
//! because the program compared `i` with the string's `length` and hasn't changed it since.

use oxc_ast::ast::{
    ArrowFunctionExpression, CallExpression, Class, ComputedMemberExpression,
    ConditionalExpression, DoWhileStatement, Expression, ForInStatement, ForOfStatement,
    ForStatement, Function, IfStatement, LabeledStatement, LogicalExpression, Program,
    SimpleAssignmentTarget, Statement, SwitchStatement, TryStatement, UpdateExpression,
    WhileStatement,
};
use oxc_ast::{AstKind, ast::IdentifierReference};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{AstNodes, Scoping};
use oxc_syntax::{
    node::NodeId,
    operator::{BinaryOperator, LogicalOperator, UnaryOperator},
    scope::{ScopeFlags, ScopeId},
    symbol::SymbolId,
};
use rustc_hash::FxHashSet;

/// The member expressions and calls that read inside a string that way, and the `i++`s and `i--`s of
/// an `i` that is less than the length of a string or list.
pub fn find(program: &Program<'_>, scoping: &Scoping, nodes: &AstNodes<'_>) -> FxHashSet<NodeId> {
    let mut finder = Finder {
        scoping,
        nodes,
        checked: Vec::new(),
        inside: FxHashSet::default(),
    };
    finder.visit_program(program);
    finder.inside
}

/// An index and the string, or list, whose length it is below.
type Checked = (SymbolId, SymbolId);

struct Finder<'s, 'a> {
    scoping: &'s Scoping,
    nodes: &'s AstNodes<'a>,
    /// What holds where the visit is.
    checked: Vec<Checked>,
    inside: FxHashSet<NodeId>,
}

impl Finder<'_, '_> {
    fn symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference = self.scoping.get_reference(id.reference_id.get()?);
        reference.symbol_id()
    }

    /// The variable that this reads, if nothing ever changes it.
    fn constant(&self, it: &Expression<'_>) -> Option<SymbolId> {
        let Expression::Identifier(id) = it.get_inner_expression() else {
            return None;
        };
        self.symbol(id)
            .filter(|symbol| !self.scoping.symbol_is_mutated(*symbol))
    }

    /// Whether only the function that a variable is read in changes it, so that nothing does during
    /// a call or an `await`.
    fn is_only_changed_here(&self, symbol: SymbolId, read: &IdentifierReference<'_>) -> bool {
        let Some(read) = read.reference_id.get() else {
            return false;
        };
        let home = self.function_of(self.scoping.get_reference(read).scope_id());
        self.scoping
            .get_resolved_references(symbol)
            .filter(|reference| reference.is_write())
            .all(|reference| self.function_of(reference.scope_id()) == home)
    }

    /// The scope of the function, or of the module, that a scope is in.
    fn function_of(&self, scope: ScopeId) -> Option<ScopeId> {
        self.scoping
            .scope_ancestors(scope)
            .find(|scope| self.scoping.scope_flags(*scope).is_var())
    }

    /// The variable whose length this is.
    fn length_of(&self, it: &Expression<'_>) -> Option<SymbolId> {
        let it = it.get_inner_expression();
        if let Expression::StaticMemberExpression(it) = it {
            return (it.property.name == "length" && !it.optional)
                .then(|| self.constant(&it.object))
                .flatten();
        }
        let declaration = self.scoping.symbol_declaration(self.constant(it)?);
        match self.nodes.kind(declaration) {
            AstKind::VariableDeclarator(it) if it.id.is_binding_identifier() => {
                let init = it.init.as_ref()?.get_inner_expression();
                matches!(init, Expression::StaticMemberExpression(_))
                    .then(|| self.length_of(init))
                    .flatten()
            }
            _ => None,
        }
    }

    /// What holds if `test` is `outcome`.
    fn implied(&self, test: &Expression<'_>, outcome: bool, found: &mut Vec<Checked>) {
        match test.get_inner_expression() {
            Expression::UnaryExpression(it) if it.operator == UnaryOperator::LogicalNot => {
                self.implied(&it.argument, !outcome, found);
            }
            Expression::LogicalExpression(it) => {
                let is_all = match it.operator {
                    LogicalOperator::And => outcome,
                    LogicalOperator::Or => !outcome,
                    LogicalOperator::Coalesce => false,
                };
                if is_all {
                    self.implied(&it.left, outcome, found);
                    self.implied(&it.right, outcome, found);
                }
            }
            Expression::BinaryExpression(it) => {
                let (index, length) = match (it.operator, outcome) {
                    (BinaryOperator::LessThan, true)
                    | (BinaryOperator::GreaterEqualThan, false) => (&it.left, &it.right),
                    (BinaryOperator::GreaterThan, true)
                    | (BinaryOperator::LessEqualThan, false) => (&it.right, &it.left),
                    _ => return,
                };
                if let Expression::Identifier(id) = index.get_inner_expression()
                    && let (Some(index), Some(text)) = (self.symbol(id), self.length_of(length))
                    && self.is_only_changed_here(index, id)
                {
                    found.push((index, text));
                }
            }
            _ => {}
        }
    }

    /// Adds what holds after `test` was `outcome`.
    fn assume(&mut self, test: &Expression<'_>, outcome: bool) {
        let mut found = Vec::new();
        self.implied(test, outcome, &mut found);
        if !found.is_empty() {
            let written = self.written(|it| it.visit_expression(test));
            found.retain(|(index, _)| !written.contains(index));
            self.checked.extend(found);
        }
    }

    /// The variables that some code changes.
    fn written(&self, visit: impl FnOnce(&mut Writes<'_>)) -> FxHashSet<SymbolId> {
        let mut writes = Writes {
            scoping: self.scoping,
            written: FxHashSet::default(),
        };
        visit(&mut writes);
        writes.written
    }

    fn forget(&mut self, written: &FxHashSet<SymbolId>) {
        self.checked.retain(|(index, _)| !written.contains(index));
    }

    /// Visits code that may run any number of times or only in part, so that nothing holds in it or
    /// after it that it changes.
    fn anywhere(&mut self, written: &FxHashSet<SymbolId>, visit: impl FnOnce(&mut Self)) {
        self.forget(written);
        let before = self.checked.clone();
        visit(self);
        self.checked = before;
    }

    /// Visits code that runs after `test` was `outcome`, and returns what holds after it.
    fn branch(
        &mut self,
        test: &Expression<'_>,
        outcome: bool,
        visit: impl FnOnce(&mut Self),
    ) -> Vec<Checked> {
        let before = self.checked.clone();
        self.assume(test, outcome);
        visit(self);
        std::mem::replace(&mut self.checked, before)
    }

    fn join(&mut self, one: &[Checked], other: &[Checked]) {
        self.checked = one
            .iter()
            .filter(|it| other.contains(it))
            .copied()
            .collect();
    }

    fn function(&mut self, visit: impl FnOnce(&mut Self)) {
        let before = std::mem::take(&mut self.checked);
        visit(self);
        self.checked = before;
    }

    fn note(&mut self, node: NodeId, text: &Expression<'_>, index: &Expression<'_>) {
        let index = match index.get_inner_expression() {
            Expression::Identifier(id) => self.symbol(id),
            Expression::UpdateExpression(it) if !it.prefix => match &it.argument {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => self.symbol(id),
                _ => None,
            },
            _ => None,
        };
        if let (Some(index), Some(text)) = (index, self.constant(text))
            && self.checked.contains(&(index, text))
        {
            self.inside.insert(node);
        }
    }
}

/// Whether nothing after this statement runs once it did.
pub fn leaves(it: &Statement<'_>) -> bool {
    match it {
        Statement::ReturnStatement(_)
        | Statement::ThrowStatement(_)
        | Statement::BreakStatement(_)
        | Statement::ContinueStatement(_) => true,
        Statement::BlockStatement(it) => it.body.last().is_some_and(leaves),
        Statement::IfStatement(it) => {
            leaves(&it.consequent) && it.alternate.as_ref().is_some_and(leaves)
        }
        _ => false,
    }
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        self.visit_expression(&it.object);
        self.note(it.node_id.get(), &it.object, &it.expression);
        self.visit_expression(&it.expression);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(member) = &it.callee
            && member.property.name == "charCodeAt"
            && let [index] = &it.arguments[..]
            && let Some(index) = index.as_expression()
        {
            self.note(it.node_id.get(), &member.object, index);
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_update_expression(&mut self, it: &UpdateExpression<'a>) {
        walk::walk_update_expression(self, it);
        let written = self.written(|writes| writes.visit_update_expression(it));
        if self
            .checked
            .iter()
            .any(|(index, _)| written.contains(index))
        {
            self.inside.insert(it.node_id.get());
        }
        self.forget(&written);
    }

    fn visit_assignment_expression(&mut self, it: &oxc_ast::ast::AssignmentExpression<'a>) {
        walk::walk_assignment_expression(self, it);
        let written = self.written(|writes| writes.visit_assignment_expression(it));
        self.forget(&written);
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        self.visit_expression(&it.left);
        let before = self.checked.clone();
        match it.operator {
            LogicalOperator::And => self.assume(&it.left, true),
            LogicalOperator::Or => self.assume(&it.left, false),
            LogicalOperator::Coalesce => {}
        }
        self.visit_expression(&it.right);
        let after = std::mem::take(&mut self.checked);
        self.join(&before, &after);
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        self.visit_expression(&it.test);
        let one = self.branch(&it.test, true, |this| this.visit_expression(&it.consequent));
        let other = self.branch(&it.test, false, |this| this.visit_expression(&it.alternate));
        self.join(&one, &other);
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.visit_expression(&it.test);
        let one = self.branch(&it.test, true, |this| this.visit_statement(&it.consequent));
        let other = self.branch(&it.test, false, |this| {
            if let Some(it) = &it.alternate {
                this.visit_statement(it);
            }
        });
        if leaves(&it.consequent) {
            self.checked = other;
        } else if it.alternate.as_ref().is_some_and(leaves) {
            self.checked = one;
        } else {
            self.join(&one, &other);
        }
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        let written = self.written(|writes| writes.visit_while_statement(it));
        self.anywhere(&written, |this| {
            this.visit_expression(&it.test);
            this.assume(&it.test, true);
            this.visit_statement(&it.body);
        });
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        if let Some(init) = &it.init {
            self.visit_for_statement_init(init);
        }
        let written = self.written(|writes| writes.visit_for_statement(it));
        self.anywhere(&written, |this| {
            let before = this.checked.clone();
            if let Some(test) = &it.test {
                this.visit_expression(test);
                this.assume(test, true);
            }
            this.visit_statement(&it.body);
            this.checked = before;
            if let Some(test) = &it.test {
                // `continue` can skip the end of the body, but not the test.
                let changed = this.written(|writes| writes.visit_statement(&it.body));
                this.assume(test, true);
                this.forget(&changed);
            }
            if let Some(update) = &it.update {
                this.visit_expression(update);
            }
        });
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        let written = self.written(|writes| writes.visit_do_while_statement(it));
        self.anywhere(&written, |this| {
            let before = this.checked.clone();
            this.visit_statement(&it.body);
            this.checked = before;
            this.visit_expression(&it.test);
        });
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        let written = self.written(|writes| writes.visit_for_in_statement(it));
        self.anywhere(&written, |this| walk::walk_for_in_statement(this, it));
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        let written = self.written(|writes| writes.visit_for_of_statement(it));
        self.anywhere(&written, |this| walk::walk_for_of_statement(this, it));
    }

    fn visit_labeled_statement(&mut self, it: &LabeledStatement<'a>) {
        let written = self.written(|writes| writes.visit_labeled_statement(it));
        let after = self.checked.clone();
        walk::walk_labeled_statement(self, it);
        self.checked = after;
        self.forget(&written);
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        let written = self.written(|writes| writes.visit_switch_statement(it));
        self.anywhere(&written, |this| {
            this.visit_expression(&it.discriminant);
            let before = this.checked.clone();
            for case in &it.cases {
                this.checked.clone_from(&before);
                this.visit_switch_case(case);
            }
        });
    }

    fn visit_try_statement(&mut self, it: &TryStatement<'a>) {
        let written = self.written(|writes| writes.visit_try_statement(it));
        self.anywhere(&written, |this| {
            let before = this.checked.clone();
            this.visit_block_statement(&it.block);
            if let Some(handler) = &it.handler {
                this.checked.clone_from(&before);
                this.visit_catch_clause(handler);
            }
            if let Some(finalizer) = &it.finalizer {
                this.checked = before;
                this.visit_block_statement(finalizer);
            }
        });
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.function(|this| walk::walk_function(this, it, flags));
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.function(|this| walk::walk_arrow_function_expression(this, it));
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        self.function(|this| walk::walk_class(this, it));
    }
}

/// Finds the variables that code changes, in functions too.
struct Writes<'s> {
    scoping: &'s Scoping,
    written: FxHashSet<SymbolId>,
}

impl<'a> Visit<'a> for Writes<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(reference) = it.reference_id.get() {
            let reference = self.scoping.get_reference(reference);
            if reference.is_write() {
                self.written.extend(reference.symbol_id());
            }
        }
    }
}

//! Strict functions that end by calling themselves, as loops.
//!
//! ECMA-262 (§15.10) has such a call replace the one that makes it, so
//! `function f(n) { if (n === 0) return 1; return f(n - 1); }` becomes
//! `function f(n) { .tail: while (true) { if (n === 0) return 1; n = n - 1; continue .tail; } }`.
//! Calls of other functions still use the stack.

use oxc_allocator::{Allocator, ArenaVec, TakeIn as _};
use oxc_ast::{
    ast::{
        Argument, ArrowFunctionExpression, AssignmentExpression, AssignmentOperator,
        AssignmentTarget, BinaryOperator, BindingIdentifier, BindingPattern, CallExpression, Class,
        Expression, Function, IdentifierReference, LabelIdentifier, LogicalOperator, NewTarget,
        Program, Statement, Super, TaggedTemplateExpression, ThisExpression, VariableDeclaration,
        VariableDeclarationKind, VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::Scoping;
use oxc_span::{GetSpan as _, SPAN, Span};
use oxc_str::Ident;
use oxc_syntax::{scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::FxHashMap;

use crate::bounds::leaves;

const EVAL: &str = "eval";
const LABEL: &str = ".tail";
const CALLEE: &str = ".callee";
const LEFT: &str = ".left";

/// Whether a statement is a function's whole code as such a loop, which only `return` and `throw`
/// leave.
pub fn is_loop(it: &Statement<'_>) -> bool {
    matches!(it, Statement::LabeledStatement(it) if it.label.name == LABEL)
}

/// Turns them into loops. Says whether there were any.
pub fn lower<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    scoping: &Scoping,
    replaces_eval: bool,
) -> bool {
    let mut aliases = Aliases {
        scoping,
        found: FxHashMap::default(),
    };
    aliases.visit_program(program);
    let mut lowering = Lowering {
        ast: AstBuilder::from_program(allocator, program),
        scoping,
        aliases: aliases.found,
        replaces_eval,
        current: None,
        has_changed: false,
    };
    lowering.visit_program(program);
    lowering.has_changed
}

fn symbol_of(scoping: &Scoping, id: &IdentifierReference<'_>) -> Option<SymbolId> {
    scoping.get_reference(id.reference_id.get()?).symbol_id()
}

/// What seems to be another function: variables that start as one, and functions that only
/// return one.
struct Aliases<'s> {
    scoping: &'s Scoping,
    found: FxHashMap<SymbolId, SymbolId>,
}

impl<'a> Visit<'a> for Aliases<'_> {
    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.id
            && let Some(own) = id.symbol_id.get()
            && let Some(Expression::Identifier(value)) = &it.init
            && let Some(symbol) = symbol_of(self.scoping, value)
        {
            self.found.insert(own, symbol);
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if let Some(own) = it.id.as_ref().and_then(|id| id.symbol_id.get())
            && let Some(body) = &it.body
            && let [Statement::ReturnStatement(only)] = &body.statements[..]
            && let Some(Expression::Identifier(value)) = &only.argument
            && let Some(symbol) = symbol_of(self.scoping, value)
        {
            self.found.insert(own, symbol);
        }
        walk::walk_function(self, it, flags);
    }
}

/// What the code of a function has.
#[derive(Default)]
struct Finder<'a> {
    /// Something that a call gives anew, but which a loop doesn't.
    has_own: bool,
    has_functions: bool,
    variables: Vec<Ident<'a>>,
}

impl<'a> Visit<'a> for Finder<'a> {
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {
        self.has_functions = true;
    }

    fn visit_class(&mut self, _: &Class<'a>) {
        // Its names and heritage can use `this`.
        self.has_own = true;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.has_functions = true;
        let variables = self.variables.len();
        walk::walk_arrow_function_expression(self, it);
        self.variables.truncate(variables);
    }

    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.has_own = true;
    }

    fn visit_super(&mut self, _: &Super) {
        self.has_own = true;
    }

    fn visit_new_target(&mut self, _: &NewTarget) {
        self.has_own = true;
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.has_own |= it.name == "arguments";
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        self.has_own |= it.kind.is_using();
        if it.kind.is_var() {
            for declarator in &it.declarations {
                let ids = declarator.id.get_binding_identifiers();
                self.variables.extend(ids.iter().map(|id| id.name));
            }
        }
        walk::walk_variable_declaration(self, it);
    }
}

/// How the function around a tail call starts again.
#[derive(Clone)]
struct Current<'a> {
    symbol: SymbolId,
    name: Ident<'a>,
    parameters: Vec<Ident<'a>>,
    has_changed: bool,
}

struct Lowering<'s, 'a> {
    ast: AstBuilder<'a>,
    scoping: &'s Scoping,
    aliases: FxHashMap<SymbolId, SymbolId>,
    /// Whether `eval` may be a function of the program.
    replaces_eval: bool,
    current: Option<Current<'a>>,
    has_changed: bool,
}

/// How a tail call may be of the function it is in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Callee {
    Own,
    /// Only running the program tells.
    Maybe,
    Other,
}

impl<'a> Lowering<'_, 'a> {
    fn callee(&self, callee: &Expression<'a>) -> Callee {
        let Some(current) = &self.current else {
            return Callee::Other;
        };
        let alias_of = |id: &IdentifierReference<'a>| {
            let symbol = symbol_of(self.scoping, id)?;
            self.aliases.get(&symbol)
        };
        let alias = match callee {
            Expression::Identifier(id) => {
                let symbol = symbol_of(self.scoping, id);
                if symbol == Some(current.symbol) {
                    return Callee::Own;
                }
                if symbol.is_none() && self.replaces_eval && id.name == EVAL {
                    return Callee::Maybe;
                }
                alias_of(id)
            }
            Expression::CallExpression(it) => match &it.callee {
                Expression::Identifier(id) if it.arguments.is_empty() => alias_of(id),
                _ => None,
            },
            _ => None,
        };
        if alias == Some(&current.symbol) {
            Callee::Maybe
        } else {
            Callee::Other
        }
    }

    fn call(&self, it: &CallExpression<'a>) -> Callee {
        if it.optional || it.arguments.iter().any(Argument::is_spread) {
            return Callee::Other;
        }
        self.callee(&it.callee)
    }

    /// Whether a template could be the arguments of the function: its first parameter isn't used.
    fn template(&self, it: &TaggedTemplateExpression<'a>) -> Callee {
        let first = self.current.as_ref().and_then(|it| it.parameters.first());
        if first.is_some_and(|first| !first.starts_with('.')) {
            return Callee::Other;
        }
        self.callee(&it.tag)
    }

    /// Whether the value of an expression can be that of a call of the function.
    fn has_call(&self, it: &Expression<'a>) -> bool {
        match it {
            Expression::CallExpression(it) => self.call(it) != Callee::Other,
            Expression::TaggedTemplateExpression(it) => self.template(it) != Callee::Other,
            Expression::ConditionalExpression(it) => {
                self.has_call(&it.consequent) || self.has_call(&it.alternate)
            }
            Expression::LogicalExpression(it) => self.has_call(&it.right),
            Expression::SequenceExpression(it) => {
                it.expressions.last().is_some_and(|it| self.has_call(it))
            }
            Expression::ParenthesizedExpression(it) => self.has_call(&it.expression),
            Expression::TSAsExpression(it) => self.has_call(&it.expression),
            Expression::TSNonNullExpression(it) => self.has_call(&it.expression),
            Expression::TSSatisfiesExpression(it) => self.has_call(&it.expression),
            _ => false,
        }
    }

    fn constant(&self, name: &str, value: Expression<'a>) -> Statement<'a> {
        let ast = &self.ast;
        let id = BindingPattern::new_binding_identifier(SPAN, Ident::from_str_in(name, ast), ast);
        let declarator = VariableDeclarator::new(SPAN, id, None, Some(value), false, ast);
        let kind = VariableDeclarationKind::Const;
        Statement::new_variable_declaration(SPAN, kind, [declarator], false, ast)
    }

    fn name(&self, name: &str) -> Expression<'a> {
        let ast = &self.ast;
        Expression::new_identifier(SPAN, Ident::from_str_in(name, ast), ast)
    }

    fn block(&self, statements: Vec<Statement<'a>>) -> Statement<'a> {
        Statement::new_block_statement(
            SPAN,
            ArenaVec::from_iter_in(statements, &self.ast),
            &self.ast,
        )
    }

    fn assign(&self, name: Ident<'a>, value: Expression<'a>) -> Statement<'a> {
        let ast = &self.ast;
        let target = AssignmentTarget::new_assignment_target_identifier(SPAN, name, ast);
        let operator = AssignmentOperator::Assign;
        let assignment = Expression::new_assignment_expression(SPAN, operator, target, value, ast);
        Statement::new_expression_statement(SPAN, assignment, ast)
    }

    fn undefined(&self) -> Expression<'a> {
        let ast = &self.ast;
        let zero = Expression::new_numeric_literal(SPAN, 0.0, None, ast);
        Expression::new_unary_expression(SPAN, oxc_ast::ast::UnaryOperator::Void, zero, ast)
    }

    /// Starts the function again with these arguments.
    fn restart(&mut self, mut values: Vec<Expression<'a>>, out: &mut Vec<Statement<'a>>) {
        let Some(current) = &mut self.current else {
            return;
        };
        current.has_changed = true;
        let parameters = current.parameters.clone();
        while values.len() < parameters.len() {
            values.push(self.undefined());
        }
        let mut pairs: Vec<_> = values.into_iter().enumerate().collect();
        // `f(a, b)` leaves an `a` that is its first parameter as it is.
        pairs.retain(|(index, value)| {
            !matches!(value, Expression::Identifier(id) if parameters.get(*index) == Some(&id.name))
        });
        match <[_; 1]>::try_from(pairs) {
            Ok([(index, value)]) if index < parameters.len() => {
                out.push(self.assign(parameters[index], value));
            }
            Ok([(index, value)]) => out.push(self.constant(&argument(index), value)),
            Err(pairs) => {
                let mut assignments = Vec::new();
                for (index, value) in pairs {
                    let name = argument(index);
                    out.push(self.constant(&name, value));
                    if let Some(parameter) = parameters.get(index) {
                        assignments.push(self.assign(*parameter, self.name(&name)));
                    }
                }
                out.append(&mut assignments);
            }
        }
        let label = LabelIdentifier::new(SPAN, Ident::from(LABEL), &self.ast);
        out.push(Statement::new_continue_statement(
            SPAN,
            Some(label),
            &self.ast,
        ));
    }

    /// Restarts the function if it is what `callee` gives, or returns what that does. `call` makes
    /// the call with the variables that hold the arguments.
    fn restart_if_own(
        &mut self,
        callee: Expression<'a>,
        values: Vec<Expression<'a>>,
        call: impl FnOnce(&Self, Expression<'a>, Vec<Expression<'a>>) -> Expression<'a>,
        out: &mut Vec<Statement<'a>>,
    ) {
        let Some(own) = self.current.as_ref().map(|it| it.name) else {
            return;
        };
        out.push(self.constant(CALLEE, callee));
        let mut names = Vec::new();
        for (index, value) in values.into_iter().enumerate() {
            let name = format!(".given{index}");
            out.push(self.constant(&name, value));
            names.push(name);
        }
        let read = |this: &Self| names.iter().map(|it| this.name(it)).collect::<Vec<_>>();
        let mut restart = Vec::new();
        let given = read(self);
        self.restart(given, &mut restart);
        let test = Expression::new_binary_expression(
            SPAN,
            self.name(CALLEE),
            BinaryOperator::StrictEquality,
            self.name(&own),
            &self.ast,
        );
        let restart = self.block(restart);
        out.push(Statement::new_if_statement(
            SPAN, test, restart, None, &self.ast,
        ));
        let value = call(self, self.name(CALLEE), read(self));
        out.push(Statement::new_return_statement(
            SPAN,
            Some(value),
            &self.ast,
        ));
    }

    /// `return it;`.
    fn returned(&mut self, span: Span, it: Expression<'a>, out: &mut Vec<Statement<'a>>) {
        if !self.has_call(&it) {
            out.push(Statement::new_return_statement(span, Some(it), &self.ast));
            return;
        }
        match it {
            Expression::CallExpression(it) => {
                let is_own = self.call(&it) == Callee::Own;
                let is_eval = matches!(&it.callee, Expression::Identifier(id) if id.name == EVAL);
                let it = it.unbox();
                let arguments = it.arguments.into_iter();
                let values: Vec<_> = arguments.filter_map(|it| it.try_into().ok()).collect();
                if is_own {
                    self.restart(values, out);
                    return;
                }
                let call = |this: &Self, callee, values: Vec<Expression<'a>>| {
                    let values = values.into_iter().map(Argument::from);
                    let values = ArenaVec::from_iter_in(values, &this.ast);
                    // Only with this name it is a direct `eval`.
                    let callee = if is_eval { this.name(EVAL) } else { callee };
                    Expression::new_call_expression(it.span, callee, None, values, false, &this.ast)
                };
                self.restart_if_own(it.callee, values, call, out);
            }
            Expression::TaggedTemplateExpression(it) => {
                let is_own = self.template(&it) == Callee::Own;
                let mut it = it.unbox();
                let own = it.quasi.expressions.take_in(&self.ast);
                if is_own {
                    let values = std::iter::once(self.undefined()).chain(own).collect();
                    self.restart(values, out);
                    return;
                }
                // The first is the template, which isn't used.
                let values = std::iter::once(self.undefined()).chain(own).collect();
                let call = |this: &Self, tag, values: Vec<Expression<'a>>| {
                    let mut quasi = it.quasi;
                    quasi.expressions =
                        ArenaVec::from_iter_in(values.into_iter().skip(1), &this.ast);
                    Expression::new_tagged_template_expression(it.span, tag, None, quasi, &this.ast)
                };
                self.restart_if_own(it.tag, values, call, out);
            }
            Expression::ConditionalExpression(it) => {
                let it = it.unbox();
                let mut consequent = Vec::new();
                self.returned(span, it.consequent, &mut consequent);
                let mut alternate = Vec::new();
                self.returned(span, it.alternate, &mut alternate);
                let consequent = self.block(consequent);
                out.push(Statement::new_if_statement(
                    span, it.test, consequent, None, &self.ast,
                ));
                out.push(self.block(alternate));
            }
            Expression::LogicalExpression(it) => {
                let it = it.unbox();
                let ast = &self.ast;
                out.push(self.constant(LEFT, it.left));
                let left = self.name(LEFT);
                let is_result = match it.operator {
                    LogicalOperator::Or => left,
                    LogicalOperator::And => Expression::new_unary_expression(
                        SPAN,
                        oxc_ast::ast::UnaryOperator::LogicalNot,
                        left,
                        ast,
                    ),
                    LogicalOperator::Coalesce => Expression::new_binary_expression(
                        SPAN,
                        left,
                        BinaryOperator::Inequality,
                        Expression::new_null_literal(SPAN, ast),
                        ast,
                    ),
                };
                let result = Statement::new_return_statement(span, Some(self.name(LEFT)), ast);
                out.push(Statement::new_if_statement(
                    SPAN, is_result, result, None, ast,
                ));
                let mut right = Vec::new();
                self.returned(span, it.right, &mut right);
                out.push(self.block(right));
            }
            Expression::SequenceExpression(it) => {
                let mut expressions = it.unbox().expressions;
                let last = expressions.pop();
                for it in expressions {
                    out.push(Statement::new_expression_statement(
                        it.span(),
                        it,
                        &self.ast,
                    ));
                }
                if let Some(last) = last {
                    self.returned(span, last, out);
                }
            }
            Expression::ParenthesizedExpression(it) => {
                self.returned(span, it.unbox().expression, out);
            }
            Expression::TSAsExpression(it) => self.returned(span, it.unbox().expression, out),
            Expression::TSNonNullExpression(it) => self.returned(span, it.unbox().expression, out),
            Expression::TSSatisfiesExpression(it) => {
                self.returned(span, it.unbox().expression, out);
            }
            other => out.push(Statement::new_return_statement(
                span,
                Some(other),
                &self.ast,
            )),
        }
    }

    /// Changes the tail calls of a statement.
    fn statement(&mut self, it: &mut Statement<'a>) {
        match it {
            Statement::ReturnStatement(only) => {
                let span = only.span;
                if let Some(value) = &mut only.argument
                    && self.has_call(value)
                {
                    let value = value.take_in(&self.ast);
                    let mut out = Vec::new();
                    self.returned(span, value, &mut out);
                    *it = self.block(out);
                }
            }
            Statement::BlockStatement(it) => self.statements(&mut it.body),
            Statement::IfStatement(it) => {
                self.statement(&mut it.consequent);
                if let Some(alternate) = &mut it.alternate {
                    self.statement(alternate);
                }
            }
            Statement::WhileStatement(it) => self.statement(&mut it.body),
            Statement::DoWhileStatement(it) => self.statement(&mut it.body),
            Statement::ForStatement(it) => self.statement(&mut it.body),
            // Not of `for…of`, which closes its iterator after the call.
            Statement::ForInStatement(it) => self.statement(&mut it.body),
            Statement::LabeledStatement(it) => self.statement(&mut it.body),
            Statement::SwitchStatement(it) => {
                for case in &mut it.cases {
                    self.statements(&mut case.consequent);
                }
            }
            Statement::TryStatement(it) => {
                if let Some(finalizer) = &mut it.finalizer {
                    self.statements(&mut finalizer.body);
                } else if let Some(handler) = &mut it.handler {
                    self.statements(&mut handler.body.body);
                }
            }
            _ => {}
        }
    }

    fn statements(&mut self, all: &mut ArenaVec<'a, Statement<'a>>) {
        for it in all {
            self.statement(it);
        }
    }

    /// The function's name, if that only ever is the function.
    fn own_name(&self, it: &Function<'a>) -> Option<(SymbolId, Ident<'a>)> {
        let id = it.id.as_ref()?;
        let symbol = id.symbol_id.get()?;
        let is_constant = it.is_expression()
            || !self.scoping.symbol_is_mutated(symbol)
                && self.scoping.symbol_redeclarations(symbol).is_empty();
        is_constant.then_some((symbol, id.name))
    }

    fn is_strict(&self, it: &Function<'a>) -> bool {
        let scope = it.scope_id.get();
        scope.is_some_and(|it| self.scoping.scope_flags(it).is_strict_mode())
    }

    fn function(&mut self, it: &mut Function<'a>) {
        let Some((symbol, name)) = self.own_name(it) else {
            return;
        };
        let can_change = !it.r#async
            && !it.generator
            && it.params.rest.is_none()
            && it.params.items.iter().all(|it| {
                it.initializer.is_none()
                    && matches!(it.pattern, BindingPattern::BindingIdentifier(_))
            })
            && self.is_strict(it);
        let Some(body) = it.body.as_mut().filter(|_| can_change) else {
            return;
        };
        let mut finder = Finder::default();
        finder.visit_function_body(body);
        let mut parameters = Vec::new();
        for item in &it.params.items {
            if let BindingPattern::BindingIdentifier(id) = &item.pattern {
                let is_used = id.symbol_id.get().is_none_or(|symbol| {
                    !self.scoping.symbol_is_unused(symbol)
                        || !self.scoping.symbol_redeclarations(symbol).is_empty()
                });
                parameters.push((id.name, is_used));
            }
        }
        let has_own_name =
            |name: &Ident<'a>| parameters.iter().any(|(parameter, _)| parameter == name);
        if finder.has_own || finder.variables.iter().any(has_own_name) {
            return;
        }
        // Each call has variables of its own, which functions can keep.
        let is_fresh = finder.has_functions;
        if is_fresh && !finder.variables.is_empty() {
            return;
        }
        let ast_name = |name: &str| Ident::from_str_in(name, &self.ast);
        let targets = parameters.iter().map(|(name, is_used)| {
            if is_fresh || !is_used {
                ast_name(&format!(".{name}"))
            } else {
                *name
            }
        });
        let current = Current {
            symbol,
            name,
            parameters: targets.collect(),
            has_changed: false,
        };
        let targets = current.parameters.clone();
        let outer = self.current.replace(current);
        self.statements(&mut body.statements);
        let current = std::mem::replace(&mut self.current, outer);
        if !current.is_some_and(|it| it.has_changed) {
            return;
        }
        self.has_changed = true;
        let ast = &self.ast;
        let mut statements = Vec::new();
        for ((name, is_used), target) in parameters.iter().zip(&targets) {
            if is_fresh && *is_used {
                let id = BindingPattern::new_binding_identifier(SPAN, *name, ast);
                let value = Some(self.name(target));
                let declarator = VariableDeclarator::new(SPAN, id, None, value, false, ast);
                let kind = VariableDeclarationKind::Let;
                statements.push(Statement::new_variable_declaration(
                    SPAN,
                    kind,
                    [declarator],
                    false,
                    ast,
                ));
            }
        }
        for name in &finder.variables {
            statements.push(self.assign(*name, self.undefined()));
        }
        statements.extend(body.statements.take_in(ast));
        if !statements.last().is_some_and(leaves) {
            statements.push(Statement::new_return_statement(SPAN, None, ast));
        }
        let test = Expression::new_boolean_literal(SPAN, true, ast);
        let body_of_loop = self.block(statements);
        let label = LabelIdentifier::new(SPAN, Ident::from(LABEL), ast);
        let whole = Statement::new_while_statement(SPAN, test, body_of_loop, ast);
        let whole = Statement::new_labeled_statement(SPAN, label, whole, ast);
        body.statements.push(whole);
        for (item, target) in it.params.items.iter_mut().zip(targets) {
            if let BindingPattern::BindingIdentifier(id) = &mut item.pattern {
                id.name = target;
            }
        }
    }
}

/// Whether a program may have another function be `eval`, which strict functions can end by
/// calling like themselves.
pub fn replaces_eval(source: &str) -> bool {
    let mut places = source.match_indices(EVAL);
    places.any(|(start, _)| {
        let rest = source[start + EVAL.len()..].trim_start();
        rest.starts_with('=') && !rest.starts_with("==")
    })
}

/// Gives the functions that are assigned to variables and call `eval` those names, so that they can
/// be compared with it.
pub fn name_functions<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    Naming {
        ast: AstBuilder::from_program(allocator, program),
    }
    .visit_program(program);
}

struct Naming<'a> {
    ast: AstBuilder<'a>,
}

impl<'a> VisitMut<'a> for Naming<'a> {
    fn visit_assignment_expression(&mut self, it: &mut AssignmentExpression<'a>) {
        walk_mut::walk_assignment_expression(self, it);
        let (
            AssignmentTarget::AssignmentTargetIdentifier(target),
            Expression::FunctionExpression(function),
        ) = (&it.left, &mut it.right)
        else {
            return;
        };
        let mut names = Names::default();
        names.visit_function(function, ScopeFlags::Function);
        let is_wanted = function.id.is_none()
            && names.0.iter().any(|it| *it == EVAL)
            && !names.0.contains(&target.name);
        if is_wanted {
            function.id = Some(BindingIdentifier::new(SPAN, target.name, &self.ast));
        }
    }
}

/// The names that code uses.
#[derive(Default)]
struct Names<'a>(Vec<Ident<'a>>);

impl<'a> Visit<'a> for Names<'a> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.0.push(it.name);
    }
}

fn argument(index: usize) -> String {
    format!(".argument{index}")
}

impl<'a> VisitMut<'a> for Lowering<'_, 'a> {
    fn visit_function(&mut self, it: &mut Function<'a>, flags: ScopeFlags) {
        let outer = self.current.take();
        walk_mut::walk_function(self, it, flags);
        self.function(it);
        self.current = outer;
    }
}

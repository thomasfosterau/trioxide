//! Functions that an object literal gives away (`"function-values"`), for native code.
//!
//! Factories declare functions and return them: `return { get, set }; function get() {…}`.
//! In code that is compiled to Rust, an object whose functions are written in it can be a struct,
//! and calls of those say what their parameters are. A declared function is an object of its own.
//! So this writes the function in the literal: `{ get: function () {…} }`.
//!
//! - A function that nothing else refers to moves there.
//! - One that is otherwise only called stays, and the literal gets a function that calls it:
//!   `{ get: function (a) { return get(a); } }`. If `get` uses `this`, `arguments` or
//!   `new.target`, or isn't a plain function with a fixed number of parameters, it would see the
//!   difference, and stays as it is.
//!
//! The literal has to be evaluated once at most each time the function is declared, or it would
//! have a new function each time. It is directly in the scope of the declaration, so all names in
//! the function mean the same there. The property has the name of the function, which the
//! function expression takes. Both can be constructed.

use oxc_allocator::{ArenaBox, ArenaVec, TakeIn};
use oxc_ast::{
    ast::{
        Argument, ArrowFunctionExpression, BindingPattern, BlockStatement, CallExpression,
        DoWhileStatement, Expression, ForInStatement, ForOfStatement, ForStatement,
        FormalParameter, FormalParameterKind, FormalParameters, Function, FunctionBody,
        FunctionType, Ident, IdentifierReference, NewTarget, ObjectProperty, Program, PropertyKey,
        Statement, ThisExpression, WhileStatement,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::Scoping;
use oxc_span::{SPAN, Span};
use oxc_syntax::{operator::UnaryOperator, scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::NodeId;

use super::{Decisions, speed::rescope, util::has_dynamic_scope};
use crate::{Pass, PassContext};

/// `"function-values"`, a speed pass of the foundation group.
pub struct FunctionValues;

impl Pass for FunctionValues {
    fn name(&self) -> &'static str {
        "function-values"
    }

    fn run<'a>(&mut self, program: &mut Program<'a>, ctx: &mut PassContext<'a, '_>) -> bool {
        if has_dynamic_scope(program, ctx.scoping()) {
            return false;
        }
        let mut find = Find {
            scoping: ctx.scoping(),
            functions: FxHashMap::default(),
            given: Vec::new(),
            calls: FxHashMap::default(),
            repeats: 0,
        };
        find.visit_program(program);
        let ast = AstBuilder::from_program(ctx.allocator, program);
        let mut decisions = Decisions::new(self.name());
        let mut moves: FxHashMap<NodeId, NodeId> = FxHashMap::default();
        let mut wraps: FxHashMap<NodeId, Vec<Parameter>> = FxHashMap::default();
        let reads_stack = !program.source_type.is_module()
            && (program.source_text.contains(".caller")
                || program.source_text.contains(".arguments"));
        for (symbol, property, span) in &find.given {
            let Some(function) = find.functions.get(symbol) else {
                continue;
            };
            let uses = find.scoping.get_resolved_references(*symbol).count();
            let calls = find.calls.get(symbol).copied().unwrap_or_default();
            if uses == 1 {
                moves.insert(*property, function.node);
            } else if uses != calls + 1 {
                decisions.skipped(*span, "the function is used elsewhere, other than in calls");
                continue;
            } else if reads_stack {
                decisions.skipped(*span, "the module reads .caller or .arguments");
                continue;
            } else if let Some(parameters) = &function.parameters {
                wraps.insert(*property, parameters.clone());
            } else {
                decisions.skipped(*span, "the function would see that another one calls it");
                continue;
            }
            decisions.applied(*span);
        }
        if decisions.applied == 0 {
            return decisions.flush(ctx.log);
        }
        let mut take = Take {
            ast: &ast,
            functions: moves.values().copied().collect(),
            taken: FxHashMap::default(),
        };
        take.visit_program(program);
        let mut place = Place {
            ast: &ast,
            taken: take.taken,
            moves,
            wraps,
        };
        place.visit_program(program);
        *ctx.scoping_mut() = rescope(program);
        decisions.flush(ctx.log)
    }
}

/// A parameter of a function that calls another.
#[derive(Clone)]
struct Parameter {
    name: String,
    /// Whether it and the ones after it don't count for the function's `length`.
    is_optional: bool,
}

/// A function declaration.
struct Declared {
    node: NodeId,
    /// Its parameters, if it can't tell that another function passes them on.
    parameters: Option<Vec<Parameter>>,
}

struct Find<'s> {
    scoping: &'s Scoping,
    functions: FxHashMap<SymbolId, Declared>,
    /// Functions that are the value of a property of the same name: the function's symbol, the
    /// property and where that is.
    given: Vec<(SymbolId, NodeId, Span)>,
    /// How often each function is called.
    calls: FxHashMap<SymbolId, usize>,
    /// How many loops or parameter lists are around this in its block.
    repeats: usize,
}

impl Find<'_> {
    fn symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference = self.scoping.get_reference(id.reference_id.get()?);
        reference.symbol_id()
    }

    /// Goes through code that may run more than once, or in another scope.
    fn repeated(&mut self, visit: impl FnOnce(&mut Self)) {
        self.repeats += 1;
        visit(self);
        self.repeats -= 1;
    }

    /// Goes through a block or function, which declares its functions each time it runs.
    fn block(&mut self, visit: impl FnOnce(&mut Self)) {
        let repeats = std::mem::take(&mut self.repeats);
        visit(self);
        self.repeats = repeats;
    }

    fn given(&self, it: &ObjectProperty<'_>) -> Option<SymbolId> {
        let Expression::Identifier(id) = &it.value else {
            return None;
        };
        let has_its_name =
            matches!(&it.key, PropertyKey::StaticIdentifier(key) if key.name == id.name);
        let symbol = self.symbol(id)?;
        let reference = self.scoping.get_reference(id.reference_id.get()?);
        let is_in_scope = reference.scope_id() == self.scoping.symbol_scope_id(symbol);
        (has_its_name && is_in_scope && self.repeats == 0).then_some(symbol)
    }
}

impl<'a> Visit<'a> for Find<'_> {
    fn visit_statement(&mut self, it: &Statement<'a>) {
        if let Statement::FunctionDeclaration(function) = it
            && function.body.is_some()
            && let Some(symbol) = function.id.as_ref().and_then(|id| id.symbol_id.get())
            && self.scoping.symbol_redeclarations(symbol).is_empty()
            && !self.scoping.symbol_is_mutated(symbol)
        {
            let declared = Declared {
                node: function.node_id.get(),
                parameters: parameters(function),
            };
            self.functions.insert(symbol, declared);
        }
        walk::walk_statement(self, it);
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if let Some(symbol) = self.given(it) {
            self.given.push((symbol, it.node_id.get(), it.span));
        }
        walk::walk_object_property(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &it.callee
            && let Some(symbol) = self.symbol(id)
        {
            *self.calls.entry(symbol).or_default() += 1;
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.block(|this| walk::walk_function(this, it, flags));
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.block(|this| walk::walk_arrow_function_expression(this, it));
    }

    fn visit_block_statement(&mut self, it: &BlockStatement<'a>) {
        self.block(|this| walk::walk_block_statement(this, it));
    }

    fn visit_formal_parameters(&mut self, it: &FormalParameters<'a>) {
        self.repeated(|this| walk::walk_formal_parameters(this, it));
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.repeated(|this| walk::walk_while_statement(this, it));
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.repeated(|this| walk::walk_do_while_statement(this, it));
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        self.repeated(|this| walk::walk_for_statement(this, it));
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.repeated(|this| walk::walk_for_in_statement(this, it));
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.repeated(|this| walk::walk_for_of_statement(this, it));
    }
}

/// The parameters of a function that does the same if another function calls it with all of them.
fn parameters(it: &Function<'_>) -> Option<Vec<Parameter>> {
    let mut finder = UsesCaller(false);
    finder.visit_formal_parameters(&it.params);
    if let Some(body) = &it.body {
        finder.visit_function_body(body);
    }
    if finder.0 || it.r#async || it.generator || it.params.rest.is_some() {
        return None;
    }
    let own = &it.id.as_ref()?.name;
    let parameters = it.params.items.iter().enumerate().map(|(index, it)| {
        let is_optional = it.initializer.is_some();
        let name = match &it.pattern {
            BindingPattern::BindingIdentifier(id) => id.name.to_string(),
            _ => format!("argument_{index}"),
        };
        (name != own.as_str()).then_some(Parameter { name, is_optional })
    });
    parameters.collect()
}

/// Whether a function uses something of its call besides the values of its parameters.
struct UsesCaller(bool);

impl<'a> Visit<'a> for UsesCaller {
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.0 = true;
    }

    fn visit_new_target(&mut self, _: &NewTarget) {
        self.0 = true;
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.0 |= it.name == "arguments";
    }
}

/// Takes the declarations of functions out of the program.
struct Take<'b, 'a> {
    ast: &'b AstBuilder<'a>,
    functions: FxHashSet<NodeId>,
    taken: FxHashMap<NodeId, ArenaBox<'a, Function<'a>>>,
}

impl<'a> VisitMut<'a> for Take<'_, 'a> {
    fn visit_statements(&mut self, it: &mut ArenaVec<'a, Statement<'a>>) {
        walk_mut::walk_statements(self, it);
        let is_taken = |it: &Statement<'a>| {
            matches!(it, Statement::FunctionDeclaration(it)
                if self.functions.contains(&it.node_id.get()))
        };
        if !it.iter().any(is_taken) {
            return;
        }
        let mut kept = Vec::new();
        for statement in it.take_in(self.ast) {
            match statement {
                Statement::FunctionDeclaration(it)
                    if self.functions.contains(&it.node_id.get()) =>
                {
                    self.taken.insert(it.node_id.get(), it);
                }
                statement => kept.push(statement),
            }
        }
        *it = ArenaVec::from_iter_in(kept, self.ast);
    }
}

/// Writes functions in the literals.
struct Place<'b, 'a> {
    ast: &'b AstBuilder<'a>,
    taken: FxHashMap<NodeId, ArenaBox<'a, Function<'a>>>,
    /// The function that moves to each property.
    moves: FxHashMap<NodeId, NodeId>,
    /// The parameters of the one that a property's calls.
    wraps: FxHashMap<NodeId, Vec<Parameter>>,
}

impl<'a> Place<'_, 'a> {
    /// `function (a, b) { return callee(a, b); }`.
    fn wrapper(&self, callee: Expression<'a>, parameters: &[Parameter]) -> Expression<'a> {
        let ast = self.ast;
        let names = parameters
            .iter()
            .map(|it| Ident::from_str_in(&it.name, ast));
        let names: Vec<Ident<'a>> = names.collect();
        let arguments = names
            .iter()
            .map(|name| Argument::from(Expression::new_identifier(SPAN, *name, ast)));
        let arguments = ArenaVec::from_iter_in(arguments, ast);
        let call = Expression::new_call_expression(SPAN, callee, None, arguments, false, ast);
        let body = Statement::new_return_statement(SPAN, Some(call), ast);
        let items = names.iter().zip(parameters).map(|(name, parameter)| {
            let pattern = BindingPattern::new_binding_identifier(SPAN, *name, ast);
            let initializer = parameter.is_optional.then(|| {
                let zero = Expression::new_numeric_literal(SPAN, 0.0, None, ast);
                ArenaBox::new_in(
                    Expression::new_unary_expression(SPAN, UnaryOperator::Void, zero, ast),
                    ast,
                )
            });
            FormalParameter::new(
                SPAN,
                [],
                pattern,
                None,
                initializer,
                false,
                None,
                false,
                false,
                ast,
            )
        });
        let items = ArenaVec::from_iter_in(items, ast);
        let kind = FormalParameterKind::FormalParameter;
        Expression::new_function_expression(
            SPAN,
            FunctionType::FunctionExpression,
            None,
            false,
            false,
            false,
            None,
            None,
            FormalParameters::boxed(SPAN, kind, items, None, ast),
            None,
            Some(FunctionBody::boxed(SPAN, [], [body], ast)),
            ast,
        )
    }
}

impl<'a> VisitMut<'a> for Place<'_, 'a> {
    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        let property = it.node_id.get();
        if let Some(mut function) = self
            .moves
            .get(&property)
            .and_then(|function| self.taken.remove(function))
        {
            function.r#type = FunctionType::FunctionExpression;
            function.id = None;
            it.value = Expression::FunctionExpression(function);
            it.shorthand = false;
        } else if let Some(parameters) = self.wraps.get(&property) {
            it.value = self.wrapper(it.value.take_in(self.ast), parameters);
            it.shorthand = false;
        }
        walk_mut::walk_object_property(self, it);
    }
}

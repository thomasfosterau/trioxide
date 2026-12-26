//! Functions inside others that are both called and used as values.
//!
//! ```js
//! function walk(node) { … node.children.forEach(child => walk(child)); visitor(node, walk); }
//! ```
//!
//! A call of a function can go to a Rust function directly, which is passed what the function
//! captures, and whose parameters and result have types. One that something uses as a value has an
//! object that holds what it captures instead, which all calls would have to go through. So the
//! value becomes a function of its own, which calls the other:
//!
//! ```js
//! function walk(node) { … visitor(node, .object.walk); }
//! function .object.walk(node) { return walk(node); }
//! ```
//!
//! Nothing can tell: all uses other than calls are of the same function, whose name, `length` and
//! text are those of the original. `caller` and `arguments` of functions could, so programs that
//! read those keep the functions as they are.

use oxc_allocator::{Allocator, ArenaVec, GetAllocator as _, TakeIn as _};
use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrowFunctionBody, BindingIdentifier, BindingPattern, Expression,
        FormalParameter, FormalParameterKind, FormalParameters, Function, FunctionBody,
        FunctionType, IdentifierReference, ObjectProperty, Program, Statement, VariableDeclaration,
        VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::{AstNodes, Scoping, SemanticBuilder};
use oxc_span::{GetSpan as _, SPAN, Span};
use oxc_str::Ident;
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{methods::uses_call, patterns};

/// The start of the names of the functions that this makes.
const OBJECT: &str = ".object.";

/// Gives such functions of a program another one for their uses as values.
pub fn separate<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let built = SemanticBuilder::new().with_build_nodes(true).build(program);
    let (scoping, nodes) = built.semantic.into_scoping_and_nodes();
    let reads_callers = |it: AstKind<'_>| matches!(it, AstKind::StaticMemberExpression(member) if member.property.name == "caller");
    if nodes.iter().any(|it| reads_callers(it.kind())) {
        return;
    }
    let mut finder = Finder {
        scoping: &scoping,
        nodes: &nodes,
        functions: FxHashSet::default(),
        values: FxHashSet::default(),
    };
    finder.visit_program(program);
    let Finder {
        functions, values, ..
    } = finder;
    if functions.is_empty() {
        return;
    }
    drop(nodes);
    let mut lowering = Lowering {
        ast: AstBuilder::from_program(allocator, program),
        functions,
        values,
    };
    lowering.visit_program(program);
}

struct Finder<'n, 'a> {
    scoping: &'n Scoping,
    nodes: &'n AstNodes<'a>,
    /// The functions and the declarators with functions.
    functions: FxHashSet<NodeId>,
    /// The uses of them as values.
    values: FxHashSet<NodeId>,
}

/// Whether something inside a function uses variables of a function around it.
struct Captures<'n> {
    scoping: &'n Scoping,
    function: Span,
    found: bool,
}

impl<'a> Visit<'a> for Captures<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let symbol = it
            .reference_id
            .get()
            .and_then(|id| self.scoping.get_reference(id).symbol_id());
        self.found |= symbol.is_some_and(|symbol| {
            self.scoping.symbol_scope_id(symbol) != self.scoping.root_scope_id()
                && !self
                    .function
                    .contains_inclusive(self.scoping.symbol_span(symbol))
        });
    }
}

/// Whether calls with as many arguments as there are parameters say all there is to know.
fn is_plain(params: &FormalParameters<'_>) -> bool {
    let is_plain = |it: &FormalParameter<'_>| {
        it.initializer.is_none() && it.pattern.is_binding_identifier() && it.decorators.is_empty()
    };
    params.rest.is_none() && params.items.iter().all(is_plain)
}

impl Finder<'_, '_> {
    /// Notes a function that `symbol` always is, if it is both called and a value. `end` is where
    /// the variable has it.
    fn note(&mut self, id: NodeId, symbol: SymbolId, parameters: usize, end: Option<Span>) {
        let scoping = self.scoping;
        if scoping.symbol_scope_id(symbol) == scoping.root_scope_id()
            || scoping.symbol_is_mutated(symbol)
            || !scoping.symbol_redeclarations(symbol).is_empty()
        {
            return;
        }
        let mut values = Vec::new();
        let mut is_called = false;
        for reference in scoping.get_resolved_references(symbol) {
            let node = reference.node_id();
            // One that is used before it is there needs a check at each call.
            let is_early = end.is_some_and(|it| self.nodes.kind(node).span().end <= it.start);
            // They are there while it runs, whatever called it.
            let reads_arguments = matches!(self.nodes.parent_kind(node),
                AstKind::StaticMemberExpression(member) if member.property.name == "arguments");
            if is_early || reads_arguments || !reference.is_read() {
                return;
            }
            let is_call = matches!(self.nodes.parent_kind(node), AstKind::CallExpression(call)
                if matches!(&call.callee, Expression::Identifier(id) if id.node_id.get() == node)
                    && !call.optional
                    && call.arguments.len() <= parameters
                    && !call.arguments.iter().any(Argument::is_spread));
            if is_call {
                is_called = true;
            } else {
                values.push(node);
            }
        }
        if is_called && !values.is_empty() {
            self.functions.insert(id);
            self.values.extend(values);
        }
    }
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_function(&mut self, it: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        walk::walk_function(self, it, flags);
        let node = it.node_id.get();
        let is_in_function = matches!(self.nodes.parent_kind(node), AstKind::FunctionBody(_));
        if let (Some(id), Some(body)) = (&it.id, &it.body)
            && it.is_declaration()
            && is_in_function
            && !it.r#async
            && !it.generator
            && is_plain(&it.params)
            && !uses_call(&it.params, body)
            && let Some(symbol) = id.symbol_id.get()
        {
            let mut captures = Captures {
                scoping: self.scoping,
                function: body.span,
                found: false,
            };
            // Parameters are the function's own.
            captures.function.start = it.params.span.start;
            captures.visit_function_body(body);
            // Without any, the object can call the Rust function as it is.
            if captures.found {
                self.note(node, symbol, it.params.items.len(), None);
            }
        }
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        walk::walk_variable_declaration(self, it);
        let is_statement = matches!(
            self.nodes.parent_kind(it.node_id.get()),
            AstKind::FunctionBody(_) | AstKind::BlockStatement(_)
        );
        if it.kind.is_var() || it.kind.is_using() || !is_statement {
            return;
        }
        for it in &it.declarations {
            if let BindingPattern::BindingIdentifier(id) = &it.id
                && let Some(params) = it.init.as_ref().and_then(parameters)
                && let Some(symbol) = id.symbol_id.get()
            {
                let count = params.items.len();
                self.note(it.node_id.get(), symbol, count, Some(it.span));
            }
        }
    }
}

/// The parameters of a function expression whose object nothing in it needs.
fn parameters<'e, 'a>(it: &'e Expression<'a>) -> Option<&'e FormalParameters<'a>> {
    let (params, uses_call) = match it {
        Expression::ArrowFunctionExpression(it) if !it.r#async => {
            let uses_call = match &it.body {
                ArrowFunctionBody::FunctionBody(body) => uses_call(&it.params, body),
                body => crate::methods::value_uses_call(body.to_expression()),
            };
            (&it.params, uses_call)
        }
        Expression::FunctionExpression(it) if !it.r#async && !it.generator && it.id.is_none() => {
            (&it.params, uses_call(&it.params, it.body.as_ref()?))
        }
        _ => return None,
    };
    (!uses_call && is_plain(params)).then_some(params)
}

struct Lowering<'a> {
    ast: AstBuilder<'a>,
    functions: FxHashSet<NodeId>,
    values: FxHashSet<NodeId>,
}

impl<'a> Lowering<'a> {
    fn name(&self, original: &str) -> Ident<'a> {
        Ident::from_str_in(&format!("{OBJECT}{original}"), &self.ast)
    }

    /// The parameters of a function that passes them on to the one called `name`, and the call.
    fn passing_on(
        &self,
        name: Ident<'a>,
        params: &FormalParameters<'a>,
        kind: FormalParameterKind,
    ) -> (FormalParameters<'a>, Expression<'a>) {
        let ast = &self.ast;
        let names = params.items.iter().enumerate().map(|(index, it)| {
            Ident::from_str_in(&patterns::parameter_like(&it.pattern, index), ast)
        });
        let names: Vec<_> = names.collect();
        let arguments = names
            .iter()
            .map(|name| Argument::from(Expression::new_identifier(SPAN, *name, ast)));
        let arguments = ArenaVec::from_iter_in(arguments, &ast.allocator());
        let parameters = names.iter().map(|name| {
            let pattern = BindingPattern::new_binding_identifier(SPAN, *name, ast);
            FormalParameter::new_plain(SPAN, pattern, ast)
        });
        let parameters = ArenaVec::from_iter_in(parameters, &ast.allocator());
        let callee = Expression::new_identifier(SPAN, name, ast);
        let call = Expression::new_call_expression(SPAN, callee, None, arguments, false, ast);
        let params = FormalParameters::new(SPAN, kind, parameters, None, ast);
        (params, call)
    }

    fn body(&self, call: Expression<'a>) -> oxc_allocator::ArenaBox<'a, FunctionBody<'a>> {
        let result = Statement::new_return_statement(SPAN, Some(call), &self.ast);
        FunctionBody::boxed(SPAN, [], [result], &self.ast)
    }

    /// The function for the uses of a declared one as a value.
    fn declared(&self, it: &Function<'a>) -> Option<Statement<'a>> {
        let id = it.id.as_ref()?;
        let ast = &self.ast;
        let (params, call) = self.passing_on(id.name, &it.params, it.params.kind);
        Some(Statement::FunctionDeclaration(Function::boxed(
            it.span,
            FunctionType::FunctionDeclaration,
            Some(BindingIdentifier::new(id.span, self.name(&id.name), ast)),
            false,
            false,
            false,
            None,
            None,
            oxc_allocator::ArenaBox::new_in(params, &ast.allocator()),
            None,
            Some(self.body(call)),
            ast,
        )))
    }

    /// The same for that of a variable.
    fn declarator(&self, it: &VariableDeclarator<'a>) -> Option<VariableDeclarator<'a>> {
        let ast = &self.ast;
        let (BindingPattern::BindingIdentifier(id), Some(init)) = (&it.id, &it.init) else {
            return None;
        };
        let (params, call) = self.passing_on(id.name, parameters(init)?, parameters(init)?.kind);
        let params = oxc_allocator::ArenaBox::new_in(params, &ast.allocator());
        let function = if let Expression::ArrowFunctionExpression(_) = init {
            let body = ArrowFunctionBody::from(call);
            Expression::new_arrow_function_expression(
                init.span(),
                false,
                None,
                params,
                None,
                body,
                ast,
            )
        } else {
            Expression::FunctionExpression(Function::boxed(
                init.span(),
                FunctionType::FunctionExpression,
                None,
                false,
                false,
                false,
                None,
                None,
                params,
                None,
                Some(self.body(call)),
                ast,
            ))
        };
        let name = BindingPattern::new_binding_identifier(id.span, self.name(&id.name), ast);
        let span = it.span;
        Some(VariableDeclarator::new(
            span,
            name,
            None,
            Some(function),
            false,
            ast,
        ))
    }
}

impl<'a> VisitMut<'a> for Lowering<'a> {
    fn visit_statements(&mut self, it: &mut ArenaVec<'a, Statement<'a>>) {
        walk_mut::walk_statements(self, it);
        let added: FxHashMap<usize, Statement<'a>> = it
            .iter()
            .enumerate()
            .filter_map(|(index, statement)| match statement {
                Statement::FunctionDeclaration(it)
                    if self.functions.contains(&it.node_id.get()) =>
                {
                    Some((index, self.declared(it)?))
                }
                _ => None,
            })
            .collect();
        if added.is_empty() {
            return;
        }
        let mut added = added;
        let mut all = ArenaVec::with_capacity_in(it.len() + added.len(), &self.ast.allocator());
        for (index, statement) in it.take_in(&self.ast).into_iter().enumerate() {
            all.push(statement);
            all.extend(added.remove(&index));
        }
        *it = all;
    }

    fn visit_variable_declaration(&mut self, it: &mut VariableDeclaration<'a>) {
        walk_mut::walk_variable_declaration(self, it);
        let is_one = |it: &VariableDeclarator<'a>| self.functions.contains(&it.node_id.get());
        if !it.declarations.iter().any(is_one) {
            return;
        }
        let mut all = ArenaVec::new_in(&self.ast.allocator());
        for declarator in it.declarations.take_in(&self.ast) {
            let object = is_one(&declarator).then(|| self.declarator(&declarator));
            all.push(declarator);
            all.extend(object.flatten());
        }
        it.declarations = all;
    }

    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        if let Expression::Identifier(id) = &it.value
            && self.values.contains(&id.node_id.get())
        {
            it.shorthand = false;
        }
        walk_mut::walk_object_property(self, it);
    }

    fn visit_identifier_reference(&mut self, it: &mut IdentifierReference<'a>) {
        if self.values.contains(&it.node_id.get()) {
            it.name = self.name(&it.name);
        }
    }
}

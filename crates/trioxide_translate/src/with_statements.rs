//! `with`, as names that are looked up in objects while the program runs.
//!
//! `with (object) { x = y; }` becomes
//!
//! ```js
//! {
//!   const .with0 = .with(object);
//!   .binding("x", .with0, () => x = .value).name = .binding("y", .with0, y).name;
//! }
//! ```
//!
//! so everything after this sees members of objects it knows nothing about. The call stands for
//! `ResolveBinding` (ECMA-262 §9.4.2): the first of the objects that has the name, innermost
//! first, or else the variable that the name means without them. How the variable is read and
//! assigned is there for the analyses, which take the arrow function for one that may run at any
//! time; [`ScopedName`] is what the lowering makes of it.
//!
//! A `var` inside is declared around the object, which its value may still end up in:
//! `var x = 1;` becomes `var x;` and an assignment.

use oxc_allocator::{Allocator, ArenaBox, ArenaVec, GetAllocator as _, TakeIn as _};
use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayAssignmentTargetElement, ArrayPatternElement, ArrowFunctionBody,
        ArrowFunctionExpression, AssignmentTarget, AssignmentTargetMaybeDefault,
        AssignmentTargetProperty, AssignmentTargetRest, BindingIdentifier, BindingPattern,
        BindingRestElement, CallExpression, Expression, ForStatementInit, ForStatementLeft,
        FormalParameterKind, FormalParameters, Function, FunctionBody, IdentifierName,
        IdentifierReference, ObjectProperty, Program, PropertyKey, SimpleAssignmentTarget,
        Statement, StaticMemberExpression, VariableDeclaration, VariableDeclarationKind,
        VariableDeclarator, WithStatement,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk_mut};
use oxc_semantic::{AstNodes, Scoping, SemanticBuilder};
use oxc_span::{GetSpan as _, SPAN};
use oxc_str::Ident;
use oxc_syntax::{
    node::NodeId,
    operator::AssignmentOperator,
    scope::{ScopeFlags, ScopeId},
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    block_functions,
    direct_evals::{self, EVAL, HasEval, SCOPE, Scopes},
    parameter_scopes, scripts,
};

/// The function that makes an object of what a `with` is given, and the start of the names of the
/// variables for those. No variable of the program has such a name.
const WITH: &str = ".with";

/// The function that finds what has a name.
const BINDING: &str = ".binding";

/// What the variable is assigned.
const VALUE: &str = ".value";

/// A name that objects may have.
#[derive(Debug)]
pub struct ScopedName<'e, 'a> {
    pub name: &'e str,
    /// The objects to look in, in that order.
    pub objects: Vec<&'e Expression<'a>>,
    /// The variable that it is otherwise.
    pub variable: &'e IdentifierReference<'a>,
}

impl<'e, 'a> ScopedName<'e, 'a> {
    /// The name that a member expression stands for, if that was made here.
    pub fn of(it: &'e StaticMemberExpression<'a>) -> Option<Self> {
        let Expression::CallExpression(call) = &it.object else {
            return None;
        };
        if !matches!(&call.callee, Expression::Identifier(id) if id.name == BINDING) {
            return None;
        }
        let mut arguments = call.arguments.iter().filter_map(Argument::as_expression);
        let Some(Expression::StringLiteral(name)) = arguments.next() else {
            return None;
        };
        let mut objects = Vec::new();
        let mut variable = None;
        for argument in arguments {
            match argument {
                Expression::Identifier(id)
                    if id.name.starts_with(WITH) || id.name.starts_with(SCOPE) =>
                {
                    objects.push(argument);
                }
                Expression::Identifier(id) => variable = Some(&**id),
                Expression::ArrowFunctionExpression(arrow) => variable = assigned(&arrow.body),
                _ => {}
            }
        }
        Some(Self {
            name: name.value.as_str()?,
            objects,
            variable: variable?,
        })
    }

    /// The same for any expression.
    pub fn of_expression(it: &'e Expression<'a>) -> Option<Self> {
        match it {
            Expression::StaticMemberExpression(it) => Self::of(it),
            _ => None,
        }
    }

    /// The same for what an assignment assigns.
    pub fn of_target(it: &'e SimpleAssignmentTarget<'a>) -> Option<Self> {
        match it {
            SimpleAssignmentTarget::StaticMemberExpression(it) => Self::of(it),
            _ => None,
        }
    }
}

fn assigned<'e, 'a>(body: &'e ArrowFunctionBody<'a>) -> Option<&'e IdentifierReference<'a>> {
    let Some(Expression::AssignmentExpression(it)) = body.as_expression() else {
        return None;
    };
    match &it.left {
        AssignmentTarget::AssignmentTargetIdentifier(id) => Some(id),
        _ => None,
    }
}

/// What a `with` is given, if this call makes an object of it.
pub fn with_object<'e, 'a>(it: &'e CallExpression<'a>) -> Option<&'e Expression<'a>> {
    match &it.callee {
        Expression::Identifier(id) if id.name == WITH => it.arguments.first()?.as_expression(),
        _ => None,
    }
}

/// Whether there is a `with` in a program.
struct HasWith(bool);

impl<'a> Visit<'a> for HasWith {
    fn visit_with_statement(&mut self, _: &WithStatement<'a>) {
        self.0 = true;
    }
}

/// Replaces the `with` statements and the direct `eval`s of a program.
pub fn lower<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let mut has_with = HasWith(false);
    has_with.visit_program(program);
    let mut has_eval = HasEval::default();
    has_eval.visit_program(program);
    if !has_with.0 && !has_eval.0 {
        return;
    }
    let built = SemanticBuilder::new().with_build_nodes(true).build(program);
    let (mut scoping, nodes) = built.semantic.into_scoping_and_nodes();
    let found = nodes.iter().filter_map(|it| match it.kind() {
        AstKind::WithStatement(it) => it.scope_id.get(),
        _ => None,
    });
    let names = found.zip(0_usize..);
    let names = names.map(|(scope, index)| {
        (
            scope,
            Ident::from_str_in(&format!("{WITH}{index}"), &allocator),
        )
    });
    let mut names: FxHashMap<ScopeId, Ident<'a>> = names.collect();
    let scripts = scripts::scopes(&nodes);
    block_functions::find(&mut scoping, &nodes, &scripts);
    parameter_scopes::find(&mut scoping, &nodes);
    let evals = direct_evals::find(&scoping, &nodes, &scripts);
    let mut parameter_names = FxHashMap::default();
    for eval in &evals {
        if let Some(home) = eval.home {
            let name = format!("{SCOPE}{}", names.len() + parameter_names.len());
            let names = if eval.is_in_parameters {
                &mut parameter_names
            } else {
                &mut names
            };
            names
                .entry(home)
                .or_insert_with(|| Ident::from_str_in(&name, &allocator));
        }
    }
    let prefix = direct_evals::free_prefix(program.source_text);
    let scopes = Scopes {
        scoping: &scoping,
        nodes: &nodes,
        names: &names,
        parameter_names: &parameter_names,
        scripts: &scripts,
        prefix: &prefix,
    };
    let evals = evals.iter().filter_map(|eval| {
        let text = scopes.describe(eval);
        let arguments = direct_evals::arguments(allocator, &text, &prefix);
        debug_assert!(arguments.is_some(), "it is valid: {text}");
        Some((eval.node, arguments?))
    });
    let evals = evals.collect();
    let (uses, declarations) = Finder {
        scoping: &scoping,
        nodes: &nodes,
        names: &names,
        parameter_names: &parameter_names,
    }
    .find();
    drop(nodes);
    let mut lowering = Lowering {
        ast: AstBuilder::from_program(allocator, program),
        names,
        parameter_names,
        uses,
        declarations,
        evals,
        hoisted: Vec::new(),
    };
    lowering.visit_program(program);
    // What was parsed for the `eval`s has the same ids as nodes that have comments.
    for comment in &program.comments {
        comment.node_id.set(None);
    }
}

/// Makes assignments of these declarations of `var`s.
pub fn assign_variables<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    declarations: FxHashSet<NodeId>,
) {
    let mut lowering = Lowering {
        ast: AstBuilder::from_program(allocator, program),
        names: FxHashMap::default(),
        parameter_names: FxHashMap::default(),
        uses: FxHashMap::default(),
        declarations,
        evals: FxHashMap::default(),
        hoisted: Vec::new(),
    };
    lowering.visit_program(program);
}

/// `() => name = .value`, which tells the analyses that something else assigns a variable.
pub fn assigner<'a>(name: Ident<'a>, ast: &AstBuilder<'a>) -> Expression<'a> {
    let target = AssignmentTarget::new_assignment_target_identifier(SPAN, name, ast);
    let value = Expression::new_identifier(SPAN, VALUE, ast);
    let kind = FormalParameterKind::ArrowFormalParameters;
    Expression::new_arrow_function_expression(
        SPAN,
        false,
        None,
        FormalParameters::boxed(SPAN, kind, ArenaVec::new_in(ast), None, ast),
        None,
        ArrowFunctionBody::from(assignment(target, value, ast)),
        ast,
    )
}

fn assignment<'a>(
    target: AssignmentTarget<'a>,
    value: Expression<'a>,
    ast: &AstBuilder<'a>,
) -> Expression<'a> {
    // It starts where the target does, unlike `(name) = …`, so that functions get the name.
    let span = target.span();
    Expression::new_assignment_expression(span, AssignmentOperator::Assign, target, value, ast)
}

/// How a name is used, and the objects it is looked up in.
#[derive(Debug)]
struct Use<'a> {
    objects: Vec<Ident<'a>>,
    is_read: bool,
    is_write: bool,
}

struct Finder<'s, 'n, 'a> {
    scoping: &'s Scoping,
    nodes: &'s AstNodes<'n>,
    /// The variables for the objects, by the scopes of the `with`s.
    names: &'s FxHashMap<ScopeId, Ident<'a>>,
    /// Those for what `eval`s in parameters declare, by the scopes of the functions.
    parameter_names: &'s FxHashMap<ScopeId, Ident<'a>>,
}

impl<'a> Finder<'_, '_, 'a> {
    /// The names inside `with`s that mean something outside of them, and the declarations of
    /// `var`s there.
    fn find(&self) -> (FxHashMap<NodeId, Use<'a>>, FxHashSet<NodeId>) {
        let mut uses = FxHashMap::default();
        let mut declarations = FxHashSet::default();
        for node in self.nodes.iter() {
            match node.kind() {
                // Names with dots are the compiler's own.
                AstKind::IdentifierReference(id) if !id.name.starts_with('.') => {
                    let Some(reference) = id.reference_id.get() else {
                        continue;
                    };
                    let reference = self.scoping.get_reference(reference);
                    let home = reference.symbol_id();
                    let home = home.map(|it| self.scoping.symbol_scope_id(it));
                    let objects = self.objects_for(node.id(), reference.scope_id(), |scope| {
                        home == Some(scope)
                            || home.is_none() && id.name == "arguments" && self.has_arguments(scope)
                    });
                    if !objects.is_empty() {
                        let found = Use {
                            objects,
                            is_read: reference.is_read(),
                            is_write: reference.is_write(),
                        };
                        uses.insert(node.id(), found);
                    }
                }
                AstKind::VariableDeclaration(it)
                    if it.kind.is_var()
                        && !self
                            .objects(node.scope_id(), |scope| {
                                self.scoping.scope_flags(scope).is_var()
                            })
                            .is_empty() =>
                {
                    declarations.insert(node.id());
                    let names = it.declarations.iter();
                    for id in names.flat_map(|it| it.id.get_binding_identifiers()) {
                        // It may be the variable of a `catch` that the declaration assigns.
                        let objects = self.objects(node.scope_id(), |scope| {
                            self.scoping.get_binding(scope, id.name).is_some()
                        });
                        let found = Use {
                            objects,
                            is_read: false,
                            is_write: true,
                        };
                        uses.insert(id.node_id.get(), found);
                    }
                }
                _ => {}
            }
        }
        (uses, declarations)
    }

    fn has_arguments(&self, scope: ScopeId) -> bool {
        let flags = self.scoping.scope_flags(scope);
        flags.is_function() && !flags.is_arrow()
    }

    /// The same for a node. The parameters of a function don't see what its body declares.
    fn objects_for(
        &self,
        node: NodeId,
        scope: ScopeId,
        home: impl Fn(ScopeId) -> bool,
    ) -> Vec<Ident<'a>> {
        let scopes = self.scoping.scope_ancestors(scope);
        let inside = scopes.take_while(|it| !home(*it));
        let objects = inside.flat_map(|it| {
            let is_in_parameters = self.scoping.scope_flags(it).is_function()
                && parameter_scopes::is_in_parameters(
                    self.nodes,
                    node,
                    self.scoping.get_node_id(it),
                );
            let of_body = self.names.get(&it).filter(|_| !is_in_parameters);
            [of_body, self.parameter_names.get(&it)]
        });
        objects.flatten().copied().collect()
    }

    /// The objects between a scope and the one around it that is the `home` of a name.
    fn objects(&self, scope: ScopeId, home: impl Fn(ScopeId) -> bool) -> Vec<Ident<'a>> {
        let scopes = self.scoping.scope_ancestors(scope);
        let inside = scopes.take_while(|it| !home(*it));
        inside
            .filter_map(|it| self.names.get(&it).copied())
            .collect()
    }
}

struct Lowering<'a> {
    ast: AstBuilder<'a>,
    /// The variables for the objects, by the scopes of the `with`s.
    names: FxHashMap<ScopeId, Ident<'a>>,
    parameter_names: FxHashMap<ScopeId, Ident<'a>>,
    /// The names to look up.
    uses: FxHashMap<NodeId, Use<'a>>,
    /// The declarations that become assignments.
    declarations: FxHashSet<NodeId>,
    /// The scopes around the direct `eval`s.
    evals: FxHashMap<NodeId, ArenaVec<'a, Argument<'a>>>,
    /// What those in the `with` declared.
    hoisted: Vec<Ident<'a>>,
}

impl<'a> Lowering<'a> {
    fn name(&self, name: &str) -> Ident<'a> {
        Ident::from_str_in(name, &self.ast)
    }

    /// The member expression that stands for a name, if that is to be looked up.
    fn scoped(
        &self,
        node: NodeId,
        name: Ident<'a>,
    ) -> Option<ArenaBox<'a, StaticMemberExpression<'a>>> {
        let ast = &self.ast;
        let it = self.uses.get(&node).filter(|it| !it.objects.is_empty())?;
        let mut arguments = vec![Argument::new_string_literal(SPAN, name.as_str(), None, ast)];
        let objects = it.objects.iter();
        arguments.extend(objects.map(|object| Argument::new_identifier(SPAN, *object, ast)));
        if it.is_read {
            arguments.push(Argument::new_identifier(SPAN, name, ast));
        }
        if it.is_write {
            arguments.push(Argument::from(assigner(name, ast)));
        }
        let call = Expression::new_call_expression(
            SPAN,
            Expression::new_identifier(SPAN, self.name(BINDING), ast),
            None,
            ArenaVec::from_iter_in(arguments, ast),
            false,
            ast,
        );
        let property = IdentifierName::new(SPAN, self.name("name"), ast);
        Some(StaticMemberExpression::boxed(
            SPAN, call, property, false, ast,
        ))
    }

    fn assignment(&self, target: AssignmentTarget<'a>, value: Expression<'a>) -> Expression<'a> {
        assignment(target, value, &self.ast)
    }

    fn sequence(&self, mut all: Vec<Expression<'a>>) -> Option<Expression<'a>> {
        if all.len() < 2 {
            return all.pop();
        }
        let all = ArenaVec::from_iter_in(all, &self.ast);
        Some(Expression::new_sequence_expression(SPAN, all, &self.ast))
    }

    /// The target that a variable of a `var` is.
    fn variable(&mut self, it: &BindingIdentifier<'a>) -> AssignmentTarget<'a> {
        if !self.hoisted.contains(&it.name) {
            self.hoisted.push(it.name);
        }
        match self.scoped(it.node_id.get(), it.name) {
            Some(member) => AssignmentTarget::StaticMemberExpression(member),
            None => AssignmentTarget::new_assignment_target_identifier(it.span, it.name, &self.ast),
        }
    }

    fn target(&mut self, it: BindingPattern<'a>) -> AssignmentTarget<'a> {
        match it {
            BindingPattern::BindingIdentifier(it) => self.variable(&it),
            BindingPattern::ObjectPattern(it) => {
                let it = it.unbox();
                let mut properties = Vec::new();
                for property in it.properties {
                    let value = self.target_with_default(property.value);
                    properties.push(
                        AssignmentTargetProperty::new_assignment_target_property_property(
                            property.span,
                            property.key,
                            value,
                            &self.ast,
                        ),
                    );
                }
                let rest = it.rest.map(|rest| self.rest(rest));
                let properties = ArenaVec::from_iter_in(properties, &self.ast);
                AssignmentTarget::new_object_assignment_target(it.span, properties, rest, &self.ast)
            }
            BindingPattern::ArrayPattern(it) => {
                let it = it.unbox();
                let mut elements = Vec::new();
                for element in it.elements {
                    elements.push(match element {
                        ArrayPatternElement::Elision(it) => {
                            ArrayAssignmentTargetElement::Elision(it)
                        }
                        element => {
                            let pattern = element.into_binding_pattern();
                            ArrayAssignmentTargetElement::from(self.target_with_default(pattern))
                        }
                    });
                }
                let rest = it.rest.map(|rest| self.rest(rest));
                let elements = ArenaVec::from_iter_in(elements, &self.ast);
                AssignmentTarget::new_array_assignment_target(it.span, elements, rest, &self.ast)
            }
            // Only properties and elements have defaults.
            BindingPattern::AssignmentPattern(it) => self.target(it.unbox().left),
        }
    }

    fn target_with_default(&mut self, it: BindingPattern<'a>) -> AssignmentTargetMaybeDefault<'a> {
        let BindingPattern::AssignmentPattern(it) = it else {
            return AssignmentTargetMaybeDefault::from(self.target(it));
        };
        let it = it.unbox();
        let target = self.target(it.left);
        AssignmentTargetMaybeDefault::new_assignment_target_with_default(
            it.span, target, it.right, &self.ast,
        )
    }

    fn rest(
        &mut self,
        it: ArenaBox<'a, BindingRestElement<'a>>,
    ) -> ArenaBox<'a, AssignmentTargetRest<'a>> {
        let it = it.unbox();
        let target = self.target(it.argument);
        AssignmentTargetRest::boxed(it.span, target, &self.ast)
    }

    /// The assignments that a declaration makes, and the targets without a value.
    fn assignments(
        &mut self,
        it: &mut VariableDeclaration<'a>,
    ) -> (Vec<Expression<'a>>, Vec<AssignmentTarget<'a>>) {
        let (mut assignments, mut others) = (Vec::new(), Vec::new());
        for it in it.declarations.take_in(&self.ast) {
            let target = self.target(it.id);
            match it.init {
                Some(value) => assignments.push(self.assignment(target, value)),
                None => others.push(target),
            }
        }
        (assignments, others)
    }

    /// Starts a function's body with the object for what `eval` declares there.
    fn keep_scope(&self, scope: ScopeId, statements: &mut ArenaVec<'a, Statement<'a>>) {
        for names in [&self.names, &self.parameter_names] {
            if let Some(name) = names.get(&scope) {
                statements.insert(0, self.scope_object(*name));
            }
        }
    }

    fn scope_object(&self, name: Ident<'a>) -> Statement<'a> {
        let ast = &self.ast;
        let object = Expression::new_call_expression(
            SPAN,
            Expression::new_identifier(SPAN, self.name(SCOPE), ast),
            None,
            ArenaVec::new_in(ast),
            false,
            ast,
        );
        self.declare(VariableDeclarationKind::Const, vec![(name, Some(object))])
    }

    fn is_lowered(&self, it: &VariableDeclaration<'a>) -> bool {
        self.declarations.contains(&it.node_id.get())
    }

    /// The target of a loop whose variable is a `var`, and its value before the loop.
    fn loop_target(
        &mut self,
        it: &mut ForStatementLeft<'a>,
    ) -> Option<(AssignmentTarget<'a>, Option<Expression<'a>>)> {
        let ForStatementLeft::VariableDeclaration(declaration) = it else {
            return None;
        };
        if !self.is_lowered(declaration) {
            return None;
        }
        let declarator = declaration.declarations.pop()?;
        let first = declarator.init.and_then(|value| {
            let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                return None;
            };
            let target = self.variable(id);
            Some(self.assignment(target, value))
        });
        Some((self.target(declarator.id), first))
    }

    /// `var a, b;`
    fn declare(
        &self,
        kind: VariableDeclarationKind,
        names: Vec<(Ident<'a>, Option<Expression<'a>>)>,
    ) -> Statement<'a> {
        let ast = &self.ast;
        let declarators = names.into_iter().map(|(name, value)| {
            let name = BindingPattern::new_binding_identifier(SPAN, name, ast);
            VariableDeclarator::new(SPAN, name, None, value, false, ast)
        });
        let declarators = ArenaVec::from_iter_in(declarators, ast);
        Statement::new_variable_declaration(SPAN, kind, declarators, false, ast)
    }
}

impl<'a> VisitMut<'a> for Lowering<'a> {
    fn visit_statement(&mut self, it: &mut Statement<'a>) {
        if let Statement::WithStatement(with) = it {
            let outer = std::mem::take(&mut self.hoisted);
            walk_mut::walk_with_statement(self, with);
            let hoisted = std::mem::replace(&mut self.hoisted, outer);
            let ast = &self.ast;
            let Some(name) = with.scope_id.get().and_then(|it| self.names.get(&it)) else {
                return;
            };
            let object = Expression::new_call_expression(
                SPAN,
                Expression::new_identifier(SPAN, self.name(WITH), ast),
                None,
                [Argument::from(with.object.take_in(ast))],
                false,
                ast,
            );
            let mut body = Vec::new();
            if !hoisted.is_empty() {
                let names = hoisted.into_iter().map(|name| (name, None)).collect();
                body.push(self.declare(VariableDeclarationKind::Var, names));
            }
            let object = vec![(*name, Some(object))];
            body.push(self.declare(VariableDeclarationKind::Const, object));
            body.push(with.body.take_in(ast));
            let body = ArenaVec::from_iter_in(body, &ast.allocator());
            *it = Statement::new_block_statement(with.span, body, ast);
            return;
        }
        walk_mut::walk_statement(self, it);
        match it {
            Statement::VariableDeclaration(declaration) if self.is_lowered(declaration) => {
                let span = declaration.span;
                let (assignments, _) = self.assignments(declaration);
                *it = match self.sequence(assignments) {
                    Some(all) => Statement::new_expression_statement(span, all, &self.ast),
                    None => Statement::new_empty_statement(span, &self.ast),
                };
            }
            Statement::ForStatement(it) => {
                if let Some(ForStatementInit::VariableDeclaration(declaration)) = &mut it.init
                    && self.is_lowered(declaration)
                {
                    let (assignments, _) = self.assignments(declaration);
                    it.init = self.sequence(assignments).map(ForStatementInit::from);
                }
            }
            Statement::ForInStatement(it) => {
                if let Some((target, first)) = self.loop_target(&mut it.left) {
                    it.left = ForStatementLeft::from(target);
                    if let Some(first) = first {
                        let object = it.right.take_in(&self.ast);
                        it.right =
                            Expression::new_sequence_expression(SPAN, [first, object], &self.ast);
                    }
                }
            }
            Statement::ForOfStatement(it) => {
                if let Some((target, _)) = self.loop_target(&mut it.left) {
                    it.left = ForStatementLeft::from(target);
                }
            }
            _ => {}
        }
    }

    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if let Expression::Identifier(id) = it {
            if let Some(member) = self.scoped(id.node_id.get(), id.name) {
                *it = Expression::StaticMemberExpression(member);
            }
            return;
        }
        walk_mut::walk_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
        walk_mut::walk_call_expression(self, it);
        let Some(mut arguments) = self.evals.remove(&it.node_id.get()) else {
            return;
        };
        let callee = Expression::new_identifier(SPAN, self.name(EVAL), &self.ast);
        let callee = std::mem::replace(&mut it.callee, callee);
        let own = std::mem::replace(&mut it.arguments, ArenaVec::new_in(&self.ast));
        arguments[0] = Argument::new_call_expression(it.span, callee, None, own, false, &self.ast);
        it.arguments = arguments;
    }

    fn visit_function(&mut self, it: &mut Function<'a>, flags: ScopeFlags) {
        walk_mut::walk_function(self, it, flags);
        if let (Some(scope), Some(body)) = (it.scope_id.get(), &mut it.body) {
            self.keep_scope(scope, &mut body.statements);
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &mut ArrowFunctionExpression<'a>) {
        walk_mut::walk_arrow_function_expression(self, it);
        let has_object =
            |it: &ScopeId| self.names.contains_key(it) || self.parameter_names.contains_key(it);
        let Some(scope) = it.scope_id.get().filter(has_object) else {
            return;
        };
        let ast = &self.ast;
        if let ArrowFunctionBody::FunctionBody(body) = &mut it.body {
            self.keep_scope(scope, &mut body.statements);
        } else {
            let body = it.body.take_in(ast);
            let value = Expression::try_from(body).ok();
            let mut statements =
                ArenaVec::from_iter_in([Statement::new_return_statement(SPAN, value, ast)], ast);
            self.keep_scope(scope, &mut statements);
            it.body = ArrowFunctionBody::FunctionBody(FunctionBody::boxed(
                SPAN,
                ArenaVec::new_in(ast),
                statements,
                ast,
            ));
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &mut SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it {
            if let Some(member) = self.scoped(id.node_id.get(), id.name) {
                *it = SimpleAssignmentTarget::StaticMemberExpression(member);
            }
            return;
        }
        walk_mut::walk_simple_assignment_target(self, it);
    }

    fn visit_assignment_target_property(&mut self, it: &mut AssignmentTargetProperty<'a>) {
        walk_mut::walk_assignment_target_property(self, it);
        let AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) = it else {
            return;
        };
        let id = &property.binding;
        let Some(member) = self.scoped(id.node_id.get(), id.name) else {
            return;
        };
        let ast = &self.ast;
        let key = PropertyKey::new_static_identifier(id.span, id.name, ast);
        let target = AssignmentTarget::StaticMemberExpression(member);
        let binding = match property.init.take() {
            Some(default) => AssignmentTargetMaybeDefault::new_assignment_target_with_default(
                SPAN, target, default, ast,
            ),
            None => AssignmentTargetMaybeDefault::from(target),
        };
        *it = AssignmentTargetProperty::new_assignment_target_property_property(
            property.span,
            key,
            binding,
            ast,
        );
    }

    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        walk_mut::walk_object_property(self, it);
        // `{ __proto__ }` has such a property, where `{ __proto__: value }` has a prototype.
        it.shorthand &= matches!(it.value, Expression::Identifier(_))
            || it.key.is_specific_static_name("__proto__");
    }
}

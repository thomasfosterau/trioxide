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
        AssignmentTarget, AssignmentTargetMaybeDefault, AssignmentTargetProperty,
        AssignmentTargetRest, BindingIdentifier, BindingPattern, BindingRestElement,
        CallExpression, Expression, ForStatementInit, ForStatementLeft, FormalParameterKind,
        FormalParameters, IdentifierName, IdentifierReference, ObjectProperty, Program,
        PropertyKey, SimpleAssignmentTarget, Statement, StaticMemberExpression,
        VariableDeclaration, VariableDeclarationKind, VariableDeclarator, WithStatement,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk_mut};
use oxc_semantic::{AstNodes, Scoping, SemanticBuilder};
use oxc_span::{GetSpan as _, SPAN};
use oxc_str::Ident;
use oxc_syntax::{node::NodeId, operator::AssignmentOperator, scope::ScopeId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{block_functions, parameter_scopes, scripts};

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
                Expression::Identifier(id) if id.name.starts_with(WITH) => objects.push(argument),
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

/// Replaces the `with` statements of a sloppy program.
pub fn lower<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let mut has_with = HasWith(false);
    has_with.visit_program(program);
    if !has_with.0 {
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
    let names: FxHashMap<ScopeId, Ident<'a>> = names.collect();
    block_functions::find(&mut scoping, &nodes, &scripts::scopes(&nodes));
    parameter_scopes::find(&mut scoping, &nodes);
    let (uses, declarations) = Finder {
        scoping: &scoping,
        nodes: &nodes,
        names: &names,
    }
    .find();
    drop(nodes);
    let mut lowering = Lowering {
        ast: AstBuilder::from_program(allocator, program),
        names,
        uses,
        declarations,
        hoisted: Vec::new(),
    };
    lowering.visit_program(program);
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
        uses: FxHashMap::default(),
        declarations,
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
                    let objects = self.objects(reference.scope_id(), |scope| {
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
    /// The names to look up.
    uses: FxHashMap<NodeId, Use<'a>>,
    /// The declarations that become assignments.
    declarations: FxHashSet<NodeId>,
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
        // A direct `eval` is one because of its name.
        if matches!(&it.callee, Expression::Identifier(id) if id.name == "eval") {
            self.visit_arguments(&mut it.arguments);
            return;
        }
        walk_mut::walk_call_expression(self, it);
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

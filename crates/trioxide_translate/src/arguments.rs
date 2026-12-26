//! `arguments` that a sloppy function assigns or declares, as a variable of its own.
//!
//! `function f() { arguments = 1; }` becomes
//! `function f() { var .arguments = arguments; .arguments = 1; }`, so that `arguments` only ever is
//! the object. `var arguments;` keeps the object as its value, and becomes the same. Where
//! parameters have default values, what those call `arguments` stays the object (ECMA-262 §10.2.11).
//!
//! What an arrow function or a block itself calls `arguments` keeps its name, and so does all that an
//! arrow function with a direct `eval` in it names, as the `eval` finds variables by their names.
//!
//! Outside of functions a script's `arguments` is a global variable, a property of the global object.

use oxc_allocator::Allocator;
use oxc_ast::{
    ast::{
        Argument, ArrowFunctionBody, ArrowFunctionExpression, AssignmentTarget,
        AssignmentTargetMaybeDefault, AssignmentTargetProperty, AssignmentTargetPropertyIdentifier,
        BindingIdentifier, BindingPattern, BlockStatement, CallExpression, Expression,
        FormalParameters, Function, IdentifierName, IdentifierReference, ObjectProperty, Program,
        PropertyKey, SimpleAssignmentTarget, Statement, VariableDeclaration,
        VariableDeclarationKind, VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::SPAN;
use oxc_str::Ident;
use oxc_syntax::scope::ScopeFlags;

use crate::{direct_evals, scripts};

/// What V8 calls it in errors is `arguments`, which is after the dot.
pub const OWN: &str = ".arguments";

/// Renames them. Only sloppy code has any.
pub fn lower<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let mut lowering = Lowering {
        ast: AstBuilder::from_program(allocator, program),
        is_renamed: false,
        is_global: false,
    };
    lowering.visit_program(program);
}

/// Finds out whether a function changes its `arguments`.
#[derive(Default)]
struct Finder {
    is_assigned: bool,
    is_declared: bool,
}

impl<'a> Visit<'a> for Finder {
    /// One declared in a block is a variable of the function too.
    fn visit_function(&mut self, it: &Function<'a>, _: ScopeFlags) {
        self.is_declared |= it.is_declaration() && has_name(it);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        if !has_own(it) {
            walk::walk_arrow_function_expression(self, it);
        }
    }

    fn visit_block_statement(&mut self, it: &BlockStatement<'a>) {
        if !it.body.iter().any(is_lexical) {
            walk::walk_block_statement(self, it);
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        self.is_assigned |= matches!(it, SimpleAssignmentTarget::AssignmentTargetIdentifier(id)
            if id.name == "arguments");
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.is_assigned |= it.binding.name == "arguments";
        walk::walk_assignment_target_property_identifier(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if it.kind.is_var() {
            let mut declarations = it.declarations.iter();
            self.is_declared |= declarations.any(|it| binds(&it.id));
        }
        walk::walk_variable_declaration(self, it);
    }
}

fn has_name(it: &Function<'_>) -> bool {
    it.id.as_ref().is_some_and(|id| id.name == "arguments")
}

fn binds(it: &BindingPattern<'_>) -> bool {
    let mut ids = it.get_binding_identifiers().into_iter();
    ids.any(|id| id.name == "arguments")
}

fn is_parameter(it: &FormalParameters<'_>) -> bool {
    let rest = it.rest.iter().map(|it| &it.rest.argument);
    let mut patterns = it.items.iter().map(|it| &it.pattern).chain(rest);
    patterns.any(binds)
}

/// Whether a statement declares `arguments` for the block that it's in.
fn is_lexical(it: &Statement<'_>) -> bool {
    match it {
        Statement::VariableDeclaration(it) => {
            !it.kind.is_var() && it.declarations.iter().any(|it| binds(&it.id))
        }
        Statement::ClassDeclaration(it) => it.id.as_ref().is_some_and(|id| id.name == "arguments"),
        _ => false,
    }
}

/// Whether a function has something else called `arguments`, so that there is no object.
fn has_other(it: &Function<'_>) -> bool {
    let mut statements = it.body.iter().flat_map(|it| &it.statements);
    is_parameter(&it.params)
        || statements.any(|it| {
            is_lexical(it) || matches!(it, Statement::FunctionDeclaration(it) if has_name(it))
        })
}

/// Whether a statement makes the object for what `eval` declares, which parameters use too.
pub fn makes_scope(it: &Statement<'_>) -> bool {
    let value = declarator(it).and_then(|it| it.init.as_ref());
    matches!(value, Some(Expression::CallExpression(call)) if direct_evals::makes_scope(call))
}

/// Whether a statement is a declaration that `lower` adds, for parameters too.
pub fn makes_own(it: &Statement<'_>) -> bool {
    matches!(it, Statement::VariableDeclaration(it) if !it.kind.is_var())
        && declarator(it).is_some_and(|it| it.id.get_identifier_name().is_some_and(|it| it == OWN))
}

fn declarator<'s, 'a>(it: &'s Statement<'a>) -> Option<&'s VariableDeclarator<'a>> {
    match it {
        Statement::VariableDeclaration(it) => it.declarations.first(),
        _ => None,
    }
}

/// Finds a direct `eval` in an arrow function, or `arguments` that it declares.
#[derive(Default)]
struct OwnFinder(bool);

impl<'a> Visit<'a> for OwnFinder {
    fn visit_function(&mut self, it: &Function<'a>, _: ScopeFlags) {
        self.0 |= it.is_declaration() && has_name(it);
    }

    /// Its variables are its own, but an `eval` in it sees those around it.
    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let mut evals = EvalFinder(false);
        evals.visit_arrow_function_expression(it);
        self.0 |= evals.0;
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.0 |= direct_evals::parts(it).is_some();
        walk::walk_call_expression(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        self.0 |= it.kind.is_var() && it.declarations.iter().any(|it| binds(&it.id));
        walk::walk_variable_declaration(self, it);
    }
}

struct EvalFinder(bool);

impl<'a> Visit<'a> for EvalFinder {
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.0 |= direct_evals::parts(it).is_some();
        walk::walk_call_expression(self, it);
    }
}

/// Whether `arguments` in an arrow function is its own, or may be.
fn has_own(it: &ArrowFunctionExpression<'_>) -> bool {
    let mut finder = OwnFinder(is_parameter(&it.params));
    if let ArrowFunctionBody::FunctionBody(body) = &it.body {
        finder.0 |= body.statements.iter().any(is_lexical);
    }
    walk::walk_arrow_function_expression(&mut finder, it);
    finder.0
}

struct Lowering<'a> {
    ast: AstBuilder<'a>,
    is_renamed: bool,
    /// Whether this is code of a script, and not of a function in it.
    is_global: bool,
}

impl<'a> Lowering<'a> {
    /// `globalThis` and `arguments`.
    fn global(&self) -> (Expression<'a>, IdentifierName<'a>) {
        (
            Expression::new_identifier(SPAN, "globalThis", &self.ast),
            IdentifierName::new(SPAN, "arguments", &self.ast),
        )
    }

    /// Visits something, where `arguments` may be a variable that keeps its name.
    fn scoped(&mut self, has_own: bool, visit: impl FnOnce(&mut Self)) {
        let outer = (self.is_renamed, self.is_global);
        if has_own {
            (self.is_renamed, self.is_global) = (false, false);
        }
        visit(self);
        (self.is_renamed, self.is_global) = outer;
    }
}

impl<'a> VisitMut<'a> for Lowering<'a> {
    fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
        if scripts::script(it).is_none() {
            walk_mut::walk_call_expression(self, it);
            return;
        }
        for argument in &mut it.arguments {
            if let Argument::FunctionExpression(it) = argument
                && let Some(body) = &mut it.body
            {
                let is_global = !body.statements.iter().any(is_lexical);
                let outer = std::mem::replace(&mut self.is_global, is_global);
                self.visit_function_body(body);
                self.is_global = outer;
            }
        }
    }

    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if self.is_global
            && let Expression::Identifier(id) = it
            && id.name == "arguments"
        {
            let (object, name) = self.global();
            *it = Expression::new_static_member_expression(SPAN, object, name, false, &self.ast);
        }
        walk_mut::walk_expression(self, it);
    }

    fn visit_simple_assignment_target(&mut self, it: &mut SimpleAssignmentTarget<'a>) {
        if self.is_global
            && let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it
            && id.name == "arguments"
        {
            let (object, name) = self.global();
            *it = SimpleAssignmentTarget::new_static_member_expression(
                SPAN, object, name, false, &self.ast,
            );
        }
        walk_mut::walk_simple_assignment_target(self, it);
    }

    /// `{ arguments = 1 } = …` names the property too.
    fn visit_assignment_target_property(&mut self, it: &mut AssignmentTargetProperty<'a>) {
        if (self.is_renamed || self.is_global)
            && let AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(id) = it
            && id.binding.name == "arguments"
        {
            let ast = &self.ast;
            let target = AssignmentTarget::new_assignment_target_identifier(SPAN, "arguments", ast);
            let target = match id.init.take() {
                Some(value) => AssignmentTargetMaybeDefault::new_assignment_target_with_default(
                    SPAN, target, value, ast,
                ),
                None => AssignmentTargetMaybeDefault::from(target),
            };
            let key = PropertyKey::new_static_identifier(SPAN, "arguments", ast);
            *it = AssignmentTargetProperty::new_assignment_target_property_property(
                SPAN, key, target, ast,
            );
        }
        walk_mut::walk_assignment_target_property(self, it);
    }

    fn visit_function(&mut self, it: &mut Function<'a>, _: ScopeFlags) {
        if self.is_renamed
            && it.is_declaration()
            && let Some(id) = &mut it.id
        {
            self.visit_binding_identifier(id);
        }
        let mut finder = Finder::default();
        if let Some(body) = &it.body
            && !has_other(it)
        {
            finder.visit_formal_parameters(&it.params);
            finder.visit_function_body(body);
        }
        let is_found = finder.is_assigned || finder.is_declared;
        let has_defaults = it.params.items.iter().any(|it| {
            it.initializer.is_some() || !matches!(it.pattern, BindingPattern::BindingIdentifier(_))
        });
        let outer = std::mem::replace(
            &mut self.is_renamed,
            is_found && !(finder.is_declared && has_defaults),
        );
        let is_global = std::mem::replace(&mut self.is_global, false);
        self.visit_formal_parameters(&mut it.params);
        self.is_renamed = is_found;
        if let Some(body) = &mut it.body {
            self.visit_function_body(body);
        }
        self.is_renamed = outer;
        self.is_global = is_global;
        if is_found && let Some(body) = &mut it.body {
            let ast = &self.ast;
            let id = BindingPattern::new_binding_identifier(SPAN, Ident::from(OWN), ast);
            let value = Expression::new_identifier(SPAN, Ident::from("arguments"), ast);
            let declarator = VariableDeclarator::new(SPAN, id, None, Some(value), false, ast);
            // Parameters with default values can use it too, see `makes_own`.
            let kind = if has_defaults && !finder.is_declared {
                VariableDeclarationKind::Let
            } else {
                VariableDeclarationKind::Var
            };
            let declaration =
                Statement::new_variable_declaration(SPAN, kind, [declarator], false, ast);
            // What an `eval` in the parameters declares comes first, see `direct_evals`.
            let scopes = body.statements.iter().take_while(|it| makes_scope(it));
            let place = scopes.count();
            body.statements.insert(place, declaration);
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &mut ArrowFunctionExpression<'a>) {
        let has_own = has_own(it);
        self.scoped(has_own, |this| {
            walk_mut::walk_arrow_function_expression(this, it);
        });
    }

    fn visit_block_statement(&mut self, it: &mut BlockStatement<'a>) {
        let has_own = it.body.iter().any(is_lexical);
        self.scoped(has_own, |this| walk_mut::walk_block_statement(this, it));
    }

    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        if self.is_renamed || self.is_global {
            it.shorthand = false;
        }
        walk_mut::walk_object_property(self, it);
    }

    fn visit_binding_identifier(&mut self, it: &mut BindingIdentifier<'a>) {
        if self.is_renamed && it.name == "arguments" {
            it.name = Ident::from(OWN);
        }
    }

    fn visit_identifier_reference(&mut self, it: &mut IdentifierReference<'a>) {
        if self.is_renamed && it.name == "arguments" {
            it.name = Ident::from(OWN);
        }
    }
}

//! Namespaces that export variables.
//!
//! `oxc_transformer` keeps an exported variable of a namespace as a variable and copies its
//! initial value to the namespace object, which is only right for a `const` that the same block
//! uses. TypeScript has no such variable: every use of `x` is `N.x`. This rewrites the program
//! that way before the transformer runs:
//!
//! ```ts
//! namespace N { export let x = 1; x++; }   // namespace N { N.x = 1; N.x++; }
//! namespace N { console.log(x); }          // namespace N { console.log(N.x); }
//! ```
//!
//! As in TypeScript's output, `x()` becomes `N.x()`, which passes `N` as `this`.

use oxc_allocator::{Allocator, ArenaBox, ArenaVec, TakeIn as _};
use oxc_ast::{
    ast::{
        AssignmentOperator, AssignmentTarget, AssignmentTargetMaybeDefault,
        AssignmentTargetProperty, BindingIdentifier, BindingPattern, Declaration,
        ExportDeclaration, Expression, Ident, IdentifierName, IdentifierReference, JSXElementName,
        ObjectProperty, Program, PropertyKey, SimpleAssignmentTarget, Statement,
        StaticMemberExpression, TSNamespaceDeclaration, TSNamespaceDeclarationBody,
        VariableDeclaration, VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_diagnostics::OxcDiagnostic;
use oxc_ecmascript::BoundNames as _;
use oxc_semantic::Scoping;
use oxc_span::{GetSpan as _, SPAN, Span};
use oxc_syntax::{scope::ScopeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

/// Rewrites uses of variables that namespaces export. Gives whether anything changed, in which
/// case `scoping` no longer matches `program`, and what can't be rewritten.
pub fn lower_namespace_variables<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    scoping: &Scoping,
) -> (bool, Vec<OxcDiagnostic>) {
    let has_namespace = program.body.iter().any(|statement| match statement {
        Statement::TSNamespaceDeclaration(it) => !it.declare,
        Statement::ExportDeclaration(it) => {
            matches!(&it.declaration, Declaration::TSNamespaceDeclaration(it) if !it.declare)
        }
        _ => false,
    });
    if !has_namespace {
        return (false, Vec::new());
    }
    let mut exports = Exports::default();
    exports.visit_program(program);
    let mut rewrite = Rewrite {
        ast: AstBuilder::from_program(allocator, program),
        scoping,
        exports,
        open: Vec::new(),
        is_changed: false,
        errors: Vec::new(),
    };
    rewrite.visit_program(program);
    (rewrite.is_changed, rewrite.errors)
}

/// What the program's namespaces export.
#[derive(Default)]
struct Exports<'a> {
    open: Vec<SymbolId>,
    /// The values each namespace exports, in any of its blocks.
    names: FxHashMap<SymbolId, FxHashSet<Ident<'a>>>,
    /// The exported variables that can change.
    variables: FxHashSet<SymbolId>,
}

impl<'a> Visit<'a> for Exports<'a> {
    fn visit_ts_namespace_declaration(&mut self, it: &TSNamespaceDeclaration<'a>) {
        if it.declare {
            return;
        }
        let symbol = it.id.symbol_id();
        if let TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) = &it.body {
            self.names.entry(symbol).or_default().insert(inner.id.name);
        }
        self.open.push(symbol);
        walk::walk_ts_namespace_declaration(self, it);
        self.open.pop();
    }

    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        if let Some(namespace) = self.open.last()
            && !it.declaration.declare()
            && !it.declaration.is_type()
        {
            let names = self.names.entry(*namespace).or_default();
            it.declaration.bound_names(&mut |id| {
                names.insert(id.name);
            });
            match &it.declaration {
                Declaration::VariableDeclaration(variables) if !variables.kind.is_const() => {
                    variables.bound_names(&mut |id| {
                        self.variables.insert(id.symbol_id());
                    });
                }
                Declaration::TSNamespaceDeclaration(inner) => {
                    names.insert(inner.id.name);
                }
                Declaration::TSEnumDeclaration(inner) => {
                    names.insert(inner.id.name);
                }
                _ => {}
            }
        }
        walk::walk_export_declaration(self, it);
    }
}

/// A namespace's block that is being visited.
#[derive(Clone, Copy)]
struct Open<'a> {
    name: Ident<'a>,
    symbol: SymbolId,
    scope: ScopeId,
}

struct Rewrite<'s, 'a> {
    ast: AstBuilder<'a>,
    scoping: &'s Scoping,
    exports: Exports<'a>,
    open: Vec<Open<'a>>,
    is_changed: bool,
    errors: Vec<OxcDiagnostic>,
}

impl<'a> Rewrite<'_, 'a> {
    /// The namespace whose property a reference is, unless it is a plain variable.
    fn namespace_of(&mut self, id: &IdentifierReference<'a>) -> Option<Ident<'a>> {
        let reference = self.scoping.get_reference(id.reference_id.get()?);
        let symbol = reference.symbol_id();
        let home = symbol.map(|symbol| self.scoping.symbol_scope_id(symbol));
        let mut found = None;
        for open in self.open.iter().rev() {
            let is_inside = home.is_some_and(|home| {
                self.scoping
                    .scope_ancestors(home)
                    .any(|scope| scope == open.scope)
            });
            if is_inside {
                if home == Some(open.scope)
                    && symbol.is_some_and(|symbol| self.exports.variables.contains(&symbol))
                {
                    found = Some(*open);
                }
                break;
            }
            if self
                .exports
                .names
                .get(&open.symbol)
                .is_some_and(|names| names.contains(&id.name))
            {
                found = Some(*open);
                break;
            }
        }
        let namespace = found?;
        if self
            .scoping
            .find_binding(reference.scope_id(), namespace.name)
            != Some(namespace.symbol)
        {
            self.errors.push(
                OxcDiagnostic::error(format!(
                    "`{}` is a property of the namespace `{}`, whose name means something else here",
                    id.name, namespace.name
                ))
                .with_help("Rename the inner variable")
                .with_label(id.span),
            );
            return None;
        }
        Some(namespace.name)
    }

    fn member(
        &self,
        namespace: Ident<'a>,
        name: Ident<'a>,
        span: Span,
    ) -> ArenaBox<'a, StaticMemberExpression<'a>> {
        StaticMemberExpression::boxed(
            span,
            Expression::new_identifier(SPAN, namespace, &self.ast),
            IdentifierName::new(span, name, &self.ast),
            false,
            &self.ast,
        )
    }

    /// `N.name = value;`
    fn assign(
        &self,
        namespace: Ident<'a>,
        id: &BindingIdentifier<'a>,
        value: Expression<'a>,
        span: Span,
    ) -> Statement<'a> {
        let member = self.member(namespace, id.name, id.span);
        let target = AssignmentTarget::StaticMemberExpression(member);
        let assignment = Expression::new_assignment_expression(
            span,
            AssignmentOperator::Assign,
            target,
            value,
            &self.ast,
        );
        Statement::new_expression_statement(span, assignment, &self.ast)
    }

    /// What `export let` and `export var` become.
    fn variables(
        &self,
        namespace: Ident<'a>,
        it: &mut VariableDeclaration<'a>,
        out: &mut ArenaVec<'a, Statement<'a>>,
    ) {
        for mut declarator in it.declarations.take_in(&self.ast) {
            let span = declarator.span;
            let Some(init) = declarator.init.take() else {
                continue;
            };
            if let BindingPattern::BindingIdentifier(id) = &declarator.id {
                out.push(self.assign(namespace, id, init, span));
                continue;
            }
            // The variables only pass the values on: nothing else refers to them.
            let mut ids = Vec::new();
            declarator
                .id
                .bound_names(&mut |id| ids.push((id.name, id.span)));
            declarator.init = Some(init);
            out.push(Statement::VariableDeclaration(VariableDeclaration::boxed(
                span,
                it.kind,
                [declarator],
                false,
                &self.ast,
            )));
            for (name, span) in ids {
                let id = BindingIdentifier::new(span, name, &self.ast);
                let value = Expression::new_identifier(span, name, &self.ast);
                out.push(self.assign(namespace, &id, value, span));
            }
        }
    }
}

impl<'a> VisitMut<'a> for Rewrite<'_, 'a> {
    fn visit_ts_namespace_declaration(&mut self, it: &mut TSNamespaceDeclaration<'a>) {
        if it.declare {
            return;
        }
        let namespace = Open {
            name: it.id.name,
            symbol: it.id.symbol_id(),
            scope: it.scope_id(),
        };
        self.open.push(namespace);
        walk_mut::walk_ts_namespace_declaration(self, it);
        self.open.pop();
        let TSNamespaceDeclarationBody::TSModuleBlock(block) = &mut it.body else {
            return;
        };
        let is_exported_variable = |statement: &Statement<'a>| {
            matches!(statement, Statement::ExportDeclaration(it)
                if matches!(&it.declaration, Declaration::VariableDeclaration(it)
                    if !it.kind.is_const() && !it.declare))
        };
        if !block.body.iter().any(is_exported_variable) {
            return;
        }
        self.is_changed = true;
        let mut body = ArenaVec::with_capacity_in(block.body.len(), &self.ast);
        for mut statement in block.body.take_in(&self.ast) {
            if is_exported_variable(&statement)
                && let Statement::ExportDeclaration(export) = &mut statement
                && let Declaration::VariableDeclaration(variables) = &mut export.declaration
            {
                self.variables(namespace.name, variables, &mut body);
            } else {
                body.push(statement);
            }
        }
        block.body = body;
    }

    /// The defaults in a pattern see the variables it declares, not the namespace.
    fn visit_variable_declarator(&mut self, it: &mut VariableDeclarator<'a>) {
        if matches!(it.id, BindingPattern::BindingIdentifier(_)) {
            walk_mut::walk_variable_declarator(self, it);
            return;
        }
        let mut names = Vec::new();
        it.id
            .bound_names(&mut |id| names.extend(id.symbol_id.get()));
        let own: Vec<SymbolId> = names
            .into_iter()
            .filter(|symbol| self.exports.variables.remove(symbol))
            .collect();
        self.visit_binding_pattern(&mut it.id);
        self.exports.variables.extend(own);
        if let Some(init) = &mut it.init {
            self.visit_expression(init);
        }
    }

    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if let Expression::Identifier(id) = it
            && let Some(namespace) = self.namespace_of(id)
        {
            self.is_changed = true;
            let member = self.member(namespace, id.name, id.span);
            *it = Expression::StaticMemberExpression(member);
            return;
        }
        walk_mut::walk_expression(self, it);
    }

    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        walk_mut::walk_object_property(self, it);
        it.shorthand &= matches!(it.value, Expression::Identifier(_));
    }

    fn visit_simple_assignment_target(&mut self, it: &mut SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it
            && let Some(namespace) = self.namespace_of(id)
        {
            self.is_changed = true;
            let member = self.member(namespace, id.name, id.span);
            *it = SimpleAssignmentTarget::StaticMemberExpression(member);
            return;
        }
        walk_mut::walk_simple_assignment_target(self, it);
    }

    /// `({ x } = value)` assigns `N.x`: `({ x: N.x } = value)`.
    fn visit_assignment_target_property(&mut self, it: &mut AssignmentTargetProperty<'a>) {
        if let AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) = it
            && let Some(namespace) = self.namespace_of(&property.binding)
        {
            self.is_changed = true;
            let (name, span) = (property.binding.name, property.binding.span);
            let member = self.member(namespace, name, span);
            let target = AssignmentTarget::StaticMemberExpression(member);
            let mut init = property.init.take();
            if let Some(init) = &mut init {
                self.visit_expression(init);
            }
            let target = match init {
                Some(init) => AssignmentTargetMaybeDefault::new_assignment_target_with_default(
                    property.span,
                    target,
                    init,
                    &self.ast,
                ),
                None => AssignmentTargetMaybeDefault::from(target),
            };
            let key = PropertyKey::new_static_identifier(span, name, &self.ast);
            *it = AssignmentTargetProperty::new_assignment_target_property_property(
                property.span,
                key,
                target,
                &self.ast,
            );
            return;
        }
        walk_mut::walk_assignment_target_property(self, it);
    }

    fn visit_jsx_element_name(&mut self, it: &mut JSXElementName<'a>) {
        if let JSXElementName::IdentifierReference(id) = it
            && self.namespace_of(id).is_some()
        {
            self.errors.push(
                OxcDiagnostic::error(
                    "a component that a namespace exports needs its full name here",
                )
                .with_label(it.span()),
            );
        }
        walk_mut::walk_jsx_element_name(self, it);
    }
}

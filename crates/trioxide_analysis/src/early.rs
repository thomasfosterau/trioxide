//! Which statements of a module can run code of others before those are reached: what stands
//! first may call functions declared further down.

use oxc_ast::ast::{
    Class, ClassElement, Declaration, ExportDefaultDeclarationKind, Expression, Statement,
    TSEnumDeclaration, UnaryOperator, VariableDeclaration, VariableDeclarationKind,
};
use oxc_semantic::ScopeFlags;
use oxc_span::GetSpan;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashSet;

use crate::world::Module;

/// The top-level statements of a module, and which of them name what others declare.
pub struct Statements {
    /// Where each ends.
    ends: Vec<u32>,
    /// The statements that declare what each one names.
    names: Vec<Vec<usize>>,
    /// Whether running each can't call any code.
    are_inert: Vec<bool>,
    /// Whether code can be reached without its name: a direct `eval`, or a script, whose
    /// functions others can call.
    is_open: bool,
}

impl Statements {
    pub fn new(module: &Module<'_>) -> Self {
        let body = &module.program.body;
        let scoping = module.semantic.scoping();
        let root = scoping.root_scope_id();
        let mut it = Self {
            ends: body.iter().map(|statement| statement.span().end).collect(),
            names: vec![Vec::new(); body.len()],
            are_inert: body.iter().map(is_inert).collect(),
            is_open: !module.program.source_type.is_module()
                || scoping.scope_flags(root).contains(ScopeFlags::DirectEval),
        };
        for symbol in scoping.iter_bindings_in(root) {
            let mut declared = vec![it.of(scoping.symbol_span(symbol).start)];
            let others = scoping.symbol_redeclarations(symbol).iter();
            declared.extend(others.map(|other| it.of(other.span.start)));
            for reference in scoping.get_resolved_references(symbol) {
                let from = it.of(module.kind(reference.node_id()).span().start);
                it.names[from].extend(&declared);
            }
        }
        it
    }

    /// The statement at an offset.
    fn of(&self, offset: u32) -> usize {
        let index = self.ends.partition_point(|&end| end <= offset);
        index.min(self.ends.len().saturating_sub(1))
    }

    /// Whether every read of the enum that statement `index` declares comes after it: none is in
    /// a statement that runs first, or in one that such a statement can call code of.
    pub fn is_read_later(&self, module: &Module<'_>, index: usize, symbol: SymbolId) -> bool {
        let mut runs: FxHashSet<usize> = FxHashSet::default();
        // Its own members can call code too.
        let mut pending: Vec<usize> = (0..=index).filter(|&it| !self.are_inert[it]).collect();
        if pending.is_empty() {
            return true;
        }
        if self.is_open {
            return false;
        }
        while let Some(next) = pending.pop() {
            if runs.insert(next) {
                pending.extend(&self.names[next]);
            }
        }
        let references = module.semantic.scoping().get_resolved_references(symbol);
        let mut from = references.map(|it| self.of(module.kind(it.node_id()).span().start));
        from.all(|statement| statement == index || !runs.contains(&statement))
    }
}

/// Whether running a statement at a module's top level can't call any code.
fn is_inert(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::ImportDeclaration(_)
        | Statement::FunctionDeclaration(_)
        | Statement::TSTypeAliasDeclaration(_)
        | Statement::TSInterfaceDeclaration(_)
        | Statement::EmptyStatement(_)
        | Statement::ExportNamedDeclaration(_)
        | Statement::ExportFromDeclaration(_) => true,
        Statement::ExportDefaultDeclaration(export) => match &export.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(_)
            | ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => true,
            ExportDefaultDeclarationKind::ClassDeclaration(class) => class_is_inert(class),
            _ => false,
        },
        Statement::ExportDeclaration(export) => declaration_is_inert(&export.declaration),
        Statement::ClassDeclaration(class) => class_is_inert(class),
        Statement::TSEnumDeclaration(declaration) => enum_is_inert(declaration),
        Statement::VariableDeclaration(declaration) => variables_are_inert(declaration),
        _ => false,
    }
}

fn declaration_is_inert(declaration: &Declaration<'_>) -> bool {
    match declaration {
        Declaration::FunctionDeclaration(_)
        | Declaration::TSTypeAliasDeclaration(_)
        | Declaration::TSInterfaceDeclaration(_) => true,
        Declaration::ClassDeclaration(class) => class_is_inert(class),
        Declaration::TSEnumDeclaration(declaration) => enum_is_inert(declaration),
        Declaration::VariableDeclaration(declaration) => variables_are_inert(declaration),
        _ => false,
    }
}

/// A parent, decorators, calculated names and static values can all run code.
fn class_is_inert(class: &Class<'_>) -> bool {
    class.declare
        || class.heritage.is_none()
            && class.decorators.is_empty()
            && class.body.body.iter().all(|element| match element {
                ClassElement::MethodDefinition(it) => {
                    !it.key.is_computed()
                        && it.decorators.is_empty()
                        && it
                            .value
                            .params
                            .items
                            .iter()
                            .all(|it| it.decorators.is_empty())
                }
                ClassElement::PropertyDefinition(it) => {
                    !it.key.is_computed()
                        && it.decorators.is_empty()
                        && (!it.r#static || it.value.as_ref().is_none_or(expression_is_inert))
                }
                ClassElement::TSIndexSignature(_) => true,
                _ => false,
            })
}

fn enum_is_inert(declaration: &TSEnumDeclaration<'_>) -> bool {
    let mut members = declaration.body.members.iter();
    declaration.declare || members.all(|it| it.initializer.as_ref().is_none_or(expression_is_inert))
}

fn variables_are_inert(declaration: &VariableDeclaration<'_>) -> bool {
    let is_disposed = matches!(
        declaration.kind,
        VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing
    );
    declaration.declare
        || !is_disposed
            && declaration.declarations.iter().all(|declarator| {
                matches!(
                    declarator.id,
                    oxc_ast::ast::BindingPattern::BindingIdentifier(_)
                ) && declarator.init.as_ref().is_none_or(expression_is_inert)
            })
}

fn expression_is_inert(expression: &Expression<'_>) -> bool {
    match expression.without_parentheses() {
        Expression::UnaryExpression(unary) => {
            unary.operator == UnaryOperator::UnaryNegation && is_literal(&unary.argument)
        }
        Expression::TemplateLiteral(template) => template.expressions.is_empty(),
        Expression::BigIntLiteral(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_) => true,
        other => is_literal(other),
    }
}

/// Whether an expression is a literal that isn't an object.
pub fn is_literal(expression: &Expression<'_>) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::NumericLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
    )
}

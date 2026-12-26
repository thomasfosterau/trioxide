//! Classes that a variable of a module holds, as declarations.
//!
//! `const C = class { … };` becomes `class C { … }`, as only declarations can be structs. Bundlers
//! write the classes of a program as `var C = class { … };`, which gives `undefined` before it
//! runs, where a class would throw: [`had_no_dead_zone`] tells those apart. This is only done where
//! nothing else can tell the difference.

use oxc_allocator::{Allocator, ArenaBox, ArenaVec, GetAllocator as _, TakeIn as _};
use oxc_ast::{
    ast::{
        ArrowFunctionExpression, AssignmentTargetPropertyIdentifier, BindingPattern, Class,
        ClassElement, ClassType, Declaration, Expression, Function, IdentifierReference, Program,
        SimpleAssignmentTarget, Statement, VariableDeclaration, VariableDeclarationKind,
        VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::Scoping;
use oxc_span::SPAN;
use oxc_str::Ident;
use oxc_syntax::{reference::Reference, scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::FxHashSet;

/// Whether a class was the value of a `var`. No class is abstract without its types.
pub fn had_no_dead_zone(it: &Class<'_>) -> bool {
    it.r#abstract
}

/// Turns the variables at the top of a program that only ever hold a class into declarations.
pub fn declare<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let mut declarations = program.body.iter().filter_map(declaration);
    if !declarations.any(|it| it.declarations.iter().any(|it| class(it).is_some())) {
        return;
    }
    let scoping = trioxide_js::rebuild_scoping(program);
    let ast = AstBuilder::from_program(allocator, program);
    let mut body = Vec::new();
    for statement in program.body.take_in(&ast) {
        let is_split = declaration(&statement).is_some_and(|it| {
            let mut declarators = it.declarations.iter();
            declarators.any(|it| can_declare(it, &scoping))
        });
        if !is_split {
            body.push(statement);
            continue;
        }
        let (it, is_exported) = match statement {
            Statement::VariableDeclaration(it) => (it, false),
            Statement::ExportDeclaration(it) => match it.unbox().declaration {
                Declaration::VariableDeclaration(it) => (it, true),
                _ => continue,
            },
            _ => continue,
        };
        let it = it.unbox();
        for mut declarator in it.declarations {
            let span = declarator.span;
            let class = can_declare(&declarator, &scoping).then(|| declarator.init.take());
            let declaration = match (class.flatten(), &declarator.id) {
                (
                    Some(Expression::ClassExpression(mut class)),
                    BindingPattern::BindingIdentifier(id),
                ) => {
                    class.r#type = ClassType::ClassDeclaration;
                    class.r#abstract = it.kind.is_var();
                    class.id = Some((**id).clone());
                    Declaration::ClassDeclaration(class)
                }
                _ => {
                    Declaration::new_variable_declaration(span, it.kind, [declarator], false, &ast)
                }
            };
            body.push(if is_exported {
                Statement::new_export_declaration(span, declaration, &ast)
            } else {
                Statement::from(declaration)
            });
        }
    }
    program.body = ArenaVec::from_iter_in(body, &ast.allocator());
}

/// Gives classes that are assigned something else a variable of their own, as `let C = class C { … }`
/// has: inside of a class its name always means the class (ECMA-262 §15.7.14).
pub fn separate<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let mut found = FindAssigned::default();
    found.visit_program(program);
    if !found.is_found {
        return;
    }
    let scoping = trioxide_js::rebuild_scoping(program);
    let ast = AstBuilder::from_program(allocator, program);
    Separate { scoping, ast }.visit_program(program);
}

/// Finds out whether a class may be assigned something, by the names alone.
#[derive(Default)]
struct FindAssigned<'a> {
    classes: FxHashSet<Ident<'a>>,
    assigned: FxHashSet<Ident<'a>>,
    is_found: bool,
}

impl<'a> Visit<'a> for FindAssigned<'a> {
    fn visit_program(&mut self, it: &Program<'a>) {
        walk::walk_program(self, it);
        self.is_found = !self.classes.is_disjoint(&self.assigned);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        if it.r#type == ClassType::ClassDeclaration {
            self.classes.extend(it.id.as_ref().map(|id| id.name));
        }
        walk::walk_class(self, it);
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it {
            self.assigned.insert(id.name);
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.assigned.insert(it.binding.name);
        walk::walk_assignment_target_property_identifier(self, it);
    }
}

struct Separate<'a> {
    scoping: Scoping,
    ast: AstBuilder<'a>,
}

impl<'a> Separate<'a> {
    /// Whether code outside of a class assigns its variable, and code in it uses that.
    fn is_separate(&self, class: &Class<'a>) -> bool {
        let symbol = class.id.as_ref().and_then(|id| id.symbol_id.get());
        let (Some(symbol), Some(scope)) = (symbol, class.scope_id.get()) else {
            return false;
        };
        let is_inside = |reference: &Reference| {
            let mut around = self.scoping.scope_ancestors(reference.scope_id());
            around.any(|it| it == scope)
        };
        let mut references = self.scoping.get_resolved_references(symbol);
        class.decorators.is_empty()
            && references.any(|it| it.is_write() && !is_inside(it))
            && self.scoping.get_resolved_references(symbol).any(is_inside)
    }

    fn variable(&self, mut class: ArenaBox<'a, Class<'a>>) -> Option<Declaration<'a>> {
        class.r#type = ClassType::ClassExpression;
        let name = class.id.as_ref()?.name;
        let (span, ast) = (class.span, &self.ast);
        let id = BindingPattern::new_binding_identifier(SPAN, name, ast);
        let value = Some(Expression::ClassExpression(class));
        let variable = VariableDeclarator::new(span, id, None, value, false, ast);
        let kind = VariableDeclarationKind::Let;
        Some(Declaration::new_variable_declaration(
            span,
            kind,
            [variable],
            false,
            ast,
        ))
    }
}

impl<'a> VisitMut<'a> for Separate<'a> {
    fn visit_declaration(&mut self, it: &mut Declaration<'a>) {
        walk_mut::walk_declaration(self, it);
        if matches!(it, Declaration::ClassDeclaration(class) if self.is_separate(class))
            && let Declaration::ClassDeclaration(class) = it.take_in(&self.ast)
            && let Some(variable) = self.variable(class)
        {
            *it = variable;
        }
    }

    fn visit_statement(&mut self, it: &mut Statement<'a>) {
        walk_mut::walk_statement(self, it);
        if matches!(it, Statement::ClassDeclaration(class) if self.is_separate(class))
            && let Statement::ClassDeclaration(class) = it.take_in(&self.ast)
            && let Some(variable) = self.variable(class)
        {
            *it = Statement::from(variable);
        }
    }
}

/// The variables that a statement at the top of a program declares.
fn declaration<'e, 'a>(it: &'e Statement<'a>) -> Option<&'e VariableDeclaration<'a>> {
    match it {
        Statement::VariableDeclaration(it) => Some(it),
        Statement::ExportDeclaration(it) => match &it.declaration {
            Declaration::VariableDeclaration(it) => Some(it),
            _ => None,
        },
        _ => None,
    }
}

/// The class that a variable starts with, unless it is called something else.
fn class<'e, 'a>(it: &'e VariableDeclarator<'a>) -> Option<(SymbolId, &'e Class<'a>)> {
    let BindingPattern::BindingIdentifier(id) = &it.id else {
        return None;
    };
    let Some(Expression::ClassExpression(class)) = &it.init else {
        return None;
    };
    let is_own = class.id.as_ref().is_none_or(|it| it.name == id.name);
    (is_own && class.decorators.is_empty()).then_some((id.symbol_id.get()?, class))
}

fn can_declare(it: &VariableDeclarator<'_>, scoping: &Scoping) -> bool {
    class(it).is_some_and(|(symbol, class)| {
        let mut finder = Finder {
            scoping,
            symbol,
            is_found: false,
        };
        if class.id.is_none() {
            finder.visit_class(class);
        }
        !finder.is_found
            && !scoping.symbol_is_mutated(symbol)
            && scoping.symbol_redeclarations(symbol).is_empty()
    })
}

/// Finds out whether a class without a name uses its variable while it is evaluated. A
/// declaration has a variable of its own for that.
struct Finder<'s> {
    scoping: &'s Scoping,
    symbol: SymbolId,
    is_found: bool,
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let reference = it.reference_id.get();
        let symbol = reference.and_then(|it| self.scoping.get_reference(it).symbol_id());
        self.is_found |= symbol == Some(self.symbol);
    }

    fn visit_class_element(&mut self, it: &ClassElement<'a>) {
        match it {
            ClassElement::PropertyDefinition(it) if !it.r#static => {
                self.visit_property_key(&it.key);
            }
            ClassElement::AccessorProperty(it) if !it.r#static => self.visit_property_key(&it.key),
            it => walk::walk_class_element(self, it),
        }
    }

    // These run later.
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
}

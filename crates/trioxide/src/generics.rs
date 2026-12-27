//! The classes and functions of a program that have type parameters.

use oxc_allocator::Allocator;
use oxc_ast::StaticPropertyName;
use oxc_ast::ast::{
    Class, Expression, Function, MethodDefinition, PropertyDefinition, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::FxHashSet;
use trioxide_project::Module;

/// Their names, which are all that the JS passes keep of them.
pub(crate) fn names(modules: &[Module]) -> FxHashSet<String> {
    let mut finder = Finder::default();
    for module in modules.iter().filter(|it| it.source_type.is_typescript()) {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &module.source, module.source_type).parse();
        finder.visit_program(&parsed.program);
    }
    finder.names
}

#[derive(Default)]
struct Finder {
    names: FxHashSet<String>,
}

/// Whether an expression is a function or class with type parameters.
fn is_generic(it: Option<&Expression<'_>>) -> bool {
    match it.map(Expression::get_inner_expression) {
        Some(Expression::ArrowFunctionExpression(it)) => it.type_parameters.is_some(),
        Some(Expression::FunctionExpression(it)) => it.type_parameters.is_some(),
        Some(Expression::ClassExpression(it)) => it.type_parameters.is_some(),
        _ => false,
    }
}

impl<'a> Visit<'a> for Finder {
    fn visit_class(&mut self, it: &Class<'a>) {
        if let (Some(id), Some(_)) = (&it.id, &it.type_parameters) {
            self.names.insert(id.name.to_string());
        }
        walk::walk_class(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if let (Some(id), Some(_)) = (&it.id, &it.type_parameters) {
            self.names.insert(id.name.to_string());
        }
        walk::walk_function(self, it, flags);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if is_generic(it.init.as_ref()) {
            let names = it.id.get_binding_identifiers().into_iter();
            self.names.extend(names.map(|it| it.name.to_string()));
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        if it.r#static && it.value.type_parameters.is_some() {
            self.names.extend(
                it.key
                    .name()
                    .and_then(StaticPropertyName::into_cow_str)
                    .map(String::from),
            );
        }
        walk::walk_method_definition(self, it);
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        if it.r#static && is_generic(it.value.as_ref()) {
            self.names.extend(
                it.key
                    .name()
                    .and_then(StaticPropertyName::into_cow_str)
                    .map(String::from),
            );
        }
        walk::walk_property_definition(self, it);
    }
}

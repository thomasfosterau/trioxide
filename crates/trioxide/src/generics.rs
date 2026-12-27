//! The classes and functions of a program that have type parameters, take values of any type, or
//! have no types at all.

use oxc_allocator::Allocator;
use oxc_ast::StaticPropertyName;
use oxc_ast::ast::{
    Class, Expression, FormalParameters, Function, MethodDefinition, PropertyDefinition,
    TSAnyKeyword, TSType, TSUnknownKeyword, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::FxHashSet;
use trioxide_project::Module;

/// Their names, which are all that the JS passes keep of them.
pub(crate) fn names(modules: &[Module]) -> FxHashSet<String> {
    let mut finder = Finder::default();
    for module in modules {
        finder.is_untyped = module.source_type.is_javascript();
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &module.source, module.source_type).parse();
        finder.visit_program(&parsed.program);
    }
    finder.names
}

#[derive(Default)]
struct Finder {
    /// Whether nothing says what could be of any type, as in JavaScript.
    is_untyped: bool,
    names: FxHashSet<String>,
}

impl Finder {
    /// Whether an expression is a function or class with type parameters, or could be one.
    fn is_generic(&self, it: Option<&Expression<'_>>) -> bool {
        match it.map(Expression::get_inner_expression) {
            Some(Expression::ArrowFunctionExpression(it)) => {
                it.type_parameters.is_some() || self.takes_any(&it.params)
            }
            Some(Expression::FunctionExpression(it)) => {
                it.type_parameters.is_some() || self.takes_any(&it.params)
            }
            Some(Expression::ClassExpression(it)) => {
                it.type_parameters.is_some() || self.is_untyped
            }
            _ => false,
        }
    }

    fn takes_any(&self, it: &FormalParameters<'_>) -> bool {
        if self.is_untyped {
            return it.parameters_count() > 0;
        }
        let mut parameters = it.items.iter();
        parameters.any(|it| {
            let ty = it.type_annotation.as_ref();
            ty.is_some_and(|it| has_any(&it.type_annotation))
        })
    }
}

/// Whether a parameter's type has `any` or `unknown` in it, unless it is that of a function.
/// Functions of all types become one kind of closure anyway.
pub(crate) fn has_any(it: &TSType<'_>) -> bool {
    if matches!(it, TSType::TSFunctionType(_)) {
        return false;
    }
    let mut finder = AnyFinder(false);
    finder.visit_ts_type(it);
    finder.0
}

struct AnyFinder(bool);

impl Visit<'_> for AnyFinder {
    fn visit_ts_any_keyword(&mut self, _: &TSAnyKeyword) {
        self.0 = true;
    }

    fn visit_ts_unknown_keyword(&mut self, _: &TSUnknownKeyword) {
        self.0 = true;
    }
}

impl<'a> Visit<'a> for Finder {
    fn visit_class(&mut self, it: &Class<'a>) {
        if let Some(id) = &it.id
            && (self.is_untyped || it.type_parameters.is_some())
        {
            self.names.insert(id.name.to_string());
        }
        walk::walk_class(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if let Some(id) = &it.id
            && (it.type_parameters.is_some() || self.takes_any(&it.params))
        {
            self.names.insert(id.name.to_string());
        }
        walk::walk_function(self, it, flags);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if self.is_generic(it.init.as_ref()) {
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
        if it.r#static && self.is_generic(it.value.as_ref()) {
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

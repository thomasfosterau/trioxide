//! The types that Node's own modules declare.
//!
//! No checker looks at those modules, so what they declare is taken as it is written: a parameter
//! or variable is of a class, a Number, a String or a Boolean, or it is `undefined` or `null`. It is
//! written into the variable's name, where [`declared`](crate::declared) reads it. Values that come
//! from a program are of any type, so what a program can call declares none for those.

use oxc_allocator::Allocator;
use oxc_ast::{
    ast::{
        BindingIdentifier, BindingPattern, FormalParameter, IdentifierReference, Program, TSType,
        TSTypeAnnotation, TSTypeName, VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::Scoping;
use oxc_span::SourceType;
use oxc_str::Ident;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashMap;

use crate::declared::{instance_name, typed_name};

/// Writes what the variables of a module are declared to be into their names, and makes the module
/// JavaScript.
pub fn note<'a>(allocator: &'a Allocator, program: &mut Program<'a>, scoping: &Scoping) {
    let mut finder = Finder::default();
    finder.visit_program(program);
    let names = finder.names.into_iter();
    let ast = AstBuilder::from_program(allocator, program);
    let names = names.map(|(symbol, name)| (symbol, Ident::from_str_in(&name, &ast)));
    Renamer {
        scoping,
        names: names.collect(),
    }
    .visit_program(program);
    program.source_type = SourceType::mjs();
}

#[derive(Default)]
struct Finder {
    names: FxHashMap<SymbolId, String>,
}

impl Finder {
    fn declare(&mut self, pattern: &BindingPattern<'_>, ty: Option<&TSTypeAnnotation<'_>>) {
        if let BindingPattern::BindingIdentifier(id) = pattern
            && let Some(symbol) = id.symbol_id.get()
            && let Some(name) = ty.and_then(|it| described(&id.name, &it.type_annotation))
        {
            self.names.insert(symbol, name);
        }
    }
}

impl<'a> Visit<'a> for Finder {
    fn visit_formal_parameter(&mut self, it: &FormalParameter<'a>) {
        self.declare(&it.pattern, it.type_annotation.as_deref());
        walk::walk_formal_parameter(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        self.declare(&it.id, it.type_annotation.as_deref());
        walk::walk_variable_declarator(self, it);
    }
}

/// The name of a variable of this type.
fn described(name: &str, ty: &TSType<'_>) -> Option<String> {
    match ty {
        TSType::TSNumberKeyword(_) => Some(typed_name(name, 'n')),
        TSType::TSStringKeyword(_) => Some(typed_name(name, 's')),
        TSType::TSBooleanKeyword(_) => Some(typed_name(name, 'b')),
        TSType::TSTypeReference(it) => match &it.type_name {
            TSTypeName::IdentifierReference(class) => Some(instance_name(name, &class.name)),
            _ => None,
        },
        _ => None,
    }
}

struct Renamer<'s, 'a> {
    scoping: &'s Scoping,
    names: FxHashMap<SymbolId, Ident<'a>>,
}

impl<'a> VisitMut<'a> for Renamer<'_, 'a> {
    fn visit_formal_parameter(&mut self, it: &mut FormalParameter<'a>) {
        it.type_annotation = None;
        walk_mut::walk_formal_parameter(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &mut VariableDeclarator<'a>) {
        it.type_annotation = None;
        walk_mut::walk_variable_declarator(self, it);
    }

    fn visit_binding_identifier(&mut self, it: &mut BindingIdentifier<'a>) {
        let symbol = it.symbol_id.get();
        if let Some(name) = symbol.and_then(|it| self.names.get(&it)) {
            it.name = *name;
        }
    }

    fn visit_identifier_reference(&mut self, it: &mut IdentifierReference<'a>) {
        let reference = it.reference_id.get();
        let symbol = reference.and_then(|it| self.scoping.get_reference(it).symbol_id());
        if let Some(name) = symbol.and_then(|it| self.names.get(&it)) {
            it.name = *name;
        }
    }
}

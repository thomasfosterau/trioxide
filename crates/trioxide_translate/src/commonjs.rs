//! TypeScript's syntax for `CommonJS` modules, `export = value` and `import x = require("m")`,
//! as imports and exports of ECMAScript modules.
//!
//! The value of `export =` becomes the module's default export, which is also what importing
//! such a module's default gives with `esModuleInterop`. `import x = require("m")` becomes an
//! import, so `m` runs before this module rather than at the declaration.

use oxc_allocator::{Allocator, ArenaVec};
use oxc_ast::{
    ast::{
        ExportDefaultDeclarationKind, ImportDeclarationSpecifier, Program, Statement,
        TSModuleReference,
    },
    builder::AstBuilder,
};
use oxc_span::Span;

/// What a module had of `CommonJS`.
#[derive(Debug, Default)]
pub struct CommonJs {
    /// Whether its exports are the value of an `export =`.
    pub has_export_assignment: bool,
    /// The default imports that stand for `import x = require("m")`.
    pub required: Vec<Span>,
}

/// Rewrites the `CommonJS` syntax of a module.
pub fn lower<'a>(allocator: &'a Allocator, program: &mut Program<'a>) -> CommonJs {
    let ast = AstBuilder::from_program(allocator, program);
    let mut found = CommonJs::default();
    let mut exported = None;
    let mut body = ArenaVec::with_capacity_in(program.body.len(), &allocator);
    for statement in program.body.drain(..) {
        match statement {
            Statement::TSExportAssignment(it) => {
                let it = it.unbox();
                found.has_export_assignment = true;
                exported = Some(Statement::new_export_default_declaration(
                    it.span,
                    ExportDefaultDeclarationKind::from(it.expression),
                    &ast,
                ));
            }
            Statement::TSImportEqualsDeclaration(it)
                if matches!(
                    it.module_reference,
                    TSModuleReference::ExternalModuleReference(_)
                ) =>
            {
                let it = it.unbox();
                let TSModuleReference::ExternalModuleReference(reference) = it.module_reference
                else {
                    unreachable!("the guard checks this");
                };
                found.required.push(it.id.span);
                let specifier = ImportDeclarationSpecifier::new_import_default_specifier(
                    it.id.span, it.id, &ast,
                );
                body.push(Statement::new_import_declaration(
                    it.span,
                    Some(ArenaVec::from_value_in(specifier, &allocator)),
                    reference.unbox().expression,
                    None,
                    None,
                    it.import_kind,
                    &ast,
                ));
            }
            statement => body.push(statement),
        }
    }
    // The assignment takes effect once the rest of the module has run, as in TypeScript's output.
    body.extend(exported);
    program.body = body;
    found
}

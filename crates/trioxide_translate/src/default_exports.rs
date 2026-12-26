//! `export default x;` of a variable that never changes, as `export { x as default };`.
//!
//! Importing it is then the same as importing the variable, so that a class is only used as a
//! value where the program does so. The same goes for the modules that `import * as x` imports.

use oxc_allocator::Allocator;
use oxc_ast::{
    ast::{
        ExportDefaultDeclarationKind, ExportSpecifier, ImportDeclarationSpecifier,
        ImportOrExportKind, ModuleExportName, Program, Statement,
    },
    builder::AstBuilder,
};
use oxc_semantic::Scoping;
use oxc_syntax::symbol::{SymbolFlags, SymbolId};

/// Changes the default export of a program.
pub fn name<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let Some(index) = program.body.iter().position(is_variable) else {
        return;
    };
    let scoping = trioxide_js::rebuild_scoping(program);
    let ast = AstBuilder::from_program(allocator, program);
    let Statement::ExportDefaultDeclaration(it) = &program.body[index] else {
        return;
    };
    let ExportDefaultDeclarationKind::Identifier(id) = &it.declaration else {
        return;
    };
    let symbol = id.reference_id.get();
    let symbol = symbol.and_then(|it| scoping.get_reference(it).symbol_id());
    if !symbol.is_some_and(|it| is_constant(&scoping, it) || is_namespace(program, it)) {
        return;
    }
    let (span, name) = (it.span, id.name);
    let specifier = ExportSpecifier::new(
        span,
        ModuleExportName::new_identifier_reference(id.span, name, &ast),
        ModuleExportName::new_identifier_name(id.span, "default", &ast),
        ImportOrExportKind::Value,
        &ast,
    );
    program.body[index] =
        Statement::new_export_named_declaration(span, [specifier], ImportOrExportKind::Value, &ast);
}

fn is_variable(it: &Statement<'_>) -> bool {
    matches!(it, Statement::ExportDefaultDeclaration(it)
        if matches!(it.declaration, ExportDefaultDeclarationKind::Identifier(_)))
}

/// Whether a variable of the module has the same value wherever using it doesn't throw.
fn is_constant(scoping: &Scoping, symbol: SymbolId) -> bool {
    let flags = scoping.symbol_flags(symbol);
    let is_early = flags.intersects(SymbolFlags::FunctionScopedVariable) && !flags.is_function();
    !flags.is_import()
        && !is_early
        && !scoping.symbol_is_mutated(symbol)
        && scoping.symbol_redeclarations(symbol).is_empty()
}

/// Whether a variable is the `x` of `import * as x`.
fn is_namespace(program: &Program<'_>, symbol: SymbolId) -> bool {
    program.body.iter().any(|it| {
        let Statement::ImportDeclaration(it) = it else {
            return false;
        };
        it.phase.is_none()
            && it.specifiers.iter().flatten().any(|it| {
                matches!(it, ImportDeclarationSpecifier::ImportNamespaceSpecifier(it)
                    if it.local.symbol_id.get() == Some(symbol))
            })
    })
}

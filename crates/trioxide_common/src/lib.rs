//! Vocabulary shared by every trioxide crate.
//!
//! This crate sits at the bottom of the workspace so that the stream-owned crates (types,
//! analysis, JS passes, partitioner, WASM driver) can exchange ids, diagnostics and
//! decision-log records without depending on each other or on the facade.
//!
//! - [`ModuleId`], [`NodeRef`], [`SymbolRef`]: global identities across the module graph.
//! - [`Diagnostic`]: a serialisable, span-carrying error or warning.
//! - [`log`]: the decision log behind `trioxide explain` (PLAN §2 step 8).

mod diagnostic;
mod ids;
pub mod log;
mod path;
mod serde_span;
pub mod sloppy;

pub use diagnostic::{Diagnostic, Label, Severity};
pub use ids::{ModuleId, NodeRef, SymbolRef};
use oxc_ast::ast::{Expression, ImportExpression, ObjectPropertyKind};
pub use oxc_span::Span;
pub use oxc_syntax::{node::NodeId, symbol::SymbolId};
pub use path::relative_path;

/// The values of the import attribute `type` that say how a module is made of a file.
pub const IMPORT_TYPES: [&str; 3] = ["bytes", "json", "text"];

/// The export that has a module's source object (`[[ModuleSource]]`), which `import source` imports.
/// JavaScript modules have no such object, so only modules made for other kinds have the export.
pub const MODULE_SOURCE: &str = "[[ModuleSource]]";

/// The specifier that stands for an import with the attribute `type`. The same specifier without
/// it is another module.
pub fn typed_specifier(kind: &str, specifier: &str) -> String {
    format!("{kind}:{specifier}")
}

/// The attribute `type` that an `import()` with options has, if its options say so. What else they
/// may give is only right for the kind of file.
pub fn import_call_type(it: &ImportExpression<'_>, specifier: &str) -> Option<&'static str> {
    fn property<'e, 'a>(it: &'e Expression<'a>, name: &str) -> Option<&'e Expression<'a>> {
        let Expression::ObjectExpression(object) = it else {
            return None;
        };
        object.properties.iter().find_map(|it| match it {
            ObjectPropertyKind::ObjectProperty(it) if it.key.is_specific_static_name(name) => {
                Some(&it.value)
            }
            _ => None,
        })
    }
    let options = it.options.as_ref()?;
    let written = property(options, "with").and_then(|it| property(it, "type"));
    if let Some(Expression::StringLiteral(kind)) = written {
        let mut known = IMPORT_TYPES.into_iter();
        return known.find(|it| kind.value.as_str() == Some(it));
    }
    let extension = std::path::Path::new(specifier).extension()?;
    (extension == "json").then_some("json")
}

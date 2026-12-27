//! The ends of functions that TypeScript knows are never reached.
//!
//! ```ts
//! function reduce(state: State, action: Action): State {
//!     switch (action.type) {
//!         case "add": return { ...state, count: state.count + 1 };
//!         case "clear": return empty;
//!     }
//! }
//! ```
//!
//! This only type checks because there are no other actions. Nothing after the types are gone says
//! so, and the function would seem to return `undefined` too. This adds a `throw` there.

use oxc_ast::{
    AstKind,
    ast::{FunctionBody, Statement, TSTypeAnnotation},
};
use oxc_span::{GetSpan as _, Span};
use trioxide_common::ModuleId;
use trioxide_project::Module;
use trioxide_types::TypeOracle;

use crate::text_edits::{Edit, apply, read};

const THROW: &str = "\nthrow new TypeError(\"This value isn't one of its type\");\n";

/// The sources of the modules that change, by their places. For programs with `strictNullChecks`.
pub(crate) fn declare(oracle: &mut dyn TypeOracle, modules: &[Module]) -> Vec<(usize, String)> {
    let mut changed = Vec::new();
    for (place, module) in modules.iter().enumerate() {
        if !module.source_type.is_typescript() || !module.source.contains("switch") {
            continue;
        }
        let found = read(module, |semantic, _| {
            let nodes = semantic.nodes().iter();
            nodes
                .filter_map(|node| match node.kind() {
                    AstKind::Function(it) if !it.r#async && !it.generator => {
                        end(it.return_type.as_deref(), it.body.as_deref())
                    }
                    AstKind::ArrowFunctionExpression(it) if !it.r#async => {
                        end(it.return_type.as_deref(), it.body.as_function_body())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        let edits: Vec<Edit> = found
            .into_iter()
            .filter(|(returned, _)| is_a_value(oracle, module.id, *returned))
            .map(|(_, end)| Edit::insert(end, THROW.to_owned()))
            .collect();
        if !edits.is_empty() {
            let whole = Span::new(0, u32::try_from(module.source.len()).unwrap_or(u32::MAX));
            changed.push((place, apply(&module.source, whole, edits)));
        }
    }
    changed
}

/// Where the type is that a function is declared to return, and where its body ends, if that is
/// after a `switch` that could seem to do nothing.
fn end(
    returned: Option<&TSTypeAnnotation<'_>>,
    body: Option<&FunctionBody<'_>>,
) -> Option<(Span, u32)> {
    let (returned, body) = (returned?, body?);
    let Statement::SwitchStatement(last) = body.statements.last()? else {
        return None;
    };
    let is_open = last.cases.iter().all(|it| it.test.is_some());
    is_open.then(|| (returned.type_annotation.span(), body.span.end - 1))
}

/// Whether a function that returns this has to return something.
fn is_a_value(oracle: &mut dyn TypeOracle, module: ModuleId, returned: Span) -> bool {
    let flags = oracle.type_flags_at(module, returned);
    // `void` counts as one that can be `undefined`.
    flags.is_some_and(|it| !(it.any || it.unknown || it.nullable || it.generic))
}

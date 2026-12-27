//! `{ __proto__ }` as `{ ["__proto__"]: __proto__ }`.
//!
//! The first makes a property like any other. Once the variable has another name or is replaced by
//! its value it would be `{ __proto__: value }` though, which sets the prototype. JavaScript output
//! does the same after its types are gone, which is too late for what changes sources.

use oxc_ast::ast::ObjectProperty;
use oxc_ast_visit::{Visit, walk};
use trioxide_project::Module;

use crate::text_edits::{Edit, apply, read};

const NAME: &str = "__proto__";

/// The sources of the modules that change, by their places.
pub(crate) fn declare(modules: &[Module]) -> Vec<(usize, String)> {
    let modules = modules.iter().enumerate();
    modules
        .filter(|(_, module)| module.source.contains(NAME))
        .filter_map(|(place, module)| {
            let mut found = Shorthands { edits: Vec::new() };
            let whole = read(module, |semantic, _| {
                let program = semantic.nodes().program();
                found.visit_program(program);
                program.span
            });
            let is_changed = !found.edits.is_empty();
            is_changed.then(|| (place, apply(&module.source, whole, found.edits)))
        })
        .collect()
}

struct Shorthands {
    edits: Vec<Edit>,
}

impl<'a> Visit<'a> for Shorthands {
    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand && it.key.is_specific_static_name(NAME) {
            let text = format!("[\"{NAME}\"]: ");
            self.edits.push(Edit::insert(it.span.start, text));
        }
        walk::walk_object_property(self, it);
    }
}

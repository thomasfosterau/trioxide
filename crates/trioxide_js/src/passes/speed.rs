//! What the speed passes (PLAN §4 passes 5, 8, 11 and 12) share: rebuilding the scoping
//! without losing node ids, fresh readable names, and the island checks.
//!
//! The speed passes run at the end of the foundation group, on the facts the build computed.
//! Each rewrites the AST directly and then rebuilds the scoping with [`rescope`], which keeps
//! the node ids of the nodes it kept, so the next pass still gets facts about them (nodes a
//! pass made get ids the analysis never saw and answer `Unknown`).
//!
//! New bindings must not change what any reference means, and DCE counts a reference inside a
//! declaration's span as the declaration's own (a self-reference), so nodes the passes make
//! for a binding's uses never get a span inside that binding's declaration.

use oxc_allocator::ArenaVec;
use oxc_ast::{
    AstKind,
    ast::{Expression, Program},
    builder::AstBuilder,
};
use oxc_ast_visit::Visit;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::GetSpan;
use oxc_syntax::{scope::ScopeId, symbol::SymbolId};
use rustc_hash::FxHashSet;
use trioxide_common::{NodeId, NodeRef};

use crate::Keep;

/// Rebuilds `program`'s scoping, keeping every node's id, so facts keep answering for the nodes
/// passes kept. Nodes without an id (clones) get ones past every id in use, which no fact has.
///
/// Unlike [`rebuild_scoping`](crate::rebuild_scoping), this doesn't build the node store:
/// that renumbers the program.
pub fn rescope(program: &Program<'_>) -> Scoping {
    SemanticBuilder::new()
        .with_enum_eval(true)
        .build(program)
        .semantic
        .into_scoping()
}

/// Clears every node id under a node (a clone), so it gets ids of its own and has no facts.
pub struct ForgetIds;

impl<'a> Visit<'a> for ForgetIds {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        kind.set_node_id(NodeId::DUMMY);
    }
}

/// Picks names for new bindings that no reference can confuse with another binding.
pub struct Namer {
    /// Names given out so far, and globals the module reads: never reused.
    taken: FxHashSet<String>,
}

impl Namer {
    /// A namer for a module with `scoping`.
    pub fn new(scoping: &Scoping) -> Self {
        Self {
            taken: scoping
                .root_unresolved_references()
                .keys()
                .map(ToString::to_string)
                .collect(),
        }
    }

    /// A name based on `base` for a new binding in `scope`: not bound in `scope`, its ancestors
    /// or its descendants, not a global the module reads, not reserved, and not given out
    /// before. So no existing reference starts resolving to it, and every reference made to it
    /// from inside `scope` reaches it. `base`, else `base_1`, `base_2`, ….
    pub fn fresh(&mut self, base: &str, scope: ScopeId, scoping: &Scoping) -> String {
        self.fresh_replacing(base, scope, scoping, None)
    }

    /// [`fresh`](Self::fresh), where the binding `replaced` (which the new one takes over,
    /// references and all) doesn't count as taking its name.
    pub fn fresh_replacing(
        &mut self,
        base: &str,
        scope: ScopeId,
        scoping: &Scoping,
        replaced: Option<SymbolId>,
    ) -> String {
        let base = sanitize(base);
        let other = |symbol: SymbolId| Some(symbol) != replaced;
        let free = |name: &str, taken: &FxHashSet<String>| {
            !taken.contains(name)
                && !oxc_syntax::keyword::is_reserved_keyword_or_global_object(name)
                && !matches!(
                    name,
                    "arguments" | "eval" | "let" | "static" | "yield" | "await"
                )
                && scoping
                    .find_binding(scope, name.into())
                    .is_none_or(|symbol| !other(symbol))
                && !scoping.iter_bindings().any(|(inner, bindings)| {
                    bindings.get(name).is_some_and(|&symbol| other(symbol))
                        && scoping.scope_is_descendant_of(inner, scope)
                })
        };
        let mut name = base.clone();
        let mut counter = 1;
        while !free(&name, &self.taken) {
            name = format!("{base}_{counter}");
            counter += 1;
        }
        self.taken.insert(name.clone());
        name
    }
}

/// `text` as an identifier: other characters become `_`, and a leading digit gets a `_`.
fn sanitize(text: &str) -> String {
    let mut name: String = text
        .chars()
        .map(|c| {
            if c == '$' || c == '_' || c.is_ascii_alphanumeric() {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert(0, '_');
    }
    name
}

/// `value`, ready to initialise a new binding without taking its name: an anonymous function
/// or class (`() => 1`) gets the name of the binding it is assigned to (`NamedEvaluation`, even
/// through parentheses), so it becomes `(0, () => 1)`, which keeps its own empty name.
pub fn unnamed<'a>(value: Expression<'a>, ast: &AstBuilder<'a>) -> Expression<'a> {
    if !is_anonymous(&value) {
        return value;
    }
    let span = value.span();
    let zero = Expression::new_numeric_literal(span, 0.0, None, ast);
    let sequence =
        Expression::new_sequence_expression(span, ArenaVec::from_iter_in([zero, value], ast), ast);
    Expression::new_parenthesized_expression(span, sequence, ast)
}

/// Whether `value` is an anonymous function or class definition, which takes the name of a
/// binding it initialises or is assigned to. Sees through parentheses and TypeScript's
/// `as`, `satisfies`, `!` and `<T>`, which type stripping removes.
pub fn is_anonymous(value: &Expression<'_>) -> bool {
    value
        .get_inner_expression()
        .is_anonymous_function_definition()
}

/// Whether the function `unit` must stay as written: it is compiled into a WASM island (or
/// forced into one by `"use wasm"` / `@trioxide wasm`, which `forced` says).
pub fn is_island(keep: &Keep, unit: Option<NodeRef>, forced: bool) -> bool {
    forced || unit.is_some_and(|unit| keep.functions.contains(&unit))
}

#[cfg(test)]
mod tests {
    use oxc_allocator::CloneIn;

    use super::*;

    #[test]
    fn rescoping_keeps_ids_and_gives_clones_unseen_ones() {
        #[derive(Default)]
        struct Ids(Vec<NodeId>);
        impl<'a> Visit<'a> for Ids {
            fn enter_node(&mut self, kind: AstKind<'a>) {
                self.0.push(kind.node_id());
            }
        }
        let ids = |program: &Program<'_>| {
            let mut ids = Ids::default();
            ids.visit_program(program);
            ids.0
        };
        let allocator = oxc_allocator::Allocator::default();
        let mut program = oxc_parser::Parser::new(
            &allocator,
            "const x = f(1) + 2; g(x);",
            oxc_span::SourceType::ts(),
        )
        .parse()
        .program;
        crate::rebuild_scoping(&program);
        let before = ids(&program);
        let numbered: Vec<_> = (0..before.len()).map(NodeId::new).collect();
        assert_eq!(
            before, numbered,
            "numbered in traversal order, as facts are"
        );

        let clone = program.body[1].clone_in(&allocator);
        program.body.push(clone);
        rescope(&program);
        let after = ids(&program);
        let (kept, cloned) = after.split_at(before.len());
        assert_eq!(kept, before);
        assert!(cloned.iter().all(|id| id.index() >= before.len()));
        let unique: FxHashSet<_> = cloned.iter().collect();
        assert_eq!(unique.len(), cloned.len());
    }

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize("x"), "x");
        assert_eq!(sanitize("0"), "_0");
        assert_eq!(sanitize("foo-bar"), "foo_bar");
        assert_eq!(sanitize(""), "_");
    }
}

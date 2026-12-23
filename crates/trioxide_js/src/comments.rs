//! Which node each comment is printed with.

use oxc_ast::{AstKind, CommentPlacement, ast::Program};
use oxc_ast_visit::Visit;
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::NodeId;

/// Gives each leading comment whose node a rewrite removed to the outermost node that now
/// starts where the comment was attached, if there is one.
///
/// A comment is printed with the node it belongs to and goes when that node does. But a pass
/// that replaces code (a call by its result, a `for…of` by a `for`) gives the new node the old
/// one's span, and the comment is about both.
pub fn adopt(program: &Program<'_>) {
    #[derive(Default)]
    struct Nodes<'a> {
        ids: FxHashSet<NodeId>,
        starts: FxHashMap<u32, AstKind<'a>>,
    }
    impl<'a> Visit<'a> for Nodes<'a> {
        fn enter_node(&mut self, kind: AstKind<'a>) {
            self.ids.insert(kind.node_id());
            if !matches!(kind, AstKind::Program(_)) {
                self.starts.entry(kind.span().start).or_insert(kind);
            }
        }
    }
    if program.comments.is_empty() {
        return;
    }
    let mut nodes = Nodes::default();
    nodes.visit_program(program);
    for comment in &program.comments {
        let is_owned = comment
            .node_id
            .get()
            .is_some_and(|owner| nodes.ids.contains(&owner));
        if is_owned || comment.placement != CommentPlacement::Leading {
            continue;
        }
        if let Some(kind) = nodes.starts.get(&comment.attached_to) {
            if kind.node_id() == NodeId::DUMMY {
                kind.set_node_id(program.next_node_id.next_id());
            }
            comment.node_id.set(Some(kind.node_id()));
        }
    }
}

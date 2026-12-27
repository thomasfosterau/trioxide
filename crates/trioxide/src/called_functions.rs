//! Names for functions that are called where they are written.
//!
//! ```js
//! const price = (() => { switch (kind) { … } })();
//! ```
//! becomes
//! ```js
//! const called$f0 = () => { switch (kind) { … } };
//! const price = called$f0();
//! ```
//!
//! Making a function has no effects, so it can come before the statement. The translation then has
//! what it knows of functions that only calls use: they need no object. This comes after the JS
//! passes, which know the types of the parameters from the call.

use oxc_ast::{
    AstKind,
    ast::{CallExpression, Expression, WithStatement},
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Semantic;
use oxc_span::{GetSpan as _, Span};
use trioxide_project::Module;

use crate::text_edits::{Edit, apply, read};

/// What ends the names that this makes.
const MADE: &str = "$f";

/// The sources of the modules that change, by their places.
pub(crate) fn declare(modules: &[Module]) -> Vec<(usize, String)> {
    let mut changed = Vec::new();
    for (place, module) in modules.iter().enumerate() {
        let source = &*module.source;
        if !source.contains(")(") || source.contains(MADE) {
            continue;
        }
        let edits = read(module, |semantic, body| {
            let mut namer = Namer {
                semantic,
                source,
                edits: Vec::new(),
                made: 0,
            };
            for statement in body {
                namer.visit_statement(statement);
            }
            namer.edits
        });
        if !edits.is_empty() {
            let end = u32::try_from(source.len()).unwrap_or(u32::MAX);
            changed.push((place, apply(source, Span::new(0, end), edits)));
        }
    }
    changed
}

struct Namer<'s, 'n> {
    semantic: &'s Semantic<'n>,
    source: &'s str,
    edits: Vec<Edit>,
    made: usize,
}

impl Namer<'_, '_> {
    /// The statement that a call is in, and whether other statements can be before it. `None` if
    /// it could run more often than that, or has variables of its own that the function can use.
    fn statement(&self, call: &CallExpression<'_>) -> Option<(Span, bool)> {
        let nodes = self.semantic.nodes();
        let mut at = call.node_id.get();
        loop {
            let parent = nodes.parent_id(at);
            match nodes.kind(parent) {
                AstKind::Program(_)
                | AstKind::FunctionBody(_)
                | AstKind::BlockStatement(_)
                | AstKind::StaticBlock(_) => return Some((nodes.kind(at).span(), true)),
                AstKind::IfStatement(it) if it.test.span() != nodes.kind(at).span() => {
                    return Some((nodes.kind(at).span(), false));
                }
                AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::Class(_)
                | AstKind::ForStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::DoWhileStatement(_)
                | AstKind::SwitchCase(_)
                | AstKind::LabeledStatement(_)
                | AstKind::CatchClause(_) => return None,
                _ => at = parent,
            }
        }
    }

    fn name(&mut self, call: &CallExpression<'_>) -> Option<()> {
        let function = call.callee.without_parentheses();
        let Expression::ArrowFunctionExpression(arrow) = function else {
            return None;
        };
        // Bundlers write enums and namespaces as calls with `Name || (Name = {})`.
        let is_plain = call.arguments.iter().all(|it| {
            it.as_expression().is_some_and(|it| {
                !matches!(
                    it.get_inner_expression(),
                    Expression::LogicalExpression(_) | Expression::AssignmentExpression(_)
                )
            })
        });
        if arrow.r#async || call.optional || !is_plain {
            return None;
        }
        let (statement, is_in_list) = self.statement(call)?;
        let name = format!("called{MADE}{}", self.made);
        self.made += 1;
        // With what is named in there.
        let inside = self.edits.iter();
        let inside = inside.filter(|it| function.span().contains_inclusive(it.span));
        let text = apply(self.source, function.span(), inside.cloned().collect());
        let callee = call.callee.span();
        // What comes before the statement can be at the same place.
        self.edits.retain(|it| {
            !callee.contains_inclusive(it.span)
                || it.span.is_empty() && it.span.start == callee.start
        });
        self.edits.push(Edit {
            span: callee,
            text: name.clone(),
        });
        let open = if is_in_list { "" } else { "{ " };
        let declared = format!("{open}const {name} = {text};\n");
        self.edits.push(Edit::insert(statement.start, declared));
        if !is_in_list {
            self.edits
                .push(Edit::insert(statement.end, " }".to_owned()));
        }
        Some(())
    }
}

impl<'a> Visit<'a> for Namer<'_, '_> {
    /// Every name in the statement can be a property of the object, for the function's code and
    /// for the call.
    fn visit_with_statement(&mut self, it: &WithStatement<'a>) {
        self.visit_expression(&it.object);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        walk::walk_call_expression(self, it);
        let _ = self.name(it);
    }
}

//! Which optional parts of the runtime a program needs.

use oxc_ast::{AstKind, ast::Expression};
use oxc_semantic::AstNodes;
use oxc_span::GetSpan;

/// The runtime's features, each with the data it brings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    intl: bool,
    names: bool,
}

impl Features {
    /// What a module may need. `Intl` counts wherever it is written, since `globalThis.Intl` and
    /// `globalThis["Intl"]` are the same object.
    pub fn of(nodes: &AstNodes<'_>) -> Self {
        let mut own = Self::default();
        for node in nodes.iter() {
            let name = match node.kind() {
                AstKind::IdentifierReference(it) => &*it.name,
                AstKind::IdentifierName(it) => &*it.name,
                AstKind::BindingIdentifier(it) => &*it.name,
                AstKind::StringLiteral(it) => it.value.as_str().unwrap_or_default(),
                AstKind::CallExpression(call) => {
                    own.intl |= !call.arguments.is_empty()
                        && matches!(
                            call.callee.without_parentheses(),
                            Expression::StaticMemberExpression(member)
                                if matches!(
                                    &*member.property.name,
                                    "toLocaleLowerCase" | "toLocaleString" | "toLocaleUpperCase"
                                )
                        );
                    continue;
                }
                _ => continue,
            };
            match name {
                "localeCompare" => own.intl = true,
                "DisplayNames" => own.names = true,
                "Intl" => {
                    own.intl = true;
                    own.names |= !is_member_access(nodes, node);
                }
                _ => {}
            }
        }
        own
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            intl: self.intl || other.intl,
            names: self.names || other.names,
        }
    }

    /// The names of the runtime's Cargo features.
    pub fn list(self) -> Vec<&'static str> {
        let mut list = Vec::new();
        if self.intl {
            list.push("intl");
            if self.names {
                list.push("intl-names");
            }
        }
        list
    }
}

/// Whether `Intl` is only used for a member that is written out, as in `Intl.NumberFormat`. The
/// names of the members that need more are looked for on their own.
fn is_member_access(nodes: &AstNodes<'_>, intl: &oxc_semantic::AstNode<'_>) -> bool {
    let mut span = intl.kind().span();
    for parent in nodes.ancestor_kinds(intl.id()) {
        match parent {
            // `Intl` is the property in `globalThis.Intl`.
            AstKind::StaticMemberExpression(member) if member.property.span == span => {}
            AstKind::StaticMemberExpression(member) => return member.object.span() == span,
            AstKind::TSQualifiedName(_) => return true,
            _ => return false,
        }
        span = parent.span();
    }
    false
}

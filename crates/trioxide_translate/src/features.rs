//! Which optional parts of the runtime a program needs.

use oxc_ast::{AstKind, ast::Expression};
use oxc_semantic::AstNodes;
use oxc_span::GetSpan;

/// The runtime's features, each with the data it brings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    intl: bool,
    dates: bool,
    names: bool,
    temporal: bool,
    /// Whether `toLocaleString` is written, which formats what `Temporal` makes.
    locale_string: bool,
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
                    if !call.arguments.is_empty()
                        && let Expression::StaticMemberExpression(member) =
                            call.callee.without_parentheses()
                    {
                        match &*member.property.name {
                            "toLocaleLowerCase" | "toLocaleUpperCase" => own.intl = true,
                            // Its receiver may be a date.
                            "toLocaleString" | "toLocaleDateString" | "toLocaleTimeString" => {
                                own.intl = true;
                                own.dates = true;
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                _ => continue,
            };
            match name {
                "localeCompare" => own.intl = true,
                "DateTimeFormat" => own.dates = true,
                "DisplayNames" => own.names = true,
                "toLocaleString" => own.locale_string = true,
                "Temporal" | "toTemporalInstant" => own.temporal = true,
                "Intl" => {
                    own.intl = true;
                    let is_whole = !is_member_access(nodes, node);
                    own.dates |= is_whole;
                    own.names |= is_whole;
                }
                _ => {}
            }
        }
        own
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            intl: self.intl || other.intl,
            dates: self.dates || other.dates,
            names: self.names || other.names,
            temporal: self.temporal || other.temporal,
            locale_string: self.locale_string || other.locale_string,
        }
    }

    /// The names of the runtime's Cargo features.
    pub fn list(self) -> Vec<&'static str> {
        let mut list = Vec::new();
        let formats_temporal = self.temporal && self.locale_string;
        if self.intl || formats_temporal {
            list.push("intl");
            if self.dates || formats_temporal {
                list.push("intl-dates");
            }
            if self.names {
                list.push("intl-names");
            }
        }
        if self.temporal {
            list.push("temporal");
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

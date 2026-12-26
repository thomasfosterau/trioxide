//! Which optional parts of the runtime a program needs.

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression, MemberExpression},
};
use oxc_semantic::AstNodes;
use oxc_span::GetSpan;

/// The runtime's features, each with the data it brings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    intl: bool,
    dates: bool,
    names: bool,
    /// Running code from strings.
    /// Whether it can run code from strings.
    pub interpret: bool,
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
                "eval" | "ShadowRealm" => own.interpret = true,
                "Function" => own.interpret |= can_make_functions(nodes, node),
                // `AsyncFunction` and the like only have a name as this.
                "constructor" => own.interpret |= is_constructor_of_functions(nodes, node),
                "Temporal" | "toTemporalInstant" => own.temporal = true,
                "Intl" => {
                    own.intl = true;
                    let is_whole = !is_member_access(nodes, node);
                    own.dates |= is_whole;
                    own.names |= is_whole;
                }
                "toLocaleString" => own.locale_string = true,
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
            interpret: self.interpret || other.interpret,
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
        if self.interpret {
            list.push("interpret");
        }
        if self.temporal {
            list.push("temporal");
        }
        list
    }
}

/// Whether `Function` may be called, or used as a value that is called somewhere else.
fn can_make_functions(nodes: &AstNodes<'_>, function: &oxc_semantic::AstNode<'_>) -> bool {
    let span = function.kind().span();
    if matches!(function.kind(), AstKind::StringLiteral(_)) {
        // `typeof x === "Function"` and names of classes.
        return matches!(
            nodes.parent_kind(function.id()),
            AstKind::ComputedMemberExpression(_)
        );
    }
    match nodes.parent_kind(function.id()) {
        // `x instanceof Function`, `Function === x`.
        AstKind::BinaryExpression(_)
        | AstKind::TSTypeReference(_)
        | AstKind::UnaryExpression(_) => false,
        // `{f: Function}`, but not `{Function: 1}`.
        AstKind::ObjectProperty(it) => it.value.span() == span,
        AstKind::StaticMemberExpression(member) if member.object.span() == span => {
            member.property.name == "constructor"
        }
        // The runtime knows this one.
        AstKind::CallExpression(call) => !returns_this(&call.arguments),
        AstKind::NewExpression(it) => !returns_this(&it.arguments),
        _ => true,
    }
}

fn returns_this(arguments: &[Argument<'_>]) -> bool {
    matches!(arguments, [Argument::StringLiteral(body)]
    if body.value.as_str().is_some_and(|it| {
        it.trim().trim_end_matches(';').trim_end() == "return this"
    }))
}

/// Whether this is the `constructor` of a function, or of its prototype.
fn is_constructor_of_functions(
    nodes: &AstNodes<'_>,
    constructor: &oxc_semantic::AstNode<'_>,
) -> bool {
    let AstKind::StaticMemberExpression(member) = nodes.parent_kind(constructor.id()) else {
        return false;
    };
    match member.object.without_parentheses() {
        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_) => true,
        Expression::CallExpression(call) => {
            let is_function = |it: &Argument<'_>| {
                matches!(
                    it.as_expression().map(Expression::without_parentheses),
                    Some(
                        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
                    )
                )
            };
            let callee = call.callee.as_member_expression();
            callee
                .and_then(MemberExpression::static_property_name)
                .is_some_and(|name| name == "getPrototypeOf")
                && call.arguments.first().is_some_and(is_function)
        }
        _ => false,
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

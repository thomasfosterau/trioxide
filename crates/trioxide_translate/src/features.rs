//! Which optional parts of the runtime a program needs.

use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentTarget, Expression, MemberExpression, ObjectPropertyKind, PropertyKey,
        StaticMemberExpression,
    },
};
use oxc_semantic::{AstNodes, Scoping};
use oxc_span::GetSpan;
use oxc_syntax::operator::BinaryOperator;
use rustc_hash::FxHashSet;

/// The runtime's features, each with the data it brings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    intl: bool,
    dates: bool,
    names: bool,
    /// Running code from strings.
    /// Whether it can run code from strings.
    pub interpret: bool,
    /// Whether it asks sloppy functions for what called them, or for the arguments of their calls.
    pub callers: bool,
    /// Whether it uses the source text of functions.
    pub source: bool,
    temporal: bool,
    /// Whether `toLocaleString` is written, which formats what `Temporal` makes.
    locale_string: bool,
}

impl Features {
    /// What a module may need. `Intl` counts wherever it is written, since `globalThis.Intl` and
    /// `globalThis["Intl"]` are the same object.
    ///
    /// Only the functions of sloppy code have a `caller` and `arguments`.
    pub fn of(nodes: &AstNodes<'_>, scoping: &Scoping, is_sloppy: bool) -> Self {
        let mut own = Self::default();
        let functions = function_names(nodes);
        let mut has_text = false;
        for node in nodes.iter() {
            own.source |= makes_text(nodes, scoping, node.kind());
            let name = match node.kind() {
                AstKind::IdentifierReference(it) => &*it.name,
                AstKind::IdentifierName(it) => &*it.name,
                AstKind::BindingIdentifier(it) => &*it.name,
                AstKind::StringLiteral(it) => {
                    let text = it.value.as_str().unwrap_or_default();
                    // It may be code, which is only run if there is an interpreter.
                    has_text |= text.contains("caller");
                    text
                }
                AstKind::StaticMemberExpression(member) => {
                    own.callers |= is_sloppy && reads_call(member, &functions);
                    continue;
                }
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
        own.callers |= own.interpret && has_text;
        // Code that can make functions from texts is likely to use those of functions.
        own.source |= own.interpret;
        own
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            intl: self.intl || other.intl,
            dates: self.dates || other.dates,
            names: self.names || other.names,
            interpret: self.interpret || other.interpret,
            callers: self.callers || other.callers,
            source: self.source || other.source,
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
        if self.source && !self.interpret {
            list.push("source");
        }
        if self.callers {
            list.push("callers");
        }
        if self.temporal {
            list.push("temporal");
        }
        list
    }
}

/// The names of variables and properties whose values are functions where they get them.
fn function_names<'n>(nodes: &'n AstNodes<'_>) -> FxHashSet<&'n str> {
    let is_function = |it: &Expression<'_>| {
        matches!(
            it.without_parentheses(),
            Expression::FunctionExpression(_)
                | Expression::ArrowFunctionExpression(_)
                | Expression::ClassExpression(_)
        )
    };
    let names = nodes.iter().filter_map(|node| match node.kind() {
        AstKind::Function(it) => it.id.as_ref().map(|id| &*id.name),
        AstKind::Class(it) => it.id.as_ref().map(|id| &*id.name),
        AstKind::VariableDeclarator(it) if it.init.as_ref().is_some_and(is_function) => {
            Some(&*it.id.get_binding_identifier()?.name)
        }
        AstKind::ObjectProperty(it) if is_function(&it.value) => match &it.key {
            PropertyKey::StaticIdentifier(id) => Some(&*id.name),
            _ => None,
        },
        AstKind::AssignmentExpression(it) if is_function(&it.right) => match &it.left {
            AssignmentTarget::StaticMemberExpression(it) => Some(&*it.property.name),
            AssignmentTarget::AssignmentTargetIdentifier(it) => Some(&*it.name),
            _ => None,
        },
        _ => None,
    });
    names.collect()
}

/// Whether this makes a String of a function, as far as the code shows it.
fn makes_text(nodes: &AstNodes<'_>, scoping: &Scoping, node: AstKind<'_>) -> bool {
    let is_function = |it: &Expression<'_>| is_function(it, nodes, scoping);
    match node {
        AstKind::CallExpression(it) => match it.callee.without_parentheses() {
            Expression::StaticMemberExpression(callee) => {
                callee.property.name == "toString"
                    && it.arguments.is_empty()
                    && is_function(&callee.object)
            }
            Expression::Identifier(callee) => {
                let argument = it.arguments.first().and_then(Argument::as_expression);
                callee.name == "String" && argument.is_some_and(is_function)
            }
            _ => false,
        },
        AstKind::BinaryExpression(it) => {
            it.operator == BinaryOperator::Addition
                && (is_function(&it.left) || is_function(&it.right))
        }
        AstKind::TemplateLiteral(it) => it.expressions.iter().any(is_function),
        AstKind::ObjectProperty(it) => it.key.as_expression().is_some_and(is_function),
        _ => false,
    }
}

/// Whether a value is a function that is written there, or a variable declared as one.
fn is_function(it: &Expression<'_>, nodes: &AstNodes<'_>, scoping: &Scoping) -> bool {
    let is_literal = |it: &Expression<'_>| {
        matches!(
            it.without_parentheses(),
            Expression::FunctionExpression(_)
                | Expression::ArrowFunctionExpression(_)
                | Expression::ClassExpression(_)
        )
    };
    let holds = |property: &ObjectPropertyKind<'_>, name: &str| {
        matches!(property, ObjectPropertyKind::ObjectProperty(it)
            if it.key.static_name().is_some_and(|key| key == name) && is_literal(&it.value))
    };
    match it.without_parentheses() {
        Expression::Identifier(id) => {
            let reference = id.reference_id.get();
            let symbol = reference.and_then(|it| scoping.get_reference(it).symbol_id());
            let declaration = symbol.map(|it| nodes.kind(scoping.symbol_declaration(it)));
            match declaration {
                Some(AstKind::Function(_) | AstKind::Class(_)) => true,
                Some(AstKind::VariableDeclarator(it)) => it.init.as_ref().is_some_and(is_literal),
                _ => false,
            }
        }
        Expression::StaticMemberExpression(it) => match it.object.without_parentheses() {
            Expression::ObjectExpression(object) => {
                let name = &*it.property.name;
                object.properties.iter().any(|it| holds(it, name))
            }
            _ => false,
        },
        other => is_literal(other),
    }
}

/// Whether this reads the `caller` or the `arguments` of a function. Other objects often have
/// `arguments` too, such as the nodes of syntax trees.
fn reads_call(member: &StaticMemberExpression<'_>, functions: &FxHashSet<&str>) -> bool {
    match &*member.property.name {
        "caller" => true,
        "arguments" => match member.object.without_parentheses() {
            Expression::Identifier(it) => functions.contains(&*it.name),
            Expression::StaticMemberExpression(it) => {
                functions.contains(&*it.property.name) || it.property.name == "callee"
            }
            _ => false,
        },
        _ => false,
    }
}

/// Whether `Function` may be called, or used as a value that is called somewhere else.
pub fn can_make_functions(nodes: &AstNodes<'_>, function: &oxc_semantic::AstNode<'_>) -> bool {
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

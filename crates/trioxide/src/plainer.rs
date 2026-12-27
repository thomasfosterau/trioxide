//! Other ways to write what programs do, whose types are plainer.
//!
//! ```ts
//! return { ...state, data: action.data, ...(!action.manual && { error: null }) };
//! ```
//!
//! What this spreads is an object or `false`, so no struct could have it. But this is one of two
//! objects whose properties are known, `!action.manual ? { ...state, data: action.data, error:
//! null } : { ...state, data: action.data }`.
//!
//! `Object.is(a, b)` is `a === b` unless both can be numbers, which TypeScript knows. A call could
//! do anything with the objects that it gets.
//!
//! `[...(sets.get(name) ?? [])]` goes through a `Set` or an array, which are two kinds of objects.
//! Nothing sees which of them it is if it is empty, so that can be `new Set()`.
//!
//! `byId[String(id)]` is `byId[id]` for a number, and so are other places for the name of a
//! property. A dictionary whose names are all numbers needs no texts for them.

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrowFunctionBody, CallExpression, Expression, IdentifierReference,
        MethodDefinitionKind, ObjectExpression, ObjectMethodKind, ObjectPropertyKind, PropertyKey,
        TSType, VariableDeclarator,
    },
};
use oxc_semantic::Semantic;
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};
use rustc_hash::FxHashSet;
use trioxide_common::ModuleId;
use trioxide_project::Module;
use trioxide_types::{Type, TypeOracle};

use crate::text_edits::{Edit, apply, read};

/// How often an object can be written instead of once.
const MOST_COPIES: usize = 4;

/// How long all of them can be together.
const MOST_TEXT: usize = 4_000;

/// The sources of the modules whose objects have parts that depend on something, by their places.
pub(crate) fn declare_parts(modules: &[Module]) -> Vec<(usize, String)> {
    let is_affected = |it: &Module| it.source_type.is_typescript() && it.source.contains("...(");
    if !modules.iter().any(is_affected) {
        return Vec::new();
    }
    let Some(getters) = getters(modules) else {
        return Vec::new();
    };
    let edits = |module: &Module| {
        read(module, |semantic, _| {
            let nodes = semantic.nodes().iter();
            let objects = nodes.filter_map(|node| {
                let AstKind::ObjectExpression(it) = node.kind() else {
                    return None;
                };
                // Only a literal can be `as const`.
                if let AstKind::TSAsExpression(it) = semantic.nodes().parent_kind(node.id())
                    && matches!(it.type_annotation, TSType::TSTypeReference(_))
                    && it.type_annotation.span().source_text(&module.source) == "const"
                {
                    return None;
                }
                let writer = Writer {
                    source: &module.source,
                    getters: &getters,
                };
                Some(Edit {
                    span: it.span,
                    text: writer.object(it)?,
                })
            });
            objects.collect()
        })
    };
    changed(modules, is_affected, edits)
}

/// The sources of the modules that compare with `Object.is`, by their places.
pub(crate) fn declare_comparisons(
    oracle: &mut dyn TypeOracle,
    modules: &[Module],
) -> Vec<(usize, String)> {
    let is_affected =
        |it: &Module| it.source_type.is_typescript() && it.source.contains("Object.is(");
    let changes_it = |it: &Module| {
        let mut parts = it.source.split("Object.is").skip(1);
        parts.any(|it| it.trim_start().starts_with('=') && !it.trim_start().starts_with("=="))
            || it.source.contains("Property(Object,")
            || it.source.contains("Properties(Object,")
            || it.source.contains("assign(Object,")
    };
    if !modules.iter().any(is_affected) || modules.iter().any(changes_it) {
        return Vec::new();
    }
    let edits = |module: &Module| {
        let calls: Vec<(Span, [Span; 2])> = read(module, |semantic, _| {
            let nodes = semantic.nodes().iter();
            nodes
                .filter_map(|node| match node.kind() {
                    AstKind::CallExpression(it) => Some((it.span, compared(semantic, it)?)),
                    _ => None,
                })
                .collect()
        });
        let calls = calls.into_iter().filter(|(_, both)| {
            let mut both = both.iter();
            both.any(|it| is_no_number(oracle, module.id, *it))
        });
        let text = |it: Span| it.source_text(&module.source).to_owned();
        calls
            .map(|(span, [a, b])| Edit {
                span,
                text: format!("(({}) === ({}))", text(a), text(b)),
            })
            .collect()
    };
    changed(modules, is_affected, edits)
}

/// The same where a `Set` or `Map` or else an empty array is spread.
pub(crate) fn declare_empties(
    oracle: &mut dyn TypeOracle,
    modules: &[Module],
) -> Vec<(usize, String)> {
    let is_affected = |it: &Module| {
        it.source_type.is_typescript()
            && it.source.contains("...")
            && (it.source.contains("?? []") || it.source.contains("|| []"))
    };
    let edits = |module: &Module| {
        let empties: Vec<(Span, Span)> = read(module, |semantic, _| {
            let is_hidden = |name: &str| {
                let mut names = semantic.scoping().symbol_names();
                names.any(|it| it == name)
            };
            if is_hidden("Set") || is_hidden("Map") {
                return Vec::new();
            }
            let nodes = semantic.nodes().iter();
            nodes
                .filter_map(|node| match node.kind() {
                    AstKind::SpreadElement(it) => spread_or_nothing(&it.argument),
                    _ => None,
                })
                .collect()
        });
        empties
            .into_iter()
            .filter_map(|(from, empty)| {
                let class = collection(&oracle.type_string_at(module.id, from)?)?;
                let parameters = if class == "Map" {
                    "never, never"
                } else {
                    "never"
                };
                Some(Edit {
                    span: empty,
                    text: format!("new {class}<{parameters}>()"),
                })
            })
            .collect()
    };
    changed(modules, is_affected, edits)
}

/// The same where a number is made a text to name a property.
pub(crate) fn declare_numbered(
    oracle: &mut dyn TypeOracle,
    modules: &[Module],
) -> Vec<(usize, String)> {
    let is_affected = |it: &Module| {
        it.source_type.is_typescript()
            && ["String(", "`${"]
                .iter()
                .any(|text| it.source.contains(text))
    };
    let edits = |module: &Module| {
        let names: Vec<(Span, Span)> = read(module, |semantic, _| {
            let nodes = semantic.nodes().iter();
            nodes
                .filter_map(|node| {
                    let name = match node.kind() {
                        AstKind::ComputedMemberExpression(it) => &it.expression,
                        AstKind::ObjectProperty(it) => it.key.as_expression()?,
                        AstKind::BindingProperty(it) => it.key.as_expression()?,
                        AstKind::CallExpression(it) => entry_name(semantic, it)?,
                        AstKind::VariableDeclarator(it) => constant_name(semantic, it)?,
                        _ => return None,
                    };
                    Some((name.span(), text_of(semantic, name)?))
                })
                .collect()
        });
        let names = names
            .into_iter()
            .filter(|(_, it)| is_number(oracle, module.id, *it));
        names
            .map(|(span, number)| Edit {
                span,
                text: number.source_text(&module.source).to_owned(),
            })
            .collect()
    };
    changed(modules, is_affected, edits)
}

/// The value of a constant that is only used for names of properties.
fn constant_name<'e, 'a>(
    semantic: &Semantic<'_>,
    it: &'e VariableDeclarator<'a>,
) -> Option<&'e Expression<'a>> {
    let (id, nodes) = (it.id.get_binding_identifier()?, semantic.nodes());
    let is_constant = matches!(nodes.parent_kind(it.node_id.get()),
        AstKind::VariableDeclaration(it) if it.kind.is_const());
    let scoping = semantic.scoping();
    let is_shared = scoping.symbol_scope_id(id.symbol_id()) == scoping.root_scope_id();
    if !is_constant || is_shared || it.type_annotation.is_some() {
        return None;
    }
    let mut uses = semantic.symbol_references(id.symbol_id());
    let names_property = uses.all(|reference| {
        let at = nodes.get_node(reference.node_id()).span();
        let name = match nodes.parent_kind(reference.node_id()) {
            AstKind::ComputedMemberExpression(it) => Some(&it.expression),
            AstKind::ObjectProperty(it) => it.key.as_expression(),
            AstKind::BindingProperty(it) => it.key.as_expression(),
            _ => None,
        };
        name.is_some_and(|it| it.span() == at)
    });
    it.init.as_ref().filter(|_| names_property)
}

/// What `String(it)` or `${it}` alone makes a text of.
fn text_of(semantic: &Semantic<'_>, it: &Expression<'_>) -> Option<Span> {
    match it.get_inner_expression() {
        Expression::CallExpression(it) => match (&it.callee, it.arguments.as_slice()) {
            (Expression::Identifier(id), [argument])
                if id.name == "String" && !it.optional && is_global(semantic, id) =>
            {
                Some(argument.as_expression()?.span())
            }
            _ => None,
        },
        Expression::TemplateLiteral(it) => {
            let is_plain = it.quasis.iter().all(|it| it.value.raw.is_empty());
            match it.expressions.as_slice() {
                [only] if is_plain => Some(only.span()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The name in `Object.fromEntries(list.map((it) => [name, value]))`.
fn entry_name<'e, 'a>(
    semantic: &Semantic<'_>,
    it: &'e CallExpression<'a>,
) -> Option<&'e Expression<'a>> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let is_plain = member.property.name == "fromEntries"
        && matches!(&member.object, Expression::Identifier(id)
            if id.name == "Object" && is_global(semantic, id));
    let [Argument::CallExpression(entries)] = it.arguments.as_slice() else {
        return None;
    };
    let is_map = matches!(&entries.callee, Expression::StaticMemberExpression(it)
        if it.property.name == "map");
    let [Argument::ArrowFunctionExpression(function)] = entries.arguments.as_slice() else {
        return None;
    };
    let ArrowFunctionBody::ArrayExpression(entry) = &function.body else {
        return None;
    };
    match entry.elements.as_slice() {
        [name, _] if is_plain && is_map => name.as_expression(),
        _ => None,
    }
}

fn is_global(semantic: &Semantic<'_>, id: &IdentifierReference<'_>) -> bool {
    let reference = semantic.scoping().get_reference(id.reference_id());
    reference.symbol_id().is_none()
}

/// Whether TypeScript knows that an expression is a number.
fn is_number(oracle: &mut dyn TypeOracle, module: ModuleId, at: Span) -> bool {
    let flags = oracle.type_flags_at(module, at);
    let is_known = flags.is_some_and(|it| !(it.any || it.unknown || it.generic));
    is_known && matches!(oracle.type_at(module, at), Some(Type::Number(_)))
}

/// The two parts of `from ?? []`.
fn spread_or_nothing(it: &Expression<'_>) -> Option<(Span, Span)> {
    let Expression::LogicalExpression(either) = it.get_inner_expression() else {
        return None;
    };
    let is_or = matches!(
        either.operator,
        LogicalOperator::Coalesce | LogicalOperator::Or
    );
    match &either.right {
        Expression::ArrayExpression(empty) if is_or && empty.elements.is_empty() => {
            Some((either.left.span(), empty.span))
        }
        _ => None,
    }
}

/// `Set` or `Map`, if a type is only that, `null` and `undefined`.
fn collection(ty: &str) -> Option<&'static str> {
    let ends = [" | undefined", " | null"];
    let mut ty = ty;
    while let Some(rest) = ends.iter().find_map(|it| ty.strip_suffix(it)) {
        ty = rest;
    }
    let classes = [
        ("Set<", "Set"),
        ("ReadonlySet<", "Set"),
        ("Map<", "Map"),
        ("ReadonlyMap<", "Map"),
    ];
    let mut classes = classes.into_iter();
    let (rest, class) = classes.find_map(|(start, it)| Some((ty.strip_prefix(start)?, it)))?;
    let mut depth = 1;
    let end = rest.char_indices().find(|(at, it)| {
        // `=>` closes nothing.
        let is_arrow = *it == '>' && rest[..*at].ends_with('=');
        depth += i32::from(*it == '<') - i32::from(*it == '>' && !is_arrow);
        depth == 0
    });
    (end?.0 + 1 == rest.len()).then_some(class)
}

fn changed(
    modules: &[Module],
    is_affected: impl Fn(&Module) -> bool,
    mut edits: impl FnMut(&Module) -> Vec<Edit>,
) -> Vec<(usize, String)> {
    let affected = modules.iter().enumerate().filter(|it| is_affected(it.1));
    let changed = affected.filter_map(|(place, module)| {
        let edits = edits(module);
        let whole = Span::new(0, u32::try_from(module.source.len()).unwrap_or(u32::MAX));
        (!edits.is_empty()).then(|| (place, apply(&module.source, whole, edits)))
    });
    changed.collect()
}

/// What a call of `Object.is` compares.
fn compared(semantic: &Semantic<'_>, it: &CallExpression<'_>) -> Option<[Span; 2]> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let is_same = member.property.name == "is"
        && !member.optional
        && !it.optional
        && matches!(&member.object, Expression::Identifier(id) if id.name == "Object"
            && semantic.scoping().get_reference(id.reference_id()).symbol_id().is_none());
    let [a, b] = it.arguments.as_slice() else {
        return None;
    };
    let (a, b) = (a.as_expression()?, b.as_expression()?);
    is_same.then(|| [a.span(), b.span()])
}

/// Whether TypeScript knows that an expression has no number.
fn is_no_number(oracle: &mut dyn TypeOracle, module: ModuleId, at: Span) -> bool {
    let flags = oracle.type_flags_at(module, at);
    if flags.is_none_or(|it| it.any || it.unknown || it.generic) {
        return false;
    }
    let ty = oracle.type_at(module, at);
    let is_other = |it: &Type| match it {
        Type::Unknown | Type::Never | Type::Number(_) => false,
        // A number can be `{}`.
        Type::Object(shape) => !shape.properties.is_empty(),
        _ => true,
    };
    ty.is_some_and(|it| it.members().iter().all(is_other))
}

/// The names of the properties that run code when something reads them. `None` if some could have
/// any name.
fn getters(modules: &[Module]) -> Option<FxHashSet<String>> {
    let mut all = FxHashSet::default();
    for module in modules {
        let is_known = read(module, |semantic, _| {
            semantic.nodes().iter().all(|node| {
                let key = match node.kind() {
                    AstKind::ObjectMethodProperty(it) if it.kind == ObjectMethodKind::Get => {
                        // An object can be spread, which reads it.
                        return false;
                    }
                    AstKind::MethodDefinition(it) if it.kind == MethodDefinitionKind::Get => {
                        &it.key
                    }
                    AstKind::IdentifierReference(it) => return it.name != "Proxy",
                    AstKind::StaticMemberExpression(it) => {
                        return !matches!(
                            it.property.name.as_str(),
                            "defineProperty" | "defineProperties" | "__defineGetter__" | "Proxy"
                        );
                    }
                    _ => return true,
                };
                all.extend(name_of(key));
                true
            })
        });
        if !is_known {
            return None;
        }
    }
    Some(all)
}

fn name_of(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(it) => Some(it.name.to_string()),
        PropertyKey::StaticStringLiteral(it) => it.value.as_str().map(str::to_owned),
        _ => None,
    }
}

struct Writer<'s> {
    source: &'s str,
    getters: &'s FxHashSet<String>,
}

/// What an object can have instead of a spread.
struct Choice<'e> {
    test: &'e Expression<'e>,
    /// The properties if the test is true, and if it isn't.
    parts: [Option<&'e ObjectExpression<'e>>; 2],
}

impl Writer<'_> {
    fn text(&self, span: Span) -> &str {
        span.source_text(self.source)
    }

    /// The text of one of several objects instead of one with parts that depend on something.
    fn object(&self, it: &ObjectExpression<'_>) -> Option<String> {
        let mut copies = 1;
        // With the tests that are there so far, the properties of each object.
        let mut choices: Vec<(String, Option<[String; 2]>)> = Vec::new();
        // Whether nothing happens until here, so that a test can be before it.
        let mut is_plain = true;
        for property in &it.properties {
            if is_plain
                && copies < MOST_COPIES
                && let ObjectPropertyKind::SpreadProperty(spread) = property
                && let Some(choice) = self.choice(&spread.argument)
            {
                copies *= 2;
                let parts = choice.parts.map(|it| self.properties(it));
                let has_plain_parts = choice.parts.iter().flatten().all(|it| {
                    let mut properties = it.properties.iter();
                    properties.all(|it| self.is_plain_property(it))
                });
                is_plain = has_plain_parts;
                let test = self.text(choice.test.span()).to_owned();
                choices.push((test, Some(parts)));
                continue;
            }
            is_plain &= self.is_plain_property(property);
            choices.push((self.text(property.span()).to_owned(), None));
        }
        if copies == 1 {
            return None;
        }
        let text = format!("({})", write(&choices, &mut Vec::new()));
        (text.len() < MOST_TEXT).then_some(text)
    }

    fn properties(&self, it: Option<&ObjectExpression<'_>>) -> String {
        let Some(it) = it else {
            return String::new();
        };
        let properties = it.properties.iter().map(|it| self.text(it.span()));
        properties.collect::<Vec<_>>().join(", ")
    }

    /// `test && { … }`, `test ? { … } : { … }` or `test ? { … } : undefined`.
    fn choice<'e>(&self, it: &'e Expression<'e>) -> Option<Choice<'e>> {
        let choice = match it.without_parentheses() {
            Expression::LogicalExpression(it) if it.operator == LogicalOperator::And => {
                let object = object_of(&it.right)?;
                Choice {
                    test: &it.left,
                    parts: [Some(object), None],
                }
            }
            Expression::ConditionalExpression(it) => {
                let part = |it: &'e Expression<'e>| match it.without_parentheses() {
                    Expression::Identifier(id) if id.name == "undefined" => Some(None),
                    Expression::NullLiteral(_) => Some(None),
                    it => object_of(it).map(Some),
                };
                Choice {
                    test: &it.test,
                    parts: [part(&it.consequent)?, part(&it.alternate)?],
                }
            }
            _ => return None,
        };
        self.is_plain(choice.test).then_some(choice)
    }

    fn is_plain_property(&self, it: &ObjectPropertyKind<'_>) -> bool {
        match it {
            ObjectPropertyKind::SpreadProperty(it) => self.is_plain(&it.argument),
            ObjectPropertyKind::ObjectProperty(it) => {
                name_of(&it.key).is_some() && self.is_plain(&it.value)
            }
            ObjectPropertyKind::MethodProperty(it) => name_of(&it.key).is_some(),
        }
    }

    /// Whether nothing happens where an expression runs, so that it doesn't matter when it does.
    fn is_plain(&self, it: &Expression<'_>) -> bool {
        match it.get_inner_expression() {
            Expression::Identifier(_)
            | Expression::ThisExpression(_)
            | Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::FunctionExpression(_) => true,
            Expression::StaticMemberExpression(it) => {
                !self.getters.contains(it.property.name.as_str()) && self.is_plain(&it.object)
            }
            Expression::UnaryExpression(it) => {
                matches!(
                    it.operator,
                    UnaryOperator::LogicalNot | UnaryOperator::Typeof | UnaryOperator::Void
                ) && self.is_plain(&it.argument)
            }
            Expression::LogicalExpression(it) => {
                self.is_plain(&it.left) && self.is_plain(&it.right)
            }
            Expression::ConditionalExpression(it) => {
                self.is_plain(&it.test)
                    && self.is_plain(&it.consequent)
                    && self.is_plain(&it.alternate)
            }
            Expression::BinaryExpression(it) => {
                matches!(
                    it.operator,
                    BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
                ) && self.is_plain(&it.left)
                    && self.is_plain(&it.right)
            }
            Expression::ObjectExpression(it) => {
                it.properties.iter().all(|it| self.is_plain_property(it))
            }
            Expression::ArrayExpression(it) => it.elements.is_empty(),
            _ => false,
        }
    }
}

/// The object that an expression makes, unless it sets its prototype.
fn object_of<'e>(it: &'e Expression<'e>) -> Option<&'e ObjectExpression<'e>> {
    let Expression::ObjectExpression(it) = it.without_parentheses() else {
        return None;
    };
    let is_prototype = |it: &ObjectPropertyKind<'_>| {
        matches!(it, ObjectPropertyKind::ObjectProperty(it)
            if name_of(&it.key).is_some_and(|it| it == "__proto__"))
    };
    (!it.properties.iter().any(is_prototype)).then_some(it)
}

fn write(rest: &[(String, Option<[String; 2]>)], done: &mut Vec<String>) -> String {
    let next = rest.iter().position(|it| it.1.is_some());
    let count = done.len();
    let (before, after) = rest.split_at(next.unwrap_or(rest.len()));
    done.extend(before.iter().map(|it| it.0.clone()));
    let text = match after {
        [(test, Some(parts)), rest @ ..] => {
            let mut objects = parts.iter().map(|it| {
                let length = done.len();
                done.extend((!it.is_empty()).then(|| it.clone()));
                let text = write(rest, done);
                done.truncate(length);
                text
            });
            let (yes, no) = (objects.next(), objects.next());
            let (yes, no) = (yes.unwrap_or_default(), no.unwrap_or_default());
            format!("({test}) ? {yes} : {no}")
        }
        _ => format!("{{ {} }}", done.join(", ")),
    };
    done.truncate(count);
    text
}

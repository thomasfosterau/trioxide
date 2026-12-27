//! Properties of objects that a variable chooses.
//!
//! ```ts
//! function childOf(node: Node, side: "left" | "right") {
//!     return node[side];
//! }
//! ```
//!
//! A struct has fields, which only code that names them can read. By its type `side` names one of
//! two, so this writes `(side === "left" ? node.left : node.right)`. Assignments, `++` and calls of
//! methods are repeated as a whole: `node[side] = value` becomes
//! `side === "left" ? (node.left = value) : (node.right = value)`.
//!
//! `node[value < node.value ? "left" : "right"]` becomes one of these too.
//!
//! The last name isn't compared, as the key can only be that one then. An assertion such as
//! `query as keyof Row` can break that, so programs that have one only get this where the key is
//! made of texts right there.
//!
//! That reads the key again for each name, so it has to be a variable or a property without a
//! getter. Dictionaries keep their keys, and so does what has many names to choose from or would
//! repeat much.

use std::{cell::OnceCell, fmt::Write as _};

use oxc_ast::{
    AstKind,
    ast::{
        ComputedMemberExpression, Expression, MethodDefinitionKind, ObjectMethodKind, TSLiteral,
        TSType, TSTypeName, TSTypeOperatorOperator,
    },
};
use oxc_semantic::Semantic;
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::{identifier::is_identifier_name, node::NodeId};
use rustc_hash::FxHashSet;
use trioxide_common::ModuleId;
use trioxide_project::Module;
use trioxide_types::TypeOracle;

use crate::text_edits::{Edit, apply, read};

/// How many properties there can be to choose from.
const MOST_NAMES: usize = 6;

/// How many bytes can be repeated, all names together.
const MOST_REPEATED: usize = 400;

/// The sources of the modules that change, by their places. For programs with `strictNullChecks`.
pub(crate) fn declare(oracle: &mut dyn TypeOracle, modules: &[Module]) -> Vec<(usize, String)> {
    let mut changed = Vec::new();
    let getters = OnceCell::new();
    let asserts_names = OnceCell::new();
    for (place, module) in modules.iter().enumerate() {
        if !module.source_type.is_typescript() || !module.source.contains('[') {
            continue;
        }
        let found = read(module, |semantic, _| {
            let nodes = semantic.nodes().iter();
            nodes
                .filter_map(|node| match node.kind() {
                    AstKind::ComputedMemberExpression(it) => access(semantic, node.id(), it),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        let mut choices: Vec<Choice> = found
            .into_iter()
            .filter_map(|it| {
                let is_plain = it.property.as_ref().is_none_or(|name| {
                    let getters = getters.get_or_init(|| Getters::of(modules));
                    !getters.are_hidden && !getters.names.contains(name)
                });
                let names = is_plain.then(|| names(oracle, module.id, &it)).flatten()?;
                if !it.is_made && *asserts_names.get_or_init(|| asserts_names_in(modules)) {
                    return None;
                }
                (names.len() * it.repeated() <= MOST_REPEATED)
                    .then_some(Choice { access: it, names })
            })
            .collect();
        if !choices.is_empty() {
            choices.sort_by_key(|it| (it.access.whole.start, u32::MAX - it.access.whole.end));
            let whole = Span::new(0, u32::try_from(module.source.len()).unwrap_or(u32::MAX));
            changed.push((place, written(&module.source, whole, &choices, None)));
        }
    }
    changed
}

/// Code that uses `object[key]`.
struct Access {
    /// What has to be repeated for each name.
    whole: Span,
    member: Span,
    object: Span,
    key: Span,
    /// Whether it is `object?.[key]`.
    is_optional: bool,
    /// What decides between which two names, if the key is `test ? "a" : "b"`.
    test: Option<(Span, [String; 2])>,
    /// Whether the key is a variable that nothing assigns.
    is_constant: bool,
    /// Whether the key is one of some texts here, whatever types say.
    is_made: bool,
    /// The name of the property that the key is, if it is one.
    property: Option<String>,
    /// Whether it is a statement of its own.
    is_statement: bool,
}

impl Access {
    fn repeated(&self) -> usize {
        usize::try_from(self.whole.size() - self.member.size()).unwrap_or(usize::MAX)
    }
}

/// The same, with the properties that this can be.
struct Choice {
    access: Access,
    names: Vec<String>,
}

fn access(
    semantic: &Semantic<'_>,
    node: NodeId,
    it: &ComputedMemberExpression<'_>,
) -> Option<Access> {
    if !is_path(&it.object) {
        return None;
    }
    let mut test = None;
    let mut is_made = false;
    let (is_constant, property) = match &it.expression {
        Expression::Identifier(id) => {
            let scoping = semantic.scoping();
            let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
            let is_constant = !scoping.symbol_is_mutated(symbol);
            let declaration = scoping.symbol_declaration(symbol);
            if let AstKind::VariableDeclarator(it) = semantic.nodes().kind(declaration) {
                is_made = is_constant && it.id.is_binding_identifier();
                is_made &= it.init.as_ref().is_some_and(is_text);
            }
            (is_constant, None)
        }
        Expression::StaticMemberExpression(key) if !key.optional && is_path(&key.object) => {
            (false, Some(key.property.name.to_string()))
        }
        Expression::ConditionalExpression(it) => {
            let name = |it: &Expression<'_>| match it {
                Expression::StringLiteral(it) => it.value.as_str().map(str::to_owned),
                _ => None,
            };
            let names = [name(&it.consequent)?, name(&it.alternate)?];
            test = Some((it.test.span(), names));
            is_made = true;
            (false, None)
        }
        _ => return None,
    };
    let nodes = semantic.nodes();
    let mut inner = it.span;
    let mut whole = it.span;
    let mut ancestors = nodes.ancestors(node).peekable();
    if it.optional {
        // Nothing after `?.` in a chain runs without it.
        inner = ancestors.find_map(|it| match it.kind() {
            AstKind::ChainExpression(it) => Some(it.span),
            _ => None,
        })?;
        whole = inner;
    }
    while let Some(parent) = ancestors.next() {
        match parent.kind() {
            AstKind::TSNonNullExpression(it) => inner = it.span,
            AstKind::ParenthesizedExpression(it) => inner = it.span,
            AstKind::AssignmentExpression(it) if it.left.span() == inner => whole = it.span,
            AstKind::UpdateExpression(it) => whole = it.span,
            AstKind::CallExpression(call) if it.optional && call.callee.span() == inner => {
                return None;
            }
            AstKind::CallExpression(it) if it.callee.span() == inner => {
                whole = it.span;
                // What comes after `?.` in a chain would run without it.
                let is_in_chain = it.optional
                    && !ancestors
                        .peek()
                        .is_some_and(|it| matches!(it.kind(), AstKind::ChainExpression(_)));
                if is_in_chain {
                    return None;
                }
            }
            AstKind::TaggedTemplateExpression(it) if it.tag.span() == inner => return None,
            AstKind::UnaryExpression(it) if it.operator.is_delete() => return None,
            AstKind::TSAsExpression(_)
            | AstKind::TSSatisfiesExpression(_)
            | AstKind::TSTypeAssertion(_)
            | AstKind::ArrayAssignmentTarget(_)
            | AstKind::AssignmentTargetWithDefault(_)
            | AstKind::AssignmentTargetPropertyProperty(_)
            | AstKind::AssignmentTargetRest(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_) => return None,
            _ => {}
        }
        if !matches!(
            parent.kind(),
            AstKind::TSNonNullExpression(_) | AstKind::ParenthesizedExpression(_)
        ) {
            break;
        }
    }
    let source = semantic.source_text();
    let after = Span::new(it.span.end, whole.end).source_text(source);
    if ["=>", "function", "class"]
        .iter()
        .any(|it| after.contains(it))
    {
        return None;
    }
    // A line that starts with a parenthesis can go on with the one before it.
    let statement = nodes.ancestors(node).find_map(|it| match it.kind() {
        AstKind::ExpressionStatement(it) => Some(it.span),
        kind if kind.is_statement() || kind.is_function_like() => Some(Span::default()),
        _ => None,
    });
    let statement = statement.filter(|it| !it.is_empty() && it.start == whole.start);
    let is_statement = statement.is_some_and(|it| {
        source[whole.end as usize..it.end as usize]
            .trim_matches(|c: char| c == ';' || c.is_whitespace())
            .is_empty()
    });
    if statement.is_some() && !is_statement {
        return None;
    }
    Some(Access {
        whole,
        member: it.span,
        object: it.object.span(),
        key: it.expression.span(),
        is_optional: it.optional,
        test,
        is_constant,
        is_made,
        property,
        is_statement,
    })
}

/// The properties that the key of an access can name, if its object is one with fields.
fn names(oracle: &mut dyn TypeOracle, module: ModuleId, it: &Access) -> Option<Vec<String>> {
    let names = oracle.chosen_at(module, it.member)?;
    let is_plain = |name: &String| {
        let is_other = |c: char| c.is_control() || !c.is_ascii() || matches!(c, '"' | '\\');
        !name.contains(is_other) && name != "__proto__"
    };
    let is_few = !names.is_empty() && names.len() <= MOST_NAMES;
    if !is_few || !names.iter().all(is_plain) {
        return None;
    }
    match &it.test {
        Some((_, chosen)) if !chosen.iter().all(|it| names.contains(it)) => None,
        Some((_, chosen)) => Some(chosen.to_vec()),
        None => Some(names),
    }
}

/// A part of a source with these choices written out. `known` is a key and the name that it is
/// known to be there.
fn written(source: &str, part: Span, choices: &[Choice], known: Option<(&str, &str)>) -> String {
    let mut edits = Vec::new();
    let mut done = part.start;
    for (place, choice) in choices.iter().enumerate() {
        let Choice { access: it, names } = choice;
        if it.whole.start < done || it.whole.end > part.end {
            continue;
        }
        done = it.whole.end;
        let inner = &choices[place + 1..];
        let key = it.key.source_text(source);
        let with = |name: &str| {
            let known = it.is_constant.then_some((key, name)).or(known);
            let before = Span::new(it.whole.start, it.member.start).source_text(source);
            let object = it.object.source_text(source);
            let after = Span::new(it.member.end, it.whole.end);
            let after = written(source, after, inner, known);
            match (is_identifier_name(name), it.is_optional) {
                (true, false) => format!("{before}{object}.{name}{after}"),
                (true, true) => format!("{before}{object}?.{name}{after}"),
                (false, false) => format!("{before}{object}[\"{name}\"]{after}"),
                (false, true) => format!("{before}{object}?.[\"{name}\"]{after}"),
            }
        };
        let known = known.filter(|known| it.is_constant && known.0 == key);
        let text = if let Some((_, name)) = known {
            with(name)
        } else {
            let mut text = String::new();
            // `!` can't go on with the line before a statement, as a parenthesis would.
            let is_turned = it.is_statement && it.test.is_some();
            let (last, others) = match names.as_slice() {
                [first, last] if is_turned => (first, std::slice::from_ref(last)),
                names => names.split_last().expect("there are names"),
            };
            let not = if is_turned { "!" } else { "" };
            for name in others {
                let chosen = with(name);
                let _ = match &it.test {
                    Some((test, _)) => {
                        let test = written(source, *test, inner, known);
                        write!(text, "{not}({test}) ? ({chosen}) : ")
                    }
                    None => write!(text, "{key} === \"{name}\" ? ({chosen}) : "),
                };
            }
            let last = with(last);
            if others.is_empty() {
                last
            } else if it.is_statement {
                format!("{text}({last})")
            } else {
                format!("({text}({last}))")
            }
        };
        edits.push(Edit {
            span: it.whole,
            text,
        });
    }
    apply(source, part, edits)
}

/// Whether this is a variable or a property with a fixed name of one.
fn is_path(it: &Expression<'_>) -> bool {
    match it {
        Expression::Identifier(_) | Expression::ThisExpression(_) => true,
        Expression::StaticMemberExpression(it) => !it.optional && is_path(&it.object),
        Expression::PrivateFieldExpression(it) => !it.optional && is_path(&it.object),
        Expression::TSNonNullExpression(it) => is_path(&it.expression),
        _ => false,
    }
}

/// Whether this is a text, or one of several.
fn is_text(it: &Expression<'_>) -> bool {
    match it.get_inner_expression() {
        Expression::StringLiteral(_) => true,
        Expression::ConditionalExpression(it) => is_text(&it.consequent) && is_text(&it.alternate),
        _ => false,
    }
}

/// Whether a program says of a value that it is one of some texts, which it need not be.
fn asserts_names_in(modules: &[Module]) -> bool {
    let mut aliases = FxHashSet::default();
    // An alias can be of one that comes later.
    for _ in 0..2 {
        for module in modules {
            read(module, |semantic, _| {
                for node in semantic.nodes().iter() {
                    if let AstKind::TSTypeAliasDeclaration(it) = node.kind()
                        && names_texts(&it.type_annotation, &aliases)
                    {
                        aliases.insert(it.id.name.to_string());
                    }
                }
            });
        }
    }
    modules.iter().any(|module| {
        read(module, |semantic, _| {
            semantic.nodes().iter().any(|node| {
                let (value, ty) = match node.kind() {
                    AstKind::TSAsExpression(it) => (&it.expression, &it.type_annotation),
                    AstKind::TSTypeAssertion(it) => (&it.expression, &it.type_annotation),
                    _ => return false,
                };
                !is_text(value) && names_texts(ty, &aliases)
            })
        })
    })
}

/// Whether a type may be one of some texts. `aliases` are the names of those that are.
fn names_texts(it: &TSType<'_>, aliases: &FxHashSet<String>) -> bool {
    match it {
        TSType::TSTypeOperatorType(it) => it.operator == TSTypeOperatorOperator::Keyof,
        TSType::TSIndexedAccessType(_) => true,
        TSType::TSLiteralType(it) => matches!(it.literal, TSLiteral::StringLiteral(_)),
        TSType::TSUnionType(it) => it.types.iter().any(|it| names_texts(it, aliases)),
        TSType::TSIntersectionType(it) => it.types.iter().any(|it| names_texts(it, aliases)),
        TSType::TSParenthesizedType(it) => names_texts(&it.type_annotation, aliases),
        TSType::TSTypeReference(it) => {
            let name = match &it.type_name {
                TSTypeName::IdentifierReference(it) => it.name.as_str(),
                TSTypeName::QualifiedName(it) => it.right.name.as_str(),
                TSTypeName::ThisExpression(_) => return false,
            };
            // Others only have such types in them.
            let is_part = matches!(name, "Exclude" | "Extract" | "NonNullable");
            let mut given = it.type_arguments.iter().flat_map(|it| &it.params);
            aliases.contains(name) || is_part && given.any(|it| names_texts(it, aliases))
        }
        _ => false,
    }
}

/// The names of the getters of a program.
#[derive(Default)]
struct Getters {
    names: FxHashSet<String>,
    /// Whether it can make some that this doesn't see.
    are_hidden: bool,
}

impl Getters {
    fn of(modules: &[Module]) -> Self {
        let mut getters = Self::default();
        for module in modules {
            read(module, |semantic, _| {
                for node in semantic.nodes().iter() {
                    let key = match node.kind() {
                        AstKind::ObjectMethodProperty(it) if it.kind == ObjectMethodKind::Get => {
                            &it.key
                        }
                        AstKind::MethodDefinition(it) if it.kind == MethodDefinitionKind::Get => {
                            &it.key
                        }
                        AstKind::IdentifierReference(it) => {
                            getters.are_hidden |= it.name == "Proxy";
                            continue;
                        }
                        AstKind::StaticMemberExpression(it) => {
                            getters.are_hidden |= matches!(
                                it.property.name.as_str(),
                                "defineProperty"
                                    | "defineProperties"
                                    | "__defineGetter__"
                                    | "Proxy"
                            );
                            continue;
                        }
                        _ => continue,
                    };
                    match key
                        .static_name()
                        .and_then(|it| it.as_str().map(str::to_owned))
                    {
                        Some(name) => {
                            getters.names.insert(name);
                        }
                        None => getters.are_hidden = true,
                    }
                }
            });
        }
        getters
    }
}

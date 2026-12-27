//! Copies of dictionaries without some entries.
//!
//! ```ts
//! const { [id]: _, ...others } = this.items;
//! ```
//!
//! Which properties that takes isn't known, so no struct or dictionary could have it. This writes
//! what a dictionary has operations for: `const others = { ...this.items }; delete others[id];`.
//! A key that has to be made, `[String(item.id)]`, gets a variable.
//!
//! Where something uses what `_` stands for, that is read before. This reads it twice then, so it
//! needs a program without getters that belong to objects. Node throws where there is no object to take from, but such
//! programs don't type check, and where TypeScript would miss it (`all[name]`) this leaves them.

use std::{borrow::Cow, cell::OnceCell, fmt::Write as _};

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression, ObjectMethodKind, VariableDeclaration},
};
use oxc_semantic::Semantic;
use oxc_span::{GetSpan as _, Span};
use trioxide_project::Module;

use crate::text_edits::{Edit, apply, read};

/// The sources of the modules that change, by their places.
pub(crate) fn declare(modules: &[Module]) -> Vec<(usize, String)> {
    let mut changed = Vec::new();
    let has_getters = OnceCell::new();
    let has_getters = || *has_getters.get_or_init(|| modules.iter().any(has_getters_of_objects));
    for (place, module) in modules.iter().enumerate() {
        // Without types, it could be any object. Most modules have none.
        let source = &*module.source;
        if !module.source_type.is_typescript() || !source.contains("]:") {
            continue;
        }
        let edits: Vec<Edit> = read(module, |semantic, _| {
            let nodes = semantic.nodes().iter();
            nodes
                .filter_map(|node| {
                    let AstKind::VariableDeclaration(it) = node.kind() else {
                        return None;
                    };
                    let is_statement = matches!(
                        semantic.nodes().parent_kind(node.id()),
                        AstKind::Program(_)
                            | AstKind::FunctionBody(_)
                            | AstKind::BlockStatement(_)
                            | AstKind::StaticBlock(_)
                            | AstKind::SwitchCase(_)
                    );
                    let text =
                        copied(semantic, source, it, &has_getters).filter(|_| is_statement)?;
                    Some(Edit {
                        span: it.span,
                        text,
                    })
                })
                .collect()
        });
        if !edits.is_empty() {
            let whole = Span::new(0, u32::try_from(source.len()).unwrap_or(u32::MAX));
            changed.push((place, apply(source, whole, edits)));
        }
    }
    changed
}

/// Whether something can happen where a module reads a property that an object has itself.
fn has_getters_of_objects(module: &Module) -> bool {
    read(module, |semantic, _| {
        semantic.nodes().iter().any(|node| match node.kind() {
            AstKind::ObjectMethodProperty(it) => it.kind == ObjectMethodKind::Get,
            AstKind::IdentifierReference(it) => it.name == "Proxy",
            AstKind::StaticMemberExpression(it) => {
                matches!(
                    it.property.name.as_str(),
                    "defineProperty" | "defineProperties" | "__defineGetter__" | "Proxy"
                )
            }
            _ => false,
        })
    })
}

/// The statements that do the same as a declaration.
fn copied(
    semantic: &Semantic<'_>,
    source: &str,
    it: &VariableDeclaration<'_>,
    has_getters: &dyn Fn() -> bool,
) -> Option<String> {
    let [declarator] = it.declarations.as_slice() else {
        return None;
    };
    let BindingPattern::ObjectPattern(pattern) = &declarator.id else {
        return None;
    };
    let BindingPattern::BindingIdentifier(rest) = &pattern.rest.as_ref()?.argument else {
        return None;
    };
    let from = declarator.init.as_ref().filter(|it| is_path(it))?;
    if it.kind.is_var()
        || it.kind.is_using()
        || declarator.type_annotation.is_some()
        || pattern.properties.is_empty()
    {
        return None;
    }
    let kind = it.kind.as_str();
    let from = from.span().source_text(source);
    let rest = rest.name;
    let (mut reads, mut deletes) = (String::new(), String::new());
    for property in &pattern.properties {
        let BindingPattern::BindingIdentifier(id) = &property.value else {
            return None;
        };
        let key = property.key.as_expression()?;
        let text = key.span().source_text(source);
        let key = if matches!(key, Expression::StringLiteral(_)) || is_path(key) {
            Cow::Borrowed(text)
        } else if is_text_of_path(semantic, key) {
            let name = format!("trioxide$key{}", key.span().start);
            let _ = write!(reads, "const {name} = {text}; ");
            Cow::Owned(name)
        } else {
            return None;
        };
        let symbol = id.symbol_id.get()?;
        if semantic
            .scoping()
            .get_resolved_references(symbol)
            .next()
            .is_some()
        {
            if has_getters() {
                return None;
            }
            let _ = write!(reads, "{kind} {} = {from}[{key}]; ", id.name);
        }
        let _ = write!(deletes, " delete {rest}[{key}];");
    }
    Some(format!("{reads}{kind} {rest} = {{ ...{from} }};{deletes}"))
}

/// Whether this makes a text of a variable or property, as `String(item.id)` does.
fn is_text_of_path(semantic: &Semantic<'_>, it: &Expression<'_>) -> bool {
    match it.get_inner_expression() {
        Expression::CallExpression(it) => {
            let is_global = matches!(&it.callee, Expression::Identifier(id)
                if id.name == "String" && semantic.is_reference_to_global_variable(id));
            let [argument] = it.arguments.as_slice() else {
                return false;
            };
            is_global && !it.optional && argument.as_expression().is_some_and(is_path)
        }
        Expression::TemplateLiteral(it) => it.expressions.iter().all(is_path),
        _ => false,
    }
}

/// Whether this is a variable or a property with a fixed name of one.
fn is_path(it: &Expression<'_>) -> bool {
    match it {
        Expression::Identifier(_) | Expression::ThisExpression(_) => true,
        Expression::StaticMemberExpression(it) => !it.optional && is_path(&it.object),
        _ => false,
    }
}

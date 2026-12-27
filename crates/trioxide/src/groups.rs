//! `Object.groupBy` and `Map.groupBy` as functions of the program.
//!
//! The built-ins know nothing of the types of what they group, so all of it had to be JavaScript
//! objects. This writes them in TypeScript instead, for each call:
//! ```ts
//! const byTeam = Map$groupBy_0(players, (it) => it.team);
//! function Map$groupBy_0<K, T>(items: Iterable<T>, …): Map<K, T[]> { … }
//! ```

use oxc_ast::ast::{
    Argument, CallExpression, Expression, IdentifierReference, Statement, StaticMemberExpression,
    StringLiteral,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::Span;
use trioxide_project::Module;

use crate::text_edits::{Edit, apply, read};

const METHOD: &str = "groupBy";

/// What separates the name of the global from the number of the call.
const MADE: &str = "$groupBy_";

/// What can give a global other methods.
const CHANGES: [&str; 5] = [
    "assign",
    "defineProperty",
    "defineProperties",
    "set",
    "setPrototypeOf",
];

/// The sources of the modules that change, by their places.
pub(crate) fn declare(modules: &[Module]) -> Vec<(usize, String)> {
    // Most programs have none.
    if !modules.iter().any(|it| it.source.contains(".groupBy"))
        || modules.iter().any(|it| it.source.contains(MADE))
    {
        return Vec::new();
    }
    let mut changed = Vec::new();
    for (place, module) in modules.iter().enumerate() {
        let (found, is_patched) = read(module, |semantic, body| {
            let mut calls = Calls {
                is_global: |it: &IdentifierReference<'_>| {
                    let id = it.reference_id.get();
                    id.is_some_and(|id| {
                        let reference = semantic.scoping().get_reference(id);
                        reference.symbol_id().is_none()
                    })
                },
                found: Vec::new(),
                is_patched: false,
            };
            for statement in body {
                calls.visit_statement(statement);
            }
            // The functions of a script are properties of the global object.
            if !body.iter().any(Statement::is_module_declaration) {
                calls.found.clear();
            }
            (calls.found, calls.is_patched)
        });
        if is_patched {
            return Vec::new();
        }
        if found.is_empty() {
            continue;
        }
        let mut edits = Vec::new();
        let mut functions = String::new();
        for (number, call) in found.into_iter().enumerate() {
            let GroupCall { callee, of, .. } = call;
            let name = format!("{of}{MADE}{number}");
            functions += &function(&call, &name, module.source_type.is_typescript());
            edits.push(Edit {
                span: callee,
                text: name,
            });
        }
        let end = u32::try_from(module.source.len()).unwrap_or(u32::MAX);
        edits.push(Edit::insert(end, functions));
        changed.push((place, apply(&module.source, Span::new(0, end), edits)));
    }
    changed
}

/// What the specification says that the method does, with types if `is_typed`. Without them, what it
/// gets can be anything.
fn function(call: &GroupCall, name: &str, is_typed: bool) -> String {
    let of = call.of;
    // This throws the method's own error.
    let check = if is_typed || call.has_function {
        String::new()
    } else {
        format!("if (typeof key !== \"function\") {of}.{METHOD}(items, key);\n    ")
    };
    // Turns an object into the name of a property once.
    let to_name = if is_typed || of == "Map" {
        ""
    } else {
        "if (typeof name === \"object\" || typeof name === \"function\") name = Reflect.ownKeys({ [name]: 0 })[0];\n        "
    };
    let declared = if to_name.is_empty() { "const" } else { "let" };
    let typed = |text: &'static str| if is_typed { text } else { "" };
    let key = typed(": (item: T, index: number) => K");
    let items = typed(": Iterable<T>");
    let (generics, result, make, get, set) = if of == "Map" {
        let map = typed("<K, T[]>");
        (
            typed("<K, T>"),
            typed(": Map<K, T[]>"),
            format!("const groups = new Map{map}();"),
            "groups.get(name)",
            "groups.set(name, [item])",
        )
    } else {
        let record = typed(": Partial<Record<K, T[]>>");
        (
            typed("<K extends PropertyKey, T>"),
            record,
            format!("const groups{record} = Object.create(null);"),
            "groups[name]",
            "groups[name] = [item]",
        )
    };
    format!(
        "\nfunction {name}{generics}(items{items}, key{key}){result} {{
    {check}{make}
    let index = 0;
    for (const item of items) {{
        {declared} name = key(item, index++);
        {to_name}const group = {get};
        if (group) group.push(item);
        else {set};
    }}
    return groups;
}}\n"
    )
}

/// A call that a function of the program can stand for.
struct GroupCall {
    callee: Span,
    /// The name of the global.
    of: &'static str,
    /// Whether what gives the keys is certainly a function.
    has_function: bool,
}

/// Finds the calls, and whether the program could have methods of its own there.
struct Calls<F> {
    is_global: F,
    found: Vec<GroupCall>,
    is_patched: bool,
}

impl<F: Fn(&IdentifierReference<'_>) -> bool> Calls<F> {
    fn global(&self, it: &Expression<'_>) -> Option<&'static str> {
        let Expression::Identifier(id) = it.get_inner_expression() else {
            return None;
        };
        let name = ["Object", "Map"].into_iter().find(|it| id.name == *it)?;
        (self.is_global)(id).then_some(name)
    }
}

impl<'a, F: Fn(&IdentifierReference<'_>) -> bool> Visit<'a> for Calls<F> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let first = it.arguments.first().and_then(Argument::as_expression);
        if let Expression::StaticMemberExpression(member) = &it.callee {
            let method = member.property.name.as_str();
            self.is_patched |= CHANGES.contains(&method)
                && first.is_some_and(|first| self.global(first).is_some());
            let is_plain = matches!(&it.arguments[..], [items, key]
                if !items.is_spread() && !key.is_spread());
            if method == METHOD
                && is_plain
                && !it.optional
                && !member.optional
                && let Some(of) = self.global(&member.object)
            {
                let key = it.arguments.last().and_then(Argument::as_expression);
                self.found.push(GroupCall {
                    callee: member.span,
                    of,
                    has_function: key.is_some_and(|it| {
                        matches!(
                            it,
                            Expression::ArrowFunctionExpression(_)
                                | Expression::FunctionExpression(_)
                        )
                    }),
                });
                self.visit_arguments(&it.arguments);
                return;
            }
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        // Such as `Object.groupBy ??= …`.
        self.is_patched |= it.property.name == METHOD && self.global(&it.object).is_some();
        walk::walk_static_member_expression(self, it);
    }

    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        self.is_patched |= it.value == METHOD;
    }
}

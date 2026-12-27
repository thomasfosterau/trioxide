//! Functions that a module both calls and passes around.
//!
//! ```js
//! const spare = () => ({ id: 0, name: "spare" });
//! find(id).catch(spare);
//! show(spare());
//! ```
//! becomes
//! ```js
//! const spare$own = () => ({ id: 0, name: "spare" });
//! const spare = () => spare$own();
//! find(id).catch(spare);
//! show(spare$own());
//! ```
//!
//! The translator has calls of a constant run its function directly, which needs no object, or
//! knows all that can call a function that is only a value. One that is both would be an object
//! that anything can call, and what it returns would have no type. Each of these two is one of
//! them. This comes after the JS passes, which would put one into the other.

use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, CallExpression, Declaration, Expression, FormalParameters, Function,
        NewTarget, Statement, ThisExpression, VariableDeclarationKind,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Semantic;
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::{scope::ScopeFlags, symbol::SymbolId};
use trioxide_project::Module;
use trioxide_translate::shared_name;

use crate::{
    function_values::gives_to_list,
    text_edits::{Edit, apply, read},
};

/// The sources of the modules that change, by their places.
pub(crate) fn declare(modules: &[Module]) -> Vec<(usize, String)> {
    let mut changed = Vec::new();
    for (place, module) in modules.iter().enumerate() {
        let source = &*module.source;
        let edits = read(module, |semantic, body| {
            let found = body.iter().filter_map(|it| split(semantic, source, it));
            found.flatten().collect::<Vec<_>>()
        });
        if !edits.is_empty() {
            let end = u32::try_from(source.len()).unwrap_or(u32::MAX);
            changed.push((place, apply(source, Span::new(0, end), edits)));
        }
    }
    changed
}

/// Makes two functions of the one that a statement declares, if it is used in both ways.
fn split(semantic: &Semantic<'_>, source: &str, statement: &Statement<'_>) -> Option<Vec<Edit>> {
    let mut edits = Vec::new();
    let (declaration, export) = match statement {
        Statement::VariableDeclaration(it) => (&**it, ""),
        Statement::ExportDeclaration(it) => {
            let Declaration::VariableDeclaration(declaration) = &it.declaration else {
                return None;
            };
            edits.push(Edit {
                span: Span::new(it.span.start, declaration.span.start),
                text: String::new(),
            });
            (&**declaration, "export ")
        }
        _ => return None,
    };
    let [declarator] = &declaration.declarations[..] else {
        return None;
    };
    let BindingPattern::BindingIdentifier(id) = &declarator.id else {
        return None;
    };
    let name = shared_name(&id.name)?;
    if declaration.kind != VariableDeclarationKind::Const {
        return None;
    }
    let (parameters, is_arrow) = match declarator.init.as_ref()? {
        Expression::ArrowFunctionExpression(it) if !it.r#async => (&it.params, true),
        Expression::FunctionExpression(it) if is_simple(it) => (&it.params, false),
        _ => return None,
    };
    let names = parameter_names(parameters)?;
    let calls = calls(semantic, id.symbol_id.get()?)?;
    edits.push(Edit {
        span: id.span,
        text: name.clone(),
    });
    edits.extend(calls.into_iter().map(|span| Edit {
        span,
        text: name.clone(),
    }));
    let names = names.join(", ");
    let function = if is_arrow {
        format!("({names}) => {name}({names})")
    } else {
        format!("function({names}) {{ return {name}({names}); }}")
    };
    let end = statement.span().end;
    let separator = if Span::new(0, end).source_text(source).ends_with(';') {
        ""
    } else {
        ";"
    };
    let text = format!(
        "{separator}\n{export}const {} = {function};",
        id.name.as_str()
    );
    edits.push(Edit::insert(end, text));
    Some(edits)
}

/// Whether a function is one that an arrow function could call in its place.
fn is_simple(it: &Function<'_>) -> bool {
    if it.r#async || it.generator || it.id.is_some() {
        return false;
    }
    let mut found = OwnUses(false);
    if let Some(body) = &it.body {
        found.visit_function_body(body);
    }
    !found.0
}

/// Whether code uses what only the call of its own function says: `this`, `arguments` or
/// `new.target`.
struct OwnUses(bool);

impl<'a> Visit<'a> for OwnUses {
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.0 = true;
    }

    fn visit_new_target(&mut self, _: &NewTarget) {
        self.0 = true;
    }

    fn visit_expression(&mut self, it: &Expression<'a>) {
        self.0 |= matches!(it, Expression::Identifier(it) if it.name == "arguments");
        walk::walk_expression(self, it);
    }
}

/// The parameters, if each is just a name, so that the other function can have the same.
fn parameter_names<'p>(parameters: &'p FormalParameters<'_>) -> Option<Vec<&'p str>> {
    if parameters.rest.is_some() {
        return None;
    }
    let names = parameters.items.iter().map(|it| match &it.pattern {
        BindingPattern::BindingIdentifier(id) if it.initializer.is_none() => Some(id.name.as_str()),
        _ => None,
    });
    names.collect()
}

/// Where a function is called by its name, if it is also a value.
fn calls(semantic: &Semantic<'_>, symbol: SymbolId) -> Option<Vec<Span>> {
    let mut found = Vec::new();
    let mut is_passed = false;
    for reference in semantic.scoping().get_resolved_references(symbol) {
        let node = reference.node_id();
        let span = semantic.nodes().kind(node).span();
        match semantic.nodes().parent_kind(node) {
            AstKind::CallExpression(it) if is_call(it, span) => found.push(span),
            AstKind::CallExpression(it) if gives_to_list(it) => {}
            AstKind::ExportSpecifier(_) => {}
            _ => is_passed = true,
        }
    }
    (is_passed && !found.is_empty()).then_some(found)
}

fn is_call(it: &CallExpression<'_>, callee: Span) -> bool {
    !it.optional && it.callee.span() == callee
}

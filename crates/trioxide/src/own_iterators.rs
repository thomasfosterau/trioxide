//! Iterators that a class writes by hand as generators.
//!
//! ```ts
//! [Symbol.iterator](): Iterator<number> {
//!     let at = 0;
//!     return {
//!         next: () => at < this.size ? { value: this.items[at++], done: false } : { value: undefined, done: true },
//!     };
//! }
//! ```
//! becomes
//! ```ts
//! *[Symbol.iterator](): Generator<number> {
//!     let at = 0;
//!     next$o: for (;;) {
//!         if (at < this.size) { yield this.items[at++]; continue next$o; } else { return; }
//!     }
//! }
//! ```
//!
//! A loop over a generator needs no object for the iterator and none for each step. A method that
//! returns the iterator of a list or `Map` becomes a generator that goes through that.
//!
//! The two differ where something calls `[Symbol.iterator]()` and `next()` itself: the object is
//! another one, and a generator starts with the first `next()`. So this leaves programs that do so.

use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionExpression, Class, ClassElement, Expression, Function, FunctionBody,
        MethodDefinitionKind, ObjectExpression, ObjectMethodKind, ObjectPropertyKind, PropertyKey,
        ReturnStatement, Statement, TSType, TSTypeName, TryStatement, VariableDeclaration,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Semantic;
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::{operator::UnaryOperator, scope::ScopeFlags};
use rustc_hash::FxHashSet;
use trioxide_project::Module;
use trioxide_types::TypeOracle;

use crate::{
    iterator_methods::{self, ITERATORS, has_own_types, is_single},
    text_edits::{Edit, apply, read},
};

/// The label of the loops that this makes.
const LOOP: &str = "next$o";

/// The sources of the modules that change, by their places.
pub(crate) fn declare(oracle: &mut dyn TypeOracle, modules: &[Module]) -> Vec<(usize, String)> {
    let has = |text: &str| modules.iter().any(|it| it.source.contains(text));
    if !has("[Symbol.iterator]")
        || has(LOOP)
        || has("Iterator.from")
        || has("= Symbol;")
        || has_own_types(modules)
    {
        return Vec::new();
    }
    let mut parents = FxHashSet::default();
    for module in modules {
        read(module, |semantic, _| {
            for node in semantic.nodes().iter() {
                if let AstKind::Class(it) = node.kind()
                    && let Some(parent) = &it.heritage
                {
                    let name = parent.expression.span().source_text(&module.source);
                    parents.insert(name.rsplit('.').next().unwrap_or(name).to_owned());
                }
            }
        });
    }
    let mut changed = Vec::new();
    for (place, module) in modules.iter().enumerate() {
        if !module.source.contains("Symbol.iterator") {
            continue;
        }
        let edits = read(module, |semantic, _| {
            edits(oracle, module, semantic, &parents)
        });
        let Some(edits) = edits else {
            return Vec::new();
        };
        if !edits.is_empty() {
            let end = u32::try_from(module.source.len()).unwrap_or(u32::MAX);
            changed.push((place, apply(&module.source, Span::new(0, end), edits)));
        }
    }
    changed
}

/// What changes in a module, unless that gets hold of iterators itself.
fn edits(
    oracle: &mut dyn TypeOracle,
    module: &Module,
    semantic: &Semantic<'_>,
    parents: &FxHashSet<String>,
) -> Option<Vec<Edit>> {
    let source = &*module.source;
    let nodes = semantic.nodes();
    let mut edits = Vec::new();
    let mut returned: Vec<Span> = Vec::new();
    let mut accesses: Vec<(Span, Span)> = Vec::new();
    for node in nodes.iter() {
        match node.kind() {
            AstKind::StaticMemberExpression(it) if it.property.name == "iterator" => {
                if it.span.source_text(source) != "Symbol.iterator" {
                    continue;
                }
                match nodes.parent_kind(node.id()) {
                    AstKind::MethodDefinition(_)
                    | AstKind::PropertyDefinition(_)
                    | AstKind::ObjectProperty(_)
                    | AstKind::ObjectMethodProperty(_)
                    | AstKind::BinaryExpression(_) => {}
                    AstKind::ComputedMemberExpression(access) => {
                        let parent = nodes.parent_id(node.id());
                        let around = nodes.parent_kind(parent);
                        if !matches!(around, AstKind::UnaryExpression(it) if it.operator == UnaryOperator::Typeof)
                        {
                            accesses.push((access.span, access.object.span()));
                        }
                    }
                    _ => return None,
                }
            }
            AstKind::Class(class) => {
                for element in &class.body.body {
                    if let ClassElement::MethodDefinition(it) = element
                        && it.kind == MethodDefinitionKind::Method
                        && !it.r#static
                        && is_iterator(&it.key, source)
                        && let Some(mut text) =
                            generator(oracle, module, &it.value, Some((class, parents)))
                    {
                        returned.append(&mut text.replaced);
                        edits.push(star(source, it.key.span())?);
                        edits.append(&mut text.edits);
                    }
                }
            }
            AstKind::ObjectExpression(object) => {
                for property in &object.properties {
                    if let ObjectPropertyKind::MethodProperty(it) = property
                        && it.kind == ObjectMethodKind::Method
                        && is_iterator(&it.key, source)
                        && let Some(mut text) = generator(oracle, module, &it.value, None)
                    {
                        returned.append(&mut text.replaced);
                        edits.push(star(source, it.key.span())?);
                        edits.append(&mut text.edits);
                    }
                }
            }
            _ => {}
        }
    }
    // What the program gets the iterator of has to be one of the language's own objects.
    for (access, object) in accesses {
        let is_replaced = returned.iter().any(|it| it.contains_inclusive(access));
        if !is_replaced && !is_built_in(oracle, module, object) {
            return None;
        }
    }
    Some(edits)
}

fn is_built_in(oracle: &mut dyn TypeOracle, module: &Module, object: Span) -> bool {
    let ty = oracle.type_string_at(module.id, object);
    ty.is_some_and(|it| iterator_methods::is_built_in(&it))
}

/// Whether a method is `[Symbol.iterator]`.
fn is_iterator(key: &PropertyKey<'_>, source: &str) -> bool {
    matches!(key, PropertyKey::StaticMemberExpression(it) if it.span.source_text(source) == "Symbol.iterator")
}

/// Makes the method with a calculated name a generator.
fn star(source: &str, key: Span) -> Option<Edit> {
    let before = Span::new(0, key.start).source_text(source);
    let at = u32::try_from(before.rfind('[')?).ok()?;
    Some(Edit::insert(at, "*".to_owned()))
}

/// What a method becomes.
struct Generator {
    edits: Vec<Edit>,
    /// Parts of the module that aren't there any more.
    replaced: Vec<Span>,
}

fn generator(
    oracle: &mut dyn TypeOracle,
    module: &Module,
    method: &Function<'_>,
    class: Option<(&Class<'_>, &FxHashSet<String>)>,
) -> Option<Generator> {
    let source = &*module.source;
    let body = method.body.as_ref()?;
    if method.generator || method.r#async || !method.params.items.is_empty() {
        return None;
    }
    let (Statement::ReturnStatement(last), before) = body.statements.split_last()? else {
        return None;
    };
    let mut returns = Returns::new(source);
    for statement in before {
        returns.visit_statement(statement);
    }
    if returns.has_any {
        return None;
    }
    let value = last.argument.as_ref()?.get_inner_expression();
    let text = match value {
        Expression::ObjectExpression(it) => steps(source, next_of(it)?)?,
        Expression::ThisExpression(_) if before.is_empty() => {
            let (class, parents) = class?;
            let name = class.id.as_ref()?.name.as_str();
            if parents.contains(name) {
                return None;
            }
            steps(source, next_of_class(class)?)?
        }
        Expression::CallExpression(it) if it.arguments.is_empty() && !it.optional => {
            let span = value.span();
            let ty = oracle.type_string_at(module.id, span)?;
            let (object, is_values) = match &it.callee {
                Expression::ComputedMemberExpression(member)
                    if member.expression.span().source_text(source) == "Symbol.iterator" =>
                {
                    (&member.object, true)
                }
                Expression::StaticMemberExpression(member) => {
                    let name = member.property.name.as_str();
                    let of = match name {
                        "values" => "ArrayIterator",
                        "entries" => "MapIterator",
                        _ => "",
                    };
                    (&member.object, is_single(&ty, &[of]))
                }
                _ => return None,
            };
            let object = object.span();
            if it.callee.as_member_expression()?.optional()
                || !is_single(&ty, &ITERATORS)
                || !is_built_in(oracle, module, object)
            {
                return None;
            }
            let from = if is_values { object } else { span }.source_text(source);
            // The array of an entry is a new one anyway.
            if ty.starts_with("MapIterator<[") && is_values {
                format!("for (const [key$o, value$o] of {from}) yield [key$o, value$o];")
            } else {
                format!("for (const item$o of {from}) yield item$o;")
            }
        }
        _ => return None,
    };
    let mut edits = vec![Edit {
        span: last.span,
        text,
    }];
    if let Some(declared) = &method.return_type {
        let of = yielded(source, &declared.type_annotation);
        edits.push(Edit {
            span: declared.span,
            text: of.map_or_else(String::new, |it| format!(": Generator<{it}>")),
        });
    }
    Some(Generator {
        edits,
        replaced: vec![last.span],
    })
}

/// The type of the elements that a type of iterators names.
fn yielded<'s>(source: &'s str, ty: &TSType<'_>) -> Option<&'s str> {
    let TSType::TSTypeReference(it) = ty else {
        return None;
    };
    let TSTypeName::IdentifierReference(name) = &it.type_name else {
        return None;
    };
    let is_known = matches!(
        name.name.as_str(),
        "Iterator" | "IterableIterator" | "IteratorObject"
    ) || ITERATORS.contains(&name.name.as_str());
    let first = it.type_arguments.as_ref()?.params.first()?;
    is_known.then(|| first.span().source_text(source))
}

/// The code of a function `next`: its statements, or the expression that it returns.
#[derive(Clone, Copy)]
enum Next<'t, 'a> {
    Body(&'t FunctionBody<'a>),
    Value(&'t Expression<'a>),
}

/// The `next` of an iterator that has nothing else to call.
fn next_of<'t, 'a>(it: &'t ObjectExpression<'a>) -> Option<Next<'t, 'a>> {
    let mut found = None;
    for property in &it.properties {
        let key = match property {
            ObjectPropertyKind::ObjectProperty(it) => &it.key,
            ObjectPropertyKind::MethodProperty(it) if it.kind == ObjectMethodKind::Method => {
                if matches!(&it.key, PropertyKey::StaticMemberExpression(_)) {
                    // `[Symbol.iterator]() { return this; }`, which only other code calls.
                    continue;
                }
                &it.key
            }
            _ => return None,
        };
        if !matches!(key, PropertyKey::StaticIdentifier(it) if it.name == "next") {
            return None;
        }
        found = Some(match property {
            ObjectPropertyKind::MethodProperty(it) if !has_this(&it.value) => {
                Next::Body(plain_body(&it.value)?)
            }
            ObjectPropertyKind::ObjectProperty(it) => match &it.value {
                Expression::ArrowFunctionExpression(it)
                    if !it.r#async && it.params.items.is_empty() && it.params.rest.is_none() =>
                {
                    match it.get_expression() {
                        Some(value) => Next::Value(value),
                        None => Next::Body(it.body.as_function_body()?),
                    }
                }
                Expression::FunctionExpression(it) if !has_this(it) => Next::Body(plain_body(it)?),
                _ => return None,
            },
            _ => return None,
        });
    }
    found
}

/// The method `next` of a class whose instances are iterators that nothing has to close.
fn next_of_class<'t, 'a>(it: &'t Class<'a>) -> Option<Next<'t, 'a>> {
    if it.heritage.is_some() {
        return None;
    }
    let mut found = None;
    for element in &it.body.body {
        let name = element.property_key().and_then(PropertyKey::static_name);
        let Some(name) = name else {
            continue;
        };
        match name.as_str()? {
            "return" => return None,
            "next" => {
                let ClassElement::MethodDefinition(it) = element else {
                    return None;
                };
                if it.kind != MethodDefinitionKind::Method || it.r#static {
                    return None;
                }
                found = Some(Next::Body(plain_body(&it.value)?));
            }
            _ => {}
        }
    }
    found
}

fn plain_body<'t, 'a>(it: &'t Function<'a>) -> Option<&'t FunctionBody<'a>> {
    let is_plain =
        !it.r#async && !it.generator && it.params.items.is_empty() && it.params.rest.is_none();
    it.body.as_deref().filter(|_| is_plain)
}

/// Whether a function uses its own `this` or arguments.
fn has_this(it: &Function<'_>) -> bool {
    struct Own(bool);
    impl<'a> Visit<'a> for Own {
        fn visit_this_expression(&mut self, _: &oxc_ast::ast::ThisExpression) {
            self.0 = true;
        }
        fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
            self.0 |= it.name == "arguments";
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut own = Own(false);
    if let Some(body) = &it.body {
        own.visit_function_body(body);
    }
    own.0
}

/// A loop that yields what `next` returns.
fn steps(source: &str, next: Next<'_, '_>) -> Option<String> {
    let body = match next {
        Next::Value(value) => step(source, value)?,
        Next::Body(body) => {
            // Otherwise it would go on.
            let last = body.statements.last().filter(|it| leaves(it))?;
            let mut returns = Returns::new(source);
            for statement in &body.statements {
                returns.visit_statement(statement);
            }
            if returns.is_special {
                return None;
            }
            let first = body.statements.first()?.span();
            apply(
                source,
                Span::new(first.start, last.span().end),
                returns.steps,
            )
        }
    };
    Some(format!("{LOOP}: for (;;) {{ {body} }}"))
}

/// Statements that do what a loop does with what `next` returns.
fn step(source: &str, it: &Expression<'_>) -> Option<String> {
    let result = match it.get_inner_expression() {
        Expression::ConditionalExpression(it) => {
            let test = it.test.span().source_text(source);
            let (first, second) = (step(source, &it.consequent)?, step(source, &it.alternate)?);
            return Some(format!("{{ if ({test}) {first} else {second} }}"));
        }
        Expression::ObjectExpression(it) => it,
        _ => return None,
    };
    let (mut value, mut done) = (None, None);
    for property in &result.properties {
        let ObjectPropertyKind::ObjectProperty(it) = property else {
            return None;
        };
        let PropertyKey::StaticIdentifier(key) = &it.key else {
            return None;
        };
        match key.name.as_str() {
            "value" if value.is_none() => value = Some(&it.value),
            "done" if done.is_none() => done = Some(&it.value),
            _ => return None,
        }
    }
    let text = |it: &Expression<'_>| it.span().source_text(source).to_owned();
    let is_undefined = value.is_none_or(|it| {
        matches!(it.get_inner_expression(), Expression::Identifier(it) if it.name == "undefined")
    });
    let value_text = value.map_or_else(|| "undefined".to_owned(), text);
    let is_done = match done.map(Expression::get_inner_expression) {
        None => false,
        Some(Expression::BooleanLiteral(it)) => it.value,
        Some(it) => {
            // They are evaluated in this order.
            let is_first = value.is_none_or(|value| value.span().start > it.span().start);
            let mut both = [
                format!("const value$o = {value_text};"),
                format!("const done$o = {};", text(it)),
            ];
            if is_first {
                both.swap(0, 1);
            }
            return Some(format!(
                "{{ {} {} if (done$o) return value$o; yield value$o; continue {LOOP}; }}",
                both[0], both[1]
            ));
        }
    };
    Some(match (is_done, is_undefined) {
        (true, true) => "{ return; }".to_owned(),
        (true, false) => format!("{{ return {value_text}; }}"),
        (false, _) => format!("{{ yield {value_text}; continue {LOOP}; }}"),
    })
}

/// Finds each `return` of a function `next`, and what it becomes.
struct Returns<'s> {
    source: &'s str,
    steps: Vec<Edit>,
    has_any: bool,
    /// Whether it has something that a loop in a generator would do in another way.
    is_special: bool,
}

impl<'s> Returns<'s> {
    fn new(source: &'s str) -> Self {
        Self {
            source,
            steps: Vec::new(),
            has_any: false,
            is_special: false,
        }
    }
}

impl<'a> Visit<'a> for Returns<'_> {
    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.has_any = true;
        let step = it.argument.as_ref().and_then(|it| step(self.source, it));
        match step {
            Some(text) => self.steps.push(Edit {
                span: it.span,
                text,
            }),
            None => self.is_special = true,
        }
    }

    fn visit_try_statement(&mut self, _: &TryStatement<'a>) {
        // Leaving the loop would run its `finally`.
        self.is_special = true;
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        // A `var` would keep its value.
        self.is_special |= it.kind.is_var();
        walk::walk_variable_declaration(self, it);
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _: &Class<'a>) {}
}

/// Whether a statement always returns or throws, as far as that is obvious.
fn leaves(it: &Statement<'_>) -> bool {
    match it {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(it) => it.body.last().is_some_and(leaves),
        Statement::IfStatement(it) => {
            leaves(&it.consequent) && it.alternate.as_ref().is_some_and(leaves)
        }
        _ => false,
    }
}

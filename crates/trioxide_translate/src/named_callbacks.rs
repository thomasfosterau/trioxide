//! Functions that methods such as `map` are given by name.
//!
//! `texts.map(parse)` becomes `texts.map((text) => parse(text))`, which does the same, and calls
//! `parse` in a way that the rest of the compiler sees through.

use oxc_allocator::{ArenaVec, GetAllocator as _};
use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrowFunctionBody, AssignmentTarget, BindingPattern, CallExpression, Expression,
        FormalParameter, FormalParameterKind, FormalParameters, Function, IdentifierReference,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan as _, SPAN};
use oxc_str::Ident;
use oxc_syntax::{scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::FxHashSet;

use crate::{module::Module, structs::ListMethod};

/// The start of the names of the parameters of the functions that this makes.
const PARAMETER: &str = ".argument";

/// The function that a call gives to a method of arrays, unless it is written there, and how many
/// arguments the method calls it with at most.
pub fn argument<'e, 'a>(call: &'e CallExpression<'a>) -> Option<(&'e Expression<'a>, usize)> {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    let method = ListMethod::named(&member.property.name)?;
    let (most, _) = method.callback()?;
    let function = match &call.arguments[..] {
        [function] => function,
        [function, _] if method.is_reduction() => function,
        _ => return None,
    };
    let is_name = matches!(
        function,
        Argument::Identifier(_)
            | Argument::StaticMemberExpression(_)
            | Argument::PrivateFieldExpression(_)
    );
    (is_name && !call.optional).then_some((function.as_expression()?, most))
}

/// Whether `symbol` is a parameter that always has the value that its function was called with.
/// What a call `xs.map(symbol)` gives it is unknown, so the function that is made for that passes on
/// the array too, as [`relayed`] finds out.
pub fn is_parameter(module: &Module<'_>, symbol: SymbolId) -> bool {
    let scoping = &module.scoping;
    !scoping.symbol_is_mutated(symbol)
        && scoping.symbol_redeclarations(symbol).is_empty()
        && matches!(
            module.nodes.kind(scoping.symbol_declaration(symbol)),
            AstKind::FormalParameter(it) if it.pattern.is_binding_identifier() && it.initializer.is_none()
        )
}

/// The call in a function that was made to pass on `most` arguments and the array.
pub fn relayed<'e, 'a>(it: &'e Expression<'a>, most: usize) -> Option<&'e CallExpression<'a>> {
    let Expression::ArrowFunctionExpression(it) = it else {
        return None;
    };
    let last = it
        .params
        .items
        .get(most)?
        .pattern
        .get_binding_identifier()?;
    match it.body.as_expression()? {
        Expression::CallExpression(call) if last.name.starts_with(PARAMETER) => Some(call),
        _ => None,
    }
}

/// How many parameters the function has that `symbol`, a variable of `module`, always holds where
/// `used` reads it. `None` if that isn't known.
pub fn parameters(
    module: &Module<'_>,
    symbol: SymbolId,
    used: Option<&IdentifierReference<'_>>,
) -> Option<usize> {
    let scoping = &module.scoping;
    if scoping.symbol_is_mutated(symbol) || !scoping.symbol_redeclarations(symbol).is_empty() {
        return None;
    }
    match module.nodes.kind(scoping.symbol_declaration(symbol)) {
        AstKind::Function(it) => of_function(it),
        AstKind::VariableDeclarator(it) if scoping.symbol_flags(symbol).is_block_scoped() => {
            let init = it.init.as_ref()?;
            // Reading it earlier throws, even if the function would never be called. What is in the
            // function itself only runs later.
            let is_later = used.is_none_or(|used| {
                used.span.start > it.span.end || init.span().contains_inclusive(used.span)
            });
            is_later.then(|| of_expression(init)).flatten()
        }
        _ => None,
    }
}

/// See [`parameters`].
pub fn of_expression(it: &Expression<'_>) -> Option<usize> {
    match it {
        Expression::ArrowFunctionExpression(it) => of_parameters(&it.params),
        Expression::FunctionExpression(it) => of_function(it),
        _ => None,
    }
}

/// See [`parameters`].
pub fn of_function(it: &Function<'_>) -> Option<usize> {
    of_parameters(&it.params).filter(|_| !uses_arguments(it))
}

fn uses_arguments(it: &Function<'_>) -> bool {
    let mut uses = UsesArguments(false);
    walk::walk_function(&mut uses, it, ScopeFlags::Function);
    uses.0
}

fn of_parameters(it: &FormalParameters<'_>) -> Option<usize> {
    it.rest.is_none().then_some(it.items.len())
}

/// The names of those methods of arrays that something of the program's own also has, which could
/// tell one function from another. One that only calls what it gets can't.
pub fn telling_methods<'m, 'a: 'm>(
    modules: impl Iterator<Item = &'m Module<'a>>,
) -> FxHashSet<String> {
    let mut telling: FxHashSet<String> = FxHashSet::default();
    let mut passed_on: Vec<(String, String)> = Vec::new();
    for module in modules {
        for node in module.nodes.iter() {
            let (key, value) = match node.kind() {
                AstKind::MethodDefinition(it) if it.value.body.is_none() => continue,
                AstKind::MethodDefinition(it) if it.kind.is_method() => (
                    &it.key,
                    Some((&*it.value.params, uses_arguments(&it.value))),
                ),
                AstKind::MethodDefinition(it) => (&it.key, None),
                AstKind::PropertyDefinition(it) => (&it.key, it.value.as_ref().and_then(function)),
                AstKind::ObjectProperty(it) => (&it.key, function(&it.value)),
                AstKind::AssignmentExpression(it) => {
                    if let AssignmentTarget::StaticMemberExpression(it) = &it.left {
                        telling.insert(it.property.name.to_string());
                    }
                    continue;
                }
                _ => continue,
            };
            let Some(name) = key
                .static_name()
                .and_then(|it| it.into_cow_str().map(String::from))
            else {
                continue;
            };
            if ListMethod::named(&name).is_none() {
                continue;
            }
            match value.and_then(|(params, reads)| (!reads).then(|| given_to(module, params))?) {
                Some(names) => passed_on.extend(names.into_iter().map(|it| (name.clone(), it))),
                None => {
                    telling.insert(name);
                }
            }
        }
    }
    let mut is_changed = true;
    while is_changed {
        is_changed = false;
        for (name, to) in &passed_on {
            is_changed |= telling.contains(to) && telling.insert(name.clone());
        }
    }
    telling
}

/// The parameters of a function expression, and whether it sees all its arguments.
fn function<'e, 'a>(it: &'e Expression<'a>) -> Option<(&'e FormalParameters<'a>, bool)> {
    match it {
        Expression::ArrowFunctionExpression(it) => Some((&*it.params, false)),
        Expression::FunctionExpression(it) => Some((&*it.params, uses_arguments(it))),
        _ => None,
    }
}

/// The names of the methods of arrays that a function passes its first argument on to, if all else
/// that it does with that is to call it.
fn given_to(module: &Module<'_>, params: &FormalParameters<'_>) -> Option<Vec<String>> {
    let Some(first) = params.items.first() else {
        return params.rest.is_none().then(Vec::new);
    };
    let symbol = first.pattern.get_binding_identifier()?.symbol_id.get()?;
    let mut names = Vec::new();
    for reference in module.scoping.get_resolved_references(symbol) {
        let node = reference.node_id();
        let AstKind::CallExpression(call) = module.nodes.parent_kind(node) else {
            return None;
        };
        if call.callee.node_id() == node {
            continue;
        }
        let (function, _) = argument(call)?;
        let Expression::StaticMemberExpression(member) = &call.callee else {
            return None;
        };
        if function.node_id() != node {
            return None;
        }
        names.push(member.property.name.to_string());
    }
    Some(names)
}

/// Finds out whether a function sees how many arguments it is given.
struct UsesArguments(bool);

impl<'a> Visit<'a> for UsesArguments {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.0 |= it.name == "arguments";
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
}

/// `(a, b) => function(a, b)`.
pub fn wrapped<'a>(
    ast: &AstBuilder<'a>,
    function: Expression<'a>,
    parameters: usize,
) -> Expression<'a> {
    let span = function.span();
    let names = (0..parameters).map(|index| format!("{PARAMETER}{index}"));
    let names: Vec<_> = names.map(|name| Ident::from_str_in(&name, ast)).collect();
    let arguments = names
        .iter()
        .map(|name| Argument::from(Expression::new_identifier(SPAN, *name, ast)));
    let arguments = ArenaVec::from_iter_in(arguments, &ast.allocator());
    let parameters = names.iter().map(|name| {
        let pattern = BindingPattern::new_binding_identifier(SPAN, *name, ast);
        FormalParameter::new(
            SPAN,
            [],
            pattern,
            None,
            None,
            false,
            None,
            false,
            false,
            ast,
        )
    });
    let parameters = ArenaVec::from_iter_in(parameters, &ast.allocator());
    let kind = FormalParameterKind::ArrowFormalParameters;
    let call = Expression::new_call_expression(SPAN, function, None, arguments, false, ast);
    Expression::new_arrow_function_expression(
        span,
        false,
        None,
        FormalParameters::boxed(SPAN, kind, parameters, None, ast),
        None,
        ArrowFunctionBody::from(call),
        ast,
    )
}

//! Functions that methods such as `map` are given by name.
//!
//! `texts.map(parse)` becomes `texts.map((text) => parse(text))`, which does the same, and calls
//! `parse` in a way that the rest of the compiler sees through.

use oxc_allocator::{ArenaVec, GetAllocator as _};
use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrowFunctionBody, BindingPattern, CallExpression, Expression, FormalParameter,
        FormalParameterKind, FormalParameters, Function, IdentifierReference,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan as _, SPAN};
use oxc_str::Ident;
use oxc_syntax::{scope::ScopeFlags, symbol::SymbolId};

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
        [function, _] if method == ListMethod::Reduce => function,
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
            // Reading it earlier throws, even if the function would never be called.
            let is_later = used.is_none_or(|used| used.span.start > it.span.end);
            is_later.then(|| of_expression(it.init.as_ref()?)).flatten()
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
    let mut uses = UsesArguments(false);
    walk::walk_function(&mut uses, it, ScopeFlags::Function);
    of_parameters(&it.params).filter(|_| !uses.0)
}

fn of_parameters(it: &FormalParameters<'_>) -> Option<usize> {
    it.rest.is_none().then_some(it.items.len())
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

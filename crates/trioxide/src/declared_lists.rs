//! `rows.map((row) => …)` where only a declaration says that `rows` is an array.
//!
//! What code that nothing is known of gives stays an array of any values, and so would the new
//! list, whatever the function makes. In `[...rows].map(…)` the array is the program's own, so
//! this is what such a call becomes. See [`trioxide_translate::declared_list`] for what
//! happens with other values.

use oxc_ast::ast::{
    Argument, BindingPattern, CallExpression, Expression, ExpressionStatement, FormalParameters,
    Function, Program, VariableDeclaration,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_span::GetSpan as _;
use oxc_syntax::{scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

/// Calls `found` with each `array.map(function)` where the function can't tell the array from a
/// copy.
pub(crate) fn find<'a>(
    program: &Program<'a>,
    scoping: &Scoping,
    found: &mut dyn FnMut(&CallExpression<'a>),
) {
    let mut functions = Functions {
        source: program.source_text,
        plain: FxHashMap::default(),
    };
    functions.visit_program(program);
    Finder {
        scoping,
        functions,
        statements: FxHashSet::default(),
        found,
    }
    .visit_program(program);
}

/// The functions with a name, and whether they only use an element and its index.
struct Functions<'a> {
    source: &'a str,
    plain: FxHashMap<SymbolId, bool>,
}

impl<'a> Functions<'a> {
    /// The same for a function that is written somewhere.
    fn is_plain(&self, it: &Expression<'a>) -> bool {
        match it.get_inner_expression() {
            Expression::ArrowFunctionExpression(it) => !it.r#async && has_two(&it.params),
            Expression::FunctionExpression(it) => self.is_plain_function(it),
            _ => false,
        }
    }

    fn is_plain_function(&self, it: &Function<'a>) -> bool {
        let has_arguments = it.span.source_text(self.source).contains("arguments");
        !it.r#async && !it.generator && !has_arguments && has_two(&it.params)
    }
}

fn has_two(it: &FormalParameters<'_>) -> bool {
    it.rest.is_none() && it.items.len() <= 2
}

impl<'a> Visit<'a> for Functions<'a> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if let Some(symbol) = it.id.as_ref().and_then(|it| it.symbol_id.get()) {
            self.plain.insert(symbol, self.is_plain_function(it));
        }
        walk::walk_function(self, it, flags);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        for it in it.declarations.iter().filter(|_| it.kind.is_const()) {
            if let BindingPattern::BindingIdentifier(id) = &it.id
                && let (Some(symbol), Some(init)) = (id.symbol_id.get(), &it.init)
            {
                self.plain.insert(symbol, self.is_plain(init));
            }
        }
        walk::walk_variable_declaration(self, it);
    }
}

struct Finder<'f, 's, 'a> {
    scoping: &'s Scoping,
    functions: Functions<'a>,
    /// Where statements start that are expressions. With a `[` there, one could go on from the
    /// line before.
    statements: FxHashSet<u32>,
    found: &'f mut dyn FnMut(&CallExpression<'a>),
}

impl<'a> Visit<'a> for Finder<'_, '_, 'a> {
    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        self.statements.insert(it.span.start);
        walk::walk_expression_statement(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(callee) = &it.callee
            && callee.property.name == "map"
            && !it.optional
            && !callee.optional
            && !matches!(callee.object, Expression::Super(_))
            && !self.statements.contains(&callee.object.span().start)
            && let [function] = &it.arguments[..]
            && let Some(function) = function.as_expression()
            && (self.functions.is_plain(function) || self.is_plain_name(function))
            && !changes(function, &callee.object)
        {
            (self.found)(it);
        }
        walk::walk_call_expression(self, it);
    }
}

impl Finder<'_, '_, '_> {
    fn is_plain_name(&self, it: &Expression<'_>) -> bool {
        let Expression::Identifier(id) = it.get_inner_expression() else {
            return false;
        };
        let reference = id.reference_id.get();
        let symbol = reference.and_then(|it| self.scoping.get_reference(it).symbol_id());
        symbol.is_some_and(|it| self.functions.plain.get(&it) == Some(&true))
    }
}

/// Whether a function seems to change the elements of `array` while `map` goes over them, which a
/// copy wouldn't show: it does so to something with this name.
fn changes(function: &Expression<'_>, array: &Expression<'_>) -> bool {
    let Some(name) = last_name(array) else {
        return false;
    };
    let mut changes = Changes { name, found: false };
    changes.visit_expression(function);
    changes.found
}

fn last_name<'e>(it: &'e Expression<'_>) -> Option<&'e str> {
    match it.get_inner_expression() {
        Expression::Identifier(it) => Some(it.name.as_str()),
        Expression::StaticMemberExpression(it) => Some(it.property.name.as_str()),
        Expression::PrivateFieldExpression(it) => Some(it.field.name.as_str()),
        _ => None,
    }
}

struct Changes<'n> {
    name: &'n str,
    found: bool,
}

impl<'a> Visit<'a> for Changes<'_> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let is_passed = |it: &Argument<'a>| {
            let it = it.as_expression();
            it.and_then(last_name) == Some(self.name)
        };
        self.found |= it.arguments.iter().any(is_passed);
        if let Expression::StaticMemberExpression(callee) = &it.callee {
            let is_change = matches!(
                callee.property.name.as_str(),
                "copyWithin"
                    | "fill"
                    | "pop"
                    | "push"
                    | "reverse"
                    | "shift"
                    | "sort"
                    | "splice"
                    | "unshift"
            );
            self.found |= is_change && last_name(&callee.object) == Some(self.name);
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_assignment_target(&mut self, it: &oxc_ast::ast::AssignmentTarget<'a>) {
        if let oxc_ast::ast::AssignmentTarget::ComputedMemberExpression(it) = it {
            self.found |= last_name(&it.object) == Some(self.name);
        }
        walk::walk_assignment_target(self, it);
    }
}

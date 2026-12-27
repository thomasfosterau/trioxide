//! Object patterns in loops and parameters, as declarations of their own.
//!
//! `for (const { a } of list) …` becomes `for (const it of list) { const { a } = it; … }`, and
//! `({ a }) => …` becomes `(it) => { const { a } = it; … }`, so that only declarations take
//! objects apart. This is only done where nothing can tell the difference.
//!
//! `const { a: { b }, c } = it;` becomes `const x = it, { a: y } = x, { b } = y, { c } = x;`.
//!
//! `(a, b = 1) => …` likewise becomes `(a, it) => { let b = it === void 0 ? 1 : it; … }`.
//!
//! `[a, b] = [b, a];` also becomes `{ const x = b; const y = a; a = x; b = y; }`,
//! `let [a, b] = [0, 1];` becomes `let a = 0, b = 1;`,
//! `({ a: x, b: y } = it);` becomes
//! `{ const s = it, { a: v } = s; x = v; const { b: w } = s; y = w; }`,
//! and `Array.from({ length: 3 }, (_, i) => i)` becomes `new Array(3).fill(0).map((_, i) => i)`.

use oxc_allocator::{Allocator, ArenaBox, ArenaVec, GetAllocator as _, TakeIn as _};
use oxc_ast::{
    ast::{
        Argument, ArrayAssignmentTarget, ArrayAssignmentTargetElement, ArrayExpression,
        ArrayExpressionElement, ArrayPatternElement, ArrowFunctionBody, ArrowFunctionExpression,
        AssignmentExpression, AssignmentTarget, AssignmentTargetMaybeDefault,
        AssignmentTargetProperty, BindingIdentifier, BindingPattern, BindingProperty, Declaration,
        ExportDeclaration, Expression, ForOfStatement, ForStatementLeft, FormalParameter,
        FormalParameters, Function, FunctionBody, IdentifierName, IdentifierReference,
        ObjectPattern, ObjectPropertyKind, Program, PropertyKey, Statement, VariableDeclaration,
        VariableDeclarationKind, VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::SPAN;
use oxc_str::Ident;
use oxc_syntax::{
    operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator},
    scope::ScopeFlags,
};
use rustc_hash::FxHashSet;
use trioxide_types::is_primitive_property;

use crate::{
    declared::{OBJECTS, typed_name, untyped_name},
    statics::original_name,
};

/// What V8 calls the value of a loop in its errors. No variable of the program has this name.
const ELEMENT: &str = ".for";

/// The start of the names of parameters that had patterns, which V8 has no name for either.
const PARAMETER: &str = ".parameter";

/// The start of the names of parameters that had default values, which the function's `length`
/// leaves out.
const DEFAULT: &str = ".default";

/// The start of the names of variables for the elements of an array that is taken apart at once.
const SWAPPED: &str = ".element";

/// The start of the names of variables for the properties that patterns take apart in turn.
const NESTED: &str = ".nested";

/// The start of the names of variables for the properties that an assignment takes from an object.
const TAKEN: &str = ".taken";

/// The start of the names of variables for objects with such properties.
const SOURCE: &str = ".source";

/// Whether an expression is a variable for a property that a pattern takes apart in turn.
pub fn is_nested(it: &Expression<'_>) -> bool {
    matches!(it, Expression::Identifier(id) if id.name.starts_with(NESTED))
}

/// Whether a variable with this name is for an object that patterns take apart in steps.
pub fn is_source(variable: &str) -> bool {
    variable.starts_with(SOURCE)
}

/// How the variables start that hold functions which the program calls where they are written.
const CALLED: &str = "called$f";

/// How errors refer to a variable, if this made it.
pub fn name_in_errors(variable: &str) -> &str {
    if variable.starts_with(PARAMETER) || variable.starts_with(DEFAULT) {
        ""
    } else if variable.starts_with(CALLED) {
        "(intermediate value)"
    } else {
        original_name(untyped_name(variable))
    }
}

/// Whether this is a variable for an element of an array that is taken apart at once.
pub fn is_swapped(it: &BindingPattern<'_>) -> bool {
    matches!(it, BindingPattern::BindingIdentifier(id) if id.name.starts_with(SWAPPED))
}

/// Whether this is a parameter that had a default value.
pub fn had_default(it: &BindingPattern<'_>) -> bool {
    matches!(it, BindingPattern::BindingIdentifier(id) if id.name.starts_with(DEFAULT))
}

/// The name of a parameter that is passed on as this one, the `index`th of its function.
pub fn parameter_like(it: &BindingPattern<'_>, index: usize) -> String {
    let start = if had_default(it) { DEFAULT } else { PARAMETER };
    format!("{start}.passed{index}")
}

/// Moves the patterns of a program into declarations. With `can_swap`, for programs that don't
/// change how arrays are iterated, it also replaces arrays that are only made to be taken apart,
/// and returns whether there were any.
pub fn lower<'a>(allocator: &'a Allocator, program: &mut Program<'a>, can_swap: bool) -> bool {
    let mut own = Declares(false);
    own.visit_program(program);
    let mut lowering = Lowering {
        ast: AstBuilder::from_program(allocator, program),
        can_swap,
        can_fill: can_swap && !own.0,
        has_swapped: false,
        steps: 0,
    };
    lowering.visit_program(program);
    lowering.has_swapped
}

struct Lowering<'a> {
    ast: AstBuilder<'a>,
    can_swap: bool,
    /// Whether `Array` is the global one too.
    can_fill: bool,
    has_swapped: bool,
    /// How many variables it has made for patterns inside others.
    steps: usize,
}

/// Whether one property after another can be taken from an object instead: a `...rest` leaves out
/// those before it, and a pattern without properties has errors of its own.
fn can_split(it: &ObjectPattern<'_>) -> bool {
    it.rest.is_none() && it.properties.iter().any(is_nested_property)
}

fn is_nested_property(it: &BindingProperty<'_>) -> bool {
    matches!(&it.value, BindingPattern::ObjectPattern(it)
        if it.rest.is_none()
            && matches!(it.properties.first(), Some(first)
                if matches!(first.key, PropertyKey::StaticIdentifier(_))))
}

/// The array that a statement makes only to assign its elements to as many targets.
fn swap<'e, 'a>(
    it: &'e mut Statement<'a>,
) -> Option<(
    &'e mut ArrayAssignmentTarget<'a>,
    &'e mut ArrayExpression<'a>,
)> {
    let Statement::ExpressionStatement(it) = it else {
        return None;
    };
    let Expression::AssignmentExpression(it) = &mut it.expression else {
        return None;
    };
    let it = &mut **it;
    // Only an assignment with `=` can have a pattern.
    let AssignmentTarget::ArrayAssignmentTarget(targets) = &mut it.left else {
        return None;
    };
    let Expression::ArrayExpression(values) = &mut it.right else {
        return None;
    };
    let is_target = |target: &ArrayAssignmentTargetElement<'_>| {
        let target = target.as_assignment_target();
        target.is_some_and(AssignmentTarget::is_simple_assignment_target)
    };
    let is_swap = targets.rest.is_none()
        && targets.elements.len() == values.elements.len()
        && targets.elements.iter().all(is_target)
        && values.elements.iter().all(is_nameless);
    is_swap.then_some((targets, values))
}

/// Whether a declarator makes an array only to give its elements to as many variables.
fn is_apart(it: &VariableDeclarator<'_>) -> bool {
    let (BindingPattern::ArrayPattern(variables), Some(Expression::ArrayExpression(values))) =
        (&it.id, &it.init)
    else {
        return false;
    };
    let is_variable = |it: &ArrayPatternElement<'_>| {
        let it = it.as_binding_pattern();
        it.is_some_and(BindingPattern::is_binding_identifier)
    };
    variables.rest.is_none()
        && variables.elements.len() == values.elements.len()
        && variables.elements.iter().all(is_variable)
        && values.elements.iter().all(is_nameless)
}

/// Whether an element of an array is a value that a variable wouldn't give a name.
fn is_nameless(it: &ArrayExpressionElement<'_>) -> bool {
    let value = it.as_expression();
    value.is_some_and(|it| !it.is_anonymous_function_definition())
}

/// Whether evaluating an expression runs no code that could read a variable.
fn is_still(it: &Expression<'_>) -> bool {
    match it {
        Expression::Identifier(_) => true,
        Expression::UnaryExpression(it) => it.argument.is_literal(),
        it => it.is_literal(),
    }
}

/// The assignment of a statement that takes an object apart, if it gives properties with fixed
/// names to variables or fields of `this`. Finding those has no effects, so it doesn't matter when
/// that happens.
fn taking<'e, 'a>(it: &'e mut Statement<'a>) -> Option<&'e mut AssignmentExpression<'a>> {
    let Statement::ExpressionStatement(it) = it else {
        return None;
    };
    let Expression::AssignmentExpression(it) = it.expression.without_parentheses_mut() else {
        return None;
    };
    let AssignmentTarget::ObjectAssignmentTarget(pattern) = &it.left else {
        return None;
    };
    let is_target = |it: &AssignmentTarget<'_>| match it {
        AssignmentTarget::AssignmentTargetIdentifier(_) => true,
        AssignmentTarget::StaticMemberExpression(it) => {
            matches!(it.object, Expression::ThisExpression(_))
        }
        _ => false,
    };
    // A function would get another name.
    let is_default = |it: &Expression<'_>| !it.is_anonymous_function_definition();
    let is_plain = |it: &AssignmentTargetProperty<'_>| match it {
        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(it) => {
            it.init.as_ref().is_none_or(is_default)
        }
        AssignmentTargetProperty::AssignmentTargetPropertyProperty(it) => {
            matches!(it.name, PropertyKey::StaticIdentifier(_))
                && match &it.binding {
                    AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(it) => {
                        is_target(&it.binding) && is_default(&it.init)
                    }
                    target => is_target(target.to_assignment_target()),
                }
        }
    };
    let is_taking = pattern.rest.is_none()
        && !pattern.properties.is_empty()
        && pattern.properties.iter().all(is_plain);
    is_taking.then_some(&mut **it)
}

impl<'a> Lowering<'a> {
    /// Appends declarators for the variables that [`is_apart`] tells of. All values come before the
    /// variables if they could see one.
    fn take_apart(&mut self, it: VariableDeclarator<'a>, into: &mut Vec<VariableDeclarator<'a>>) {
        let VariableDeclarator { id, init, .. } = it;
        let (
            BindingPattern::ArrayPattern(mut variables),
            Some(Expression::ArrayExpression(mut values)),
        ) = (id, init)
        else {
            return;
        };
        let mut names: FxHashSet<&str> = FxHashSet::default();
        for it in &variables.elements {
            let it = it.as_binding_pattern();
            names.extend(
                it.and_then(BindingPattern::get_binding_identifier)
                    .map(|it| it.name.as_str()),
            );
        }
        let mut mentions = Mentions {
            names: &names,
            found: false,
        };
        for it in &values.elements {
            mentions.visit_array_expression_element(it);
        }
        let mut others = values
            .elements
            .iter()
            .skip(1)
            .filter_map(|it| it.as_expression());
        let is_seen = mentions.found || !others.all(is_still);
        let variables = variables.elements.take_in(&self.ast).into_iter();
        let values = values.elements.take_in(&self.ast);
        let mut first = Vec::new();
        let mut last = Vec::new();
        for (variable, value) in variables.zip(values) {
            let variable = variable.into_binding_pattern();
            let value = value.into_expression();
            if !is_seen || value.is_literal() {
                last.push((variable, value));
                continue;
            }
            let (element, name) = self.step(SWAPPED);
            first.push((element, value));
            last.push((variable, Expression::new_identifier(SPAN, name, &self.ast)));
        }
        first.append(&mut last);
        into.extend(first.into_iter().map(|(variable, value)| {
            VariableDeclarator::new(SPAN, variable, None, Some(value), false, &self.ast)
        }));
    }

    /// The statements that take one property after another from an object and assign it.
    fn taken(&mut self, it: &mut AssignmentExpression<'a>) -> Option<Statement<'a>> {
        let AssignmentTarget::ObjectAssignmentTarget(pattern) = &mut it.left else {
            return None;
        };
        let properties = pattern.properties.take_in(&self.ast);
        let mut value = it.right.take_in(&self.ast);
        let mut statements = Vec::new();
        let source = (properties.len() > 1).then(|| self.step(SOURCE));
        let source = source.map(|(variable, name)| {
            let value = std::mem::replace(
                &mut value,
                Expression::new_identifier(SPAN, name, &self.ast),
            );
            let kind = VariableDeclarationKind::Const;
            statements.push(self.declaration(kind, variable, value));
            name
        });
        let mut value = Some(value);
        for property in properties {
            let (key, target, default) = match property {
                AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(it) => {
                    let it = it.unbox();
                    let key = PropertyKey::new_static_identifier(SPAN, it.binding.name, &self.ast);
                    let target = AssignmentTarget::AssignmentTargetIdentifier(ArenaBox::new_in(
                        it.binding, &self.ast,
                    ));
                    (key, target, it.init)
                }
                AssignmentTargetProperty::AssignmentTargetPropertyProperty(it) => {
                    let it = it.unbox();
                    match it.binding {
                        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(target) => {
                            let target = target.unbox();
                            (it.name, target.binding, Some(target.init))
                        }
                        target => (it.name, target.into_assignment_target(), None),
                    }
                }
            };
            let (mut variable, name) = self.step(TAKEN);
            if let Some(default) = default {
                variable =
                    BindingPattern::new_assignment_pattern(SPAN, variable, default, &self.ast);
            }
            let property = BindingProperty::new(SPAN, key, variable, false, &self.ast);
            let properties = ArenaVec::from_iter_in([property], &self.ast);
            let pattern = BindingPattern::new_object_pattern(SPAN, properties, None, &self.ast);
            let value = value
                .take()
                .or_else(|| Some(Expression::new_identifier(SPAN, source?, &self.ast)))?;
            statements.push(self.declaration(VariableDeclarationKind::Const, pattern, value));
            let value = Expression::new_identifier(SPAN, name, &self.ast);
            statements.push(self.assignment(target, value));
        }
        let statements = ArenaVec::from_iter_in(statements, &self.ast.allocator());
        Some(Statement::new_block_statement(SPAN, statements, &self.ast))
    }

    fn assignment(&self, target: AssignmentTarget<'a>, value: Expression<'a>) -> Statement<'a> {
        let operator = AssignmentOperator::Assign;
        let assignment =
            Expression::new_assignment_expression(SPAN, operator, target, value, &self.ast);
        Statement::new_expression_statement(SPAN, assignment, &self.ast)
    }

    /// The statements that evaluate all `values` and then assign them to the `targets`.
    fn swapped(
        &mut self,
        targets: &mut ArrayAssignmentTarget<'a>,
        values: &mut ArrayExpression<'a>,
    ) -> Statement<'a> {
        let mut statements = Vec::new();
        let mut assignments = Vec::new();
        let targets = targets.elements.take_in(&self.ast);
        let values = values.elements.take_in(&self.ast);
        for (index, (target, value)) in targets.into_iter().zip(values).enumerate() {
            let name = self.name(&format!("{SWAPPED}{index}"));
            let variable = BindingPattern::new_binding_identifier(SPAN, name, &self.ast);
            let kind = VariableDeclarationKind::Const;
            let mut value = value.into_expression();
            if !value.is_literal() {
                statements.push(self.declaration(kind, variable, value));
                value = Expression::new_identifier(SPAN, name, &self.ast);
            }
            assignments.push(self.assignment(target.into_assignment_target(), value));
        }
        statements.append(&mut assignments);
        let statements = ArenaVec::from_iter_in(statements, &self.ast.allocator());
        Statement::new_block_statement(SPAN, statements, &self.ast)
    }

    /// `new Array(length).fill(0).map(function)`, which can be a typed list.
    fn mapped(&self, length: Expression<'a>, function: Argument<'a>) -> Expression<'a> {
        let ast = &self.ast;
        let number = |value| Expression::new_numeric_literal(SPAN, value, None, ast);
        // What `ToLength` makes of any length that there is memory for.
        let is_length = matches!(&length, Expression::NumericLiteral(it)
            if it.value.fract() == 0.0 && it.value < f64::from(u32::MAX));
        let length = if is_length {
            length
        } else {
            let math = Expression::new_identifier(SPAN, self.name("Math"), ast);
            let whole = self.call(math, "trunc", [Argument::from(length)]);
            let or = LogicalOperator::Or;
            let whole = Expression::new_logical_expression(SPAN, whole, or, number(0.0), ast);
            let math = Expression::new_identifier(SPAN, self.name("Math"), ast);
            self.call(
                math,
                "max",
                [Argument::from(whole), Argument::from(number(0.0))],
            )
        };
        let array = Expression::new_identifier(SPAN, self.name("Array"), ast);
        let array =
            Expression::new_new_expression(SPAN, array, None, [Argument::from(length)], ast);
        let filled = self.call(array, "fill", [Argument::from(number(0.0))]);
        self.call(filled, "map", [function])
    }

    fn call<const N: usize>(
        &self,
        object: Expression<'a>,
        method: &str,
        arguments: [Argument<'a>; N],
    ) -> Expression<'a> {
        let property = IdentifierName::new(SPAN, self.name(method), &self.ast);
        let callee =
            Expression::new_static_member_expression(SPAN, object, property, false, &self.ast);
        Expression::new_call_expression(SPAN, callee, None, arguments, false, &self.ast)
    }

    /// `kind pattern = value;`
    fn declaration(
        &mut self,
        kind: VariableDeclarationKind,
        pattern: BindingPattern<'a>,
        value: Expression<'a>,
    ) -> Statement<'a> {
        let declarator =
            VariableDeclarator::new(SPAN, pattern, None, Some(value), false, &self.ast);
        let mut declarators = Vec::new();
        self.split(declarator, &mut declarators);
        let declarators = ArenaVec::from_iter_in(declarators, &self.ast);
        Statement::new_variable_declaration(SPAN, kind, declarators, false, &self.ast)
    }

    /// A new variable for a step of taking an object apart, and its name.
    fn step(&mut self, start: &str) -> (BindingPattern<'a>, Ident<'a>) {
        let name = self.name(&format!("{start}{}", self.steps));
        self.steps += 1;
        let variable = BindingPattern::new_binding_identifier(SPAN, name, &self.ast);
        (variable, name)
    }

    /// Appends declarators that do the same as `it` in the same order, none of which has an
    /// object pattern inside another.
    fn split(&mut self, mut it: VariableDeclarator<'a>, into: &mut Vec<VariableDeclarator<'a>>) {
        let (BindingPattern::ObjectPattern(pattern), Some(value)) = (&mut it.id, &mut it.init)
        else {
            into.push(it);
            return;
        };
        if !can_split(pattern) {
            into.push(it);
            return;
        }
        let nested = pattern.properties.iter().position(is_nested_property);
        let mut value = value.take_in(&self.ast);
        let span = it.span;
        // Later properties are taken from the same object.
        let source = if nested.is_some_and(|at| at + 1 < pattern.properties.len()) {
            let (variable, name) = self.step(SOURCE);
            into.push(VariableDeclarator::new(
                span,
                variable,
                None,
                Some(value),
                false,
                &self.ast,
            ));
            value = Expression::new_identifier(SPAN, name, &self.ast);
            Some(name)
        } else {
            None
        };
        let mut value = Some(value);
        let mut taken = Vec::new();
        let mut properties = pattern.properties.take_in(&self.ast).into_iter().peekable();
        while let Some(mut property) = properties.next() {
            let inner = is_nested_property(&property).then(|| {
                let (variable, name) = self.step(NESTED);
                (std::mem::replace(&mut property.value, variable), name)
            });
            taken.push(property);
            if inner.is_none() && properties.peek().is_some() {
                continue;
            }
            let object = value
                .take()
                .or_else(|| Some(Expression::new_identifier(SPAN, source?, &self.ast)));
            let taken = ArenaVec::from_iter_in(taken.drain(..), &self.ast);
            let taken = BindingPattern::new_object_pattern(SPAN, taken, None, &self.ast);
            into.push(VariableDeclarator::new(
                span, taken, None, object, false, &self.ast,
            ));
            if let Some((pattern, name)) = inner {
                let object = Expression::new_identifier(SPAN, name, &self.ast);
                let inner =
                    VariableDeclarator::new(SPAN, pattern, None, Some(object), false, &self.ast);
                self.split(inner, into);
            }
        }
    }

    fn name(&self, name: &str) -> Ident<'a> {
        Ident::from_str_in(name, &self.ast)
    }

    /// `name === void 0 ? value : name`
    fn or_default(&self, name: Ident<'a>, value: Expression<'a>) -> Expression<'a> {
        let ast = &self.ast;
        let zero = Expression::new_numeric_literal(SPAN, 0.0, None, ast);
        let undefined = Expression::new_unary_expression(SPAN, UnaryOperator::Void, zero, ast);
        let read = || Expression::new_identifier(SPAN, name, ast);
        let equality = BinaryOperator::StrictEquality;
        let test = Expression::new_binary_expression(SPAN, read(), equality, undefined, ast);
        Expression::new_conditional_expression(SPAN, test, value, read(), ast)
    }

    /// Replaces the patterns and default values of parameters by variables, and returns the declarations that take
    /// their values apart.
    fn parameters(&mut self, it: &mut FormalParameters<'a>) -> Vec<Statement<'a>> {
        let mut declarations = Vec::new();
        for (index, item) in it.items.iter_mut().enumerate() {
            let default = item.initializer.take();
            if default.is_none() && !is_pattern(&item.pattern) {
                continue;
            }
            let start = if default.is_some() {
                DEFAULT
            } else {
                PARAMETER
            };
            let name = format!("{start}{index}");
            let name = if default.is_none() && takes_object(&item.pattern) {
                self.name(&typed_name(&name, OBJECTS))
            } else {
                self.name(&name)
            };
            let variable = BindingPattern::new_binding_identifier(SPAN, name, &self.ast);
            let pattern = std::mem::replace(&mut item.pattern, variable);
            let value = match default {
                Some(default) => self.or_default(name, default.unbox()),
                None => Expression::new_identifier(SPAN, name, &self.ast),
            };
            declarations.push(self.declaration(VariableDeclarationKind::Let, pattern, value));
        }
        declarations
    }

    fn prepend(&self, declarations: Vec<Statement<'a>>, body: &mut FunctionBody<'a>) {
        let statements = body.statements.take_in(&self.ast);
        let all = declarations.into_iter().chain(statements);
        body.statements = ArenaVec::from_iter_in(all, &self.ast.allocator());
    }
}

/// Whether a pattern takes apart what is declared to be an object: it has a property that is
/// declared, and that no primitive value has.
fn takes_object(it: &BindingPattern<'_>) -> bool {
    let BindingPattern::ObjectPattern(it) = it else {
        return false;
    };
    it.properties.iter().any(|it| {
        let name = it.value.get_binding_identifier();
        matches!(&it.key, PropertyKey::StaticIdentifier(key) if !is_primitive_property(&key.name))
            && name.is_some_and(|it| untyped_name(&it.name) != it.name)
    })
}

fn is_pattern(it: &BindingPattern<'_>) -> bool {
    matches!(
        it,
        BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_)
    )
}

/// Whether the patterns and default values among the parameters can be moved: they can't
/// mention later parameters, which aren't initialised by then.
fn can_move(it: &FormalParameters<'_>) -> bool {
    let has_any = it
        .items
        .iter()
        .any(|item| item.initializer.is_some() || is_pattern(&item.pattern));
    if !has_any || it.rest.is_some() || it.items.iter().any(|it| !it.decorators.is_empty()) {
        return false;
    }
    let mut later = FxHashSet::default();
    it.items.iter().rev().all(|item| {
        let ids = item.pattern.get_binding_identifiers();
        // A pattern's default values can use the variables before them in it.
        if item.initializer.is_some() {
            later.extend(ids.iter().map(|id| id.name.as_str()));
        }
        let mut mentions = Mentions {
            names: &later,
            found: false,
        };
        mentions.visit_formal_parameter(item);
        let found = mentions.found;
        later.extend(ids.iter().map(|id| id.name.as_str()));
        !found
    })
}

/// Whether nothing can tell when the default values of the parameters are evaluated, and there are
/// no patterns.
fn has_literals(it: &FormalParameters<'_>) -> bool {
    it.items.iter().all(|item| {
        let default = item.initializer.as_ref();
        !is_pattern(&item.pattern) && default.is_none_or(|it| it.is_literal())
    })
}

/// Finds out whether code mentions one of some variables.
struct Mentions<'n> {
    names: &'n FxHashSet<&'n str>,
    found: bool,
}

impl<'a> Visit<'a> for Mentions<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.found |= self.names.contains(it.name.as_str());
    }
}

/// Finds out whether a function's body has something that sees how its parameters are declared:
/// `arguments`, `eval`, or a `var` or function with the name of one.
struct Body<'n> {
    names: &'n FxHashSet<String>,
    /// What the parameters mention, which can't be moved to where the body has its own.
    mentioned: FxHashSet<String>,
    /// Whether this is in the parameters.
    is_before: bool,
    depth: usize,
    found: bool,
}

impl<'a> Visit<'a> for Body<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.found |= matches!(it.name.as_str(), "arguments" | "eval");
        if self.is_before {
            self.mentioned.insert(it.name.to_string());
        }
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        let can_hide = !self.is_before && self.depth == 0;
        self.found |= can_hide && self.mentioned.contains(it.name.as_str());
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if self.depth == 0 && it.kind.is_var() {
            let mut declarations = it.declarations.iter();
            self.found |= declarations.any(|it| {
                let mut ids = it.id.get_binding_identifiers().into_iter();
                ids.any(|id| self.names.contains(id.name.as_str()))
            });
        }
        walk::walk_variable_declaration(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let id = it.id.as_ref().filter(|_| it.is_declaration());
        self.found |= id.is_some_and(|id| self.names.contains(id.name.as_str()));
        if let Some(id) = id {
            self.visit_binding_identifier(id);
        }
        self.depth += 1;
        walk::walk_function(self, it, flags);
        self.depth -= 1;
    }
}

fn is_hidden_from(it: &FormalParameters<'_>, visit: impl FnOnce(&mut Body<'_>)) -> bool {
    let ids = it.items.iter();
    let names = ids
        .flat_map(|item| item.pattern.get_binding_identifiers())
        .map(|id| id.name.to_string())
        .collect();
    let mut body = Body {
        names: &names,
        mentioned: FxHashSet::default(),
        is_before: true,
        depth: 0,
        found: false,
    };
    for item in &it.items {
        body.visit_formal_parameter(item);
    }
    body.is_before = false;
    visit(&mut body);
    !body.found
}

/// The length and function of `Array.from({ length }, (_, index) => …)`, if the function doesn't
/// use what is always `undefined`.
fn filled<'e, 'a>(
    it: &'e mut Expression<'a>,
) -> Option<(&'e mut Expression<'a>, &'e mut Argument<'a>)> {
    let Expression::CallExpression(it) = it else {
        return None;
    };
    let is_from = !it.optional
        && matches!(&it.callee, Expression::StaticMemberExpression(it)
            if !it.optional
                && it.property.name == "from"
                && matches!(&it.object, Expression::Identifier(id) if id.name == "Array"));
    let [Argument::ObjectExpression(object), function] = &mut it.arguments[..] else {
        return None;
    };
    let [ObjectPropertyKind::ObjectProperty(property)] = &mut object.properties[..] else {
        return None;
    };
    let is_length = matches!(&property.key, PropertyKey::StaticIdentifier(it) if it.name == "length")
        && !matches!(property.value, Expression::FunctionExpression(_));
    let Argument::ArrowFunctionExpression(arrow) = &*function else {
        return None;
    };
    let is_plain =
        |it: &FormalParameter<'_>| it.pattern.is_binding_identifier() && it.initializer.is_none();
    let can_replace = arrow.params.rest.is_none()
        && arrow.params.items.len() <= 2
        && arrow.params.items.iter().all(is_plain)
        && arrow.params.items.first().is_none_or(|first| {
            let names = first.pattern.get_binding_identifiers();
            let mut uses = Uses {
                name: names.first().map_or("", |it| it.name.as_str()),
                found: false,
            };
            uses.visit_arrow_function_body(&arrow.body);
            !uses.found
        });
    (is_from && is_length && can_replace).then_some((&mut property.value, function))
}

/// Finds out whether a function mentions a variable.
struct Uses<'n> {
    name: &'n str,
    found: bool,
}

impl<'a> Visit<'a> for Uses<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.found |= it.name == self.name;
    }
}

/// Finds out whether a program has a variable `Array` or `Math` of its own.
struct Declares(bool);

impl<'a> Visit<'a> for Declares {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.0 |= matches!(it.name.as_str(), "Array" | "Math");
    }
}

impl<'a> VisitMut<'a> for Lowering<'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        walk_mut::walk_expression(self, it);
        if !self.can_fill {
            return;
        }
        let Some((length, function)) = filled(it) else {
            return;
        };
        let (length, function) = (length.take_in(&self.ast), function.take_in(&self.ast));
        *it = self.mapped(length, function);
        self.has_swapped = true;
    }

    fn visit_statement(&mut self, it: &mut Statement<'a>) {
        walk_mut::walk_statement(self, it);
        if self.can_swap
            && let Some((targets, values)) = swap(it)
        {
            *it = self.swapped(targets, values);
            self.has_swapped = true;
        }
        if let Some(assignment) = taking(it)
            && let Some(taken) = self.taken(assignment)
        {
            *it = taken;
        }
    }

    fn visit_variable_declaration(&mut self, it: &mut VariableDeclaration<'a>) {
        walk_mut::walk_variable_declaration(self, it);
        let has_nested = it.declarations.iter().any(|it| {
            matches!(&it.id, BindingPattern::ObjectPattern(pattern) if can_split(pattern))
                && it.init.is_some()
        });
        let has_arrays =
            self.can_swap && !it.kind.is_using() && it.declarations.iter().any(is_apart);
        if !has_nested && !has_arrays {
            return;
        }
        let mut declarators = Vec::new();
        for declarator in it.declarations.take_in(&self.ast) {
            if has_arrays && is_apart(&declarator) {
                self.take_apart(declarator, &mut declarators);
                self.has_swapped = true;
            } else {
                self.split(declarator, &mut declarators);
            }
        }
        it.declarations = ArenaVec::from_iter_in(declarators, &self.ast);
    }

    /// Every variable of the declaration is an export.
    fn visit_export_declaration(&mut self, it: &mut ExportDeclaration<'a>) {
        if let Declaration::VariableDeclaration(it) = &mut it.declaration {
            walk_mut::walk_variable_declaration(self, it);
        } else {
            walk_mut::walk_export_declaration(self, it);
        }
    }

    fn visit_for_of_statement(&mut self, it: &mut ForOfStatement<'a>) {
        walk_mut::walk_for_of_statement(self, it);
        let ForStatementLeft::VariableDeclaration(left) = &mut it.left else {
            return;
        };
        let kind = left.kind;
        if !matches!(
            kind,
            VariableDeclarationKind::Let | VariableDeclarationKind::Const
        ) {
            return;
        }
        let [declarator] = &mut left.declarations[..] else {
            return;
        };
        if !matches!(declarator.id, BindingPattern::ObjectPattern(_)) {
            return;
        }
        let name = self.name(ELEMENT);
        let variable = BindingPattern::new_binding_identifier(SPAN, name, &self.ast);
        let pattern = std::mem::replace(&mut declarator.id, variable);
        let value = Expression::new_identifier(SPAN, name, &self.ast);
        let declaration = self.declaration(kind, pattern, value);
        let body = it.body.take_in(&self.ast);
        it.body = Statement::new_block_statement(SPAN, [declaration, body], &self.ast);
    }

    fn visit_function(&mut self, it: &mut Function<'a>, flags: ScopeFlags) {
        walk_mut::walk_function(self, it, flags);
        // Calling a generator evaluates its patterns, but not its body.
        if it.generator && !has_literals(&it.params) || !can_move(&it.params) {
            return;
        }
        let Some(body) = &mut it.body else { return };
        if is_hidden_from(&it.params, |found| found.visit_function_body(body)) {
            let declarations = self.parameters(&mut it.params);
            self.prepend(declarations, body);
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &mut ArrowFunctionExpression<'a>) {
        walk_mut::walk_arrow_function_expression(self, it);
        if !can_move(&it.params)
            || !is_hidden_from(&it.params, |found| {
                found.visit_arrow_function_body(&it.body);
            })
        {
            return;
        }
        let declarations = self.parameters(&mut it.params);
        if let ArrowFunctionBody::FunctionBody(body) = &mut it.body {
            self.prepend(declarations, body);
            return;
        }
        let value = it.body.take_in(&self.ast).into_expression();
        let result = Statement::new_return_statement(SPAN, Some(value), &self.ast);
        let statements = declarations.into_iter().chain([result]);
        it.body = ArrowFunctionBody::FunctionBody(FunctionBody::boxed(
            SPAN,
            ArenaVec::new_in(&self.ast.allocator()),
            ArenaVec::from_iter_in(statements, &self.ast.allocator()),
            &self.ast,
        ));
    }
}

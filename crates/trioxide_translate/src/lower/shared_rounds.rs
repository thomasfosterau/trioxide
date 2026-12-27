//! Loops whose rounds several threads can share: those that only calculate with Numbers, and
//! only change elements of typed arrays and variables of their own.
//!
//! Which elements a round changes depends on values that only the program knows, such as the
//! width of an image. So the generated code finds out before the loop, with a `js::Span` for each
//! index, whether two rounds could use the same element. That none does is likely for the loops
//! this accepts: each index is made of the loop's variable, the variables of loops inside it and
//! what stays the same.

use std::fmt::Write as _;

use oxc_ast::ast::{
    BinaryExpression, BindingPattern, Expression, ForStatement, ForStatementInit,
    IdentifierReference, MemberExpression, SimpleAssignmentTarget, Statement, VariableDeclaration,
    VariableDeclarationKind,
};
use oxc_syntax::{
    operator::{AssignmentOperator, BinaryOperator, UnaryOperator, UpdateOperator},
    symbol::SymbolId,
};
use rustc_hash::FxHashMap;

use super::{Capture, Lowerer};
use crate::analysis::{MathFunction, Storage, Type};

/// How many rounds a loop is taken to have if nothing tells before it runs.
const UNKNOWN_ROUNDS: &str = "8.0";

/// How many simple operations a call of a function of `Math` is taken to be.
const MATH: u32 = 5;

/// The code around the rounds of a loop that threads can share.
pub(super) struct SharedRounds {
    /// Up to the loop, in a closure.
    pub open: String,
    pub variable: String,
    /// The variable with the first value that is for other rounds.
    pub end: String,
}

/// `for (…; variable + offset < limit; variable += step)`.
struct Head<'e, 'a> {
    variable: SymbolId,
    offset: i32,
    limit: &'e Expression<'a>,
    /// The function that makes something of a first value and the limit.
    until: &'static str,
    step: i32,
}

/// How many operations something takes.
#[derive(Default)]
struct Cost {
    simple: u32,
    /// Code for those of the loops in it.
    loops: String,
}

impl Cost {
    fn code(&self) -> String {
        format!("({}.0{})", self.simple, self.loops)
    }
}

/// Code for the `js::Span` of an index.
#[derive(Debug, Clone)]
struct Place {
    code: String,
    /// Whether it depends on the loop's variable.
    varies: bool,
}

impl Place {
    fn same(number: &str) -> Self {
        Self {
            code: format!("js::Span::of({number})"),
            varies: false,
        }
    }
}

/// A typed array that a loop uses.
struct UsedArray {
    /// The variable for its elements.
    view: String,
    /// The indexes that it is changed at. `None` for one that can't be calculated.
    written: Vec<Option<Place>>,
    /// Those that it is only read at.
    read: Vec<Option<Place>>,
}

/// What is known about a loop so far.
struct Found {
    variable: SymbolId,
    /// The variables that a round declares, with the span of what each can hold.
    own: FxHashMap<SymbolId, Option<Place>>,
    /// The variables from outside that it reads.
    outer: Vec<SymbolId>,
    arrays: Vec<UsedArray>,
    /// Code that declares the spans.
    spans: String,
    /// Of each of the loops around what is looked at.
    costs: Vec<Cost>,
    labels: Vec<String>,
}

impl Found {
    fn add_cost(&mut self, operations: u32) {
        if let Some(cost) = self.costs.last_mut() {
            cost.simple += operations;
        }
    }

    fn is_changing(&self, symbol: SymbolId) -> bool {
        symbol == self.variable || self.own.contains_key(&symbol)
    }
}

impl<'a> Lowerer<'_, 'a> {
    /// The code to share the rounds of a loop, whose variables are declared by then.
    pub(super) fn shared_rounds(&mut self, it: &ForStatement<'a>) -> Option<SharedRounds> {
        // Nothing else is known to run no code of the program.
        if self.is_shared || self.array_views.is_empty() {
            return None;
        }
        let head = self.loop_head(it)?;
        let mut found = Found {
            variable: head.variable,
            own: FxHashMap::default(),
            outer: Vec::new(),
            arrays: Vec::new(),
            spans: String::new(),
            costs: vec![Cost::default()],
            labels: Vec::new(),
        };
        self.shares(&it.body, &mut found)?;
        self.shares_value(it.test.as_ref()?, &mut found)?;
        if !self.stays(head.limit, &found) {
            return None;
        }
        let apart = are_apart(&found.arrays)?;

        let variable = self.name(Capture::Symbol(head.variable));
        let end = self.unique("end");
        let limit = self.expression(head.limit).to_number();
        let mut open = String::new();
        for array in &found.arrays {
            let _ = write!(open, "{}.is_known() && ", array.view);
        }
        let mut copied: Vec<String> = found.arrays.iter().map(|it| it.view.clone()).collect();
        for symbol in &found.outer {
            copied.push(self.name(Capture::Symbol(*symbol)));
        }
        // The closures borrow copies: borrowed themselves, the variables would stay in memory in
        // the ordinary loop, which made it up to 1.4 times slower.
        let copied = copied.join(", ");
        let Head {
            offset,
            until,
            step,
            ..
        } = head;
        let cost = found.costs[0].code();
        let spans = &found.spans;
        let _ = write!(
            open,
            "{{ let ({copied},) = ({copied},); js::share_rounds(js::Rounds::{until}({variable}, {offset}, {limit}, {step}), \
             || Ok({cost}), |rounds| {{ {spans} Ok({apart}) }}, \
             |mut {variable}: i64, {end}: i64| -> js::Completion<()> {{ \
             let ({copied},) = ({copied},);"
        );
        Some(SharedRounds {
            open: format!("({open}"),
            variable,
            end,
        })
    }

    /// How a loop counts, if that is up by the same integer in each round and nothing else changes
    /// its variable.
    fn loop_head<'e>(&self, it: &'e ForStatement<'a>) -> Option<Head<'e, 'a>> {
        let Some(ForStatementInit::VariableDeclaration(declaration)) = &it.init else {
            return None;
        };
        let (target, step) = match it.update.as_ref()?.get_inner_expression() {
            Expression::UpdateExpression(it) if it.operator == UpdateOperator::Increment => {
                (&it.argument, 1)
            }
            Expression::AssignmentExpression(it) if it.operator == AssignmentOperator::Addition => {
                let step = literal(&it.right).filter(|step| *step > 0)?;
                (it.left.as_simple_assignment_target()?, step)
            }
            _ => return None,
        };
        let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = target else {
            return None;
        };
        let variable = self.symbol(id)?;
        let is_declared = declaration.kind == VariableDeclarationKind::Let
            && declaration.declarations.iter().any(|it| {
                matches!(&it.id, BindingPattern::BindingIdentifier(id)
                    if id.symbol_id.get() == Some(variable) && it.init.is_some())
            });
        let writes = self.module.scoping.get_resolved_references(variable);
        let is_counter = self.variable(variable).is_some_and(|it| {
            it.storage == Storage::Local && it.ty == Type::Number && it.range.is_some()
        });
        if !is_declared || !is_counter || writes.filter(|it| it.is_write()).count() != 1 {
            return None;
        }

        let (counted, limit, until) = compared(it.test.as_ref()?)?;
        Some(Head {
            variable,
            offset: self.offset(counted, variable)?,
            limit,
            until,
            step,
        })
    }

    /// The literal that is added to a variable, or 0.
    pub(super) fn offset(&self, it: &Expression<'a>, variable: SymbolId) -> Option<i32> {
        let is_variable = |it: &Expression<'a>| {
            matches!(it.get_inner_expression(), Expression::Identifier(id)
                if self.symbol(id) == Some(variable))
        };
        if is_variable(it) {
            return Some(0);
        }
        let Expression::BinaryExpression(it) = it.get_inner_expression() else {
            return None;
        };
        match it.operator {
            BinaryOperator::Addition if is_variable(&it.left) => literal(&it.right),
            BinaryOperator::Addition if is_variable(&it.right) => literal(&it.left),
            BinaryOperator::Subtraction if is_variable(&it.left) => {
                literal(&it.right)?.checked_neg()
            }
            _ => None,
        }
    }

    /// Looks at a statement of a round. `None` if other rounds could tell that it ran, or if it
    /// leaves the loop.
    fn shares(&mut self, it: &Statement<'a>, found: &mut Found) -> Option<()> {
        match it {
            Statement::EmptyStatement(_) => {}
            Statement::BlockStatement(it) => {
                for it in &it.body {
                    self.shares(it, found)?;
                }
            }
            Statement::ExpressionStatement(it) => self.shares_effect(&it.expression, found)?,
            Statement::VariableDeclaration(it) => self.shares_variables(it, found)?,
            Statement::IfStatement(it) => {
                self.shares_value(&it.test, found)?;
                self.shares(&it.consequent, found)?;
                if let Some(it) = &it.alternate {
                    self.shares(it, found)?;
                }
            }
            Statement::ForStatement(it) => self.shares_loop(it, found)?,
            Statement::WhileStatement(it) => {
                found.costs.push(Cost::default());
                self.shares_value(&it.test, found)?;
                self.shares(&it.body, found)?;
                close_loop(UNKNOWN_ROUNDS, found);
            }
            Statement::DoWhileStatement(it) => {
                found.costs.push(Cost::default());
                self.shares(&it.body, found)?;
                self.shares_value(&it.test, found)?;
                close_loop(UNKNOWN_ROUNDS, found);
            }
            Statement::LabeledStatement(it) => {
                found.labels.push(it.label.name.to_string());
                self.shares(&it.body, found)?;
                found.labels.pop();
            }
            // Out of a loop in the round, or on to the next round.
            Statement::BreakStatement(it) => match &it.label {
                Some(label) => is_inside(&label.name, found)?,
                None => (found.costs.len() > 1).then_some(())?,
            },
            Statement::ContinueStatement(it) => {
                if let Some(label) = &it.label {
                    is_inside(&label.name, found)?;
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn shares_variables(&mut self, it: &VariableDeclaration<'a>, found: &mut Found) -> Option<()> {
        if it.kind.is_var() || it.kind.is_using() {
            return None;
        }
        for it in &it.declarations {
            let BindingPattern::BindingIdentifier(id) = &it.id else {
                return None;
            };
            let symbol = id.symbol_id.get()?;
            self.is_plain_number(symbol).then_some(())?;
            let mut span = None;
            if let Some(init) = &it.init {
                self.shares_value(init, found)?;
                if !self.module.scoping.symbol_is_mutated(symbol) {
                    span = self.span(init, found);
                }
            }
            self.own(symbol, span, found);
        }
        Some(())
    }

    /// Notes a variable that a round declares.
    fn own(&mut self, symbol: SymbolId, span: Option<Place>, found: &mut Found) {
        let span = span.map(|Place { code, varies }| {
            let name = self.unique("span");
            let _ = write!(found.spans, "let {name} = {code}; ");
            Place { code: name, varies }
        });
        found.own.insert(symbol, span);
    }

    fn shares_loop(&mut self, it: &ForStatement<'a>, found: &mut Found) -> Option<()> {
        if let Some(init) = &it.init {
            match init {
                ForStatementInit::VariableDeclaration(it) => self.shares_variables(it, found)?,
                init => self.shares_effect(init.as_expression()?, found)?,
            }
        }
        found.costs.push(Cost::default());
        // The variable can be past the limit in both.
        if let Some(test) = &it.test {
            self.shares_value(test, found)?;
        }
        if let Some(update) = &it.update {
            self.shares_effect(update, found)?;
        }
        let mut rounds = UNKNOWN_ROUNDS.to_owned();
        if let Some(head) = self.loop_head(it)
            && let Some(ForStatementInit::VariableDeclaration(declaration)) = &it.init
        {
            let first = declaration
                .declarations
                .iter()
                .find_map(|it| match &it.id {
                    BindingPattern::BindingIdentifier(id)
                        if id.symbol_id.get() == Some(head.variable) =>
                    {
                        it.init.as_ref()
                    }
                    _ => None,
                })?;
            if self.stays(first, found) && self.stays(head.limit, found) {
                let first = self.expression(first).to_number();
                let limit = self.expression(head.limit).to_number();
                rounds = format!("js::count_rounds({first}, {limit}, {}.0)", head.step);
            }
            let first = self.span(first, found);
            let limit = self.span(head.limit, found);
            // Not for a loop whose own rounds depend on which round this is.
            let span = first
                .zip(limit)
                .filter(|(first, limit)| !first.varies && !limit.varies);
            let span = span.map(|(first, limit)| Place {
                code: format!(
                    "js::Span::{}({}, {} - js::Span::of({}.0))",
                    head.until, first.code, limit.code, head.offset
                ),
                varies: false,
            });
            self.own(head.variable, span, found);
        }
        self.shares(&it.body, found)?;
        close_loop(&rounds, found);
        Some(())
    }

    /// Looks at an expression whose value isn't used.
    fn shares_effect(&mut self, it: &Expression<'a>, found: &mut Found) -> Option<()> {
        match it.get_inner_expression() {
            Expression::SequenceExpression(it) => {
                for it in &it.expressions {
                    self.shares_effect(it, found)?;
                }
                Some(())
            }
            _ => self.shares_value(it, found),
        }
    }

    /// Looks at an expression, which has to be a Number or a Boolean.
    fn shares_value(&mut self, it: &Expression<'a>, found: &mut Found) -> Option<()> {
        found.add_cost(1);
        let expression = it.get_inner_expression();
        match expression {
            Expression::NumericLiteral(_) | Expression::BooleanLiteral(_) => {}
            Expression::Identifier(id) => self.shares_variable(id, found)?,
            Expression::UnaryExpression(it) => {
                let is_kept = matches!(
                    it.operator,
                    UnaryOperator::UnaryNegation
                        | UnaryOperator::UnaryPlus
                        | UnaryOperator::LogicalNot
                        | UnaryOperator::BitwiseNot
                );
                is_kept.then_some(())?;
                self.shares_value(&it.argument, found)?;
            }
            Expression::BinaryExpression(it) => {
                let is_kept =
                    !matches!(it.operator, BinaryOperator::In | BinaryOperator::Instanceof);
                is_kept.then_some(())?;
                self.shares_value(&it.left, found)?;
                self.shares_value(&it.right, found)?;
            }
            Expression::LogicalExpression(it) => {
                self.shares_value(&it.left, found)?;
                self.shares_value(&it.right, found)?;
            }
            Expression::ConditionalExpression(it) => {
                self.shares_value(&it.test, found)?;
                self.shares_value(&it.consequent, found)?;
                self.shares_value(&it.alternate, found)?;
            }
            Expression::CallExpression(it) => {
                let (analysis, scoping) = (&self.module.analysis, &self.module.scoping);
                // Each thread has random numbers of its own, which the others don't take from.
                let function = analysis.math_call(scoping, it)?;
                (!matches!(function, MathFunction::Random)).then_some(())?;
                found.add_cost(MATH);
                for it in &it.arguments {
                    self.shares_value(it.as_expression()?, found)?;
                }
            }
            Expression::AssignmentExpression(it) => {
                self.shares_target(it.left.as_simple_assignment_target()?, found)?;
                self.shares_value(&it.right, found)?;
            }
            Expression::UpdateExpression(it) => self.shares_target(&it.argument, found)?,
            _ => self.shares_member(expression.as_member_expression()?, false, found)?,
        }
        Some(())
    }

    fn shares_variable(&mut self, id: &IdentifierReference<'a>, found: &mut Found) -> Option<()> {
        let Some(symbol) = self.symbol(id) else {
            return matches!(&*id.name, "NaN" | "Infinity").then_some(());
        };
        if found.is_changing(symbol) {
            return Some(());
        }
        if self.variable(symbol)?.storage == Storage::Constant {
            return is_number(self.variable(symbol)?.ty).then_some(());
        }
        self.is_plain_number(symbol).then_some(())?;
        if !found.outer.contains(&symbol) {
            found.outer.push(symbol);
        }
        Some(())
    }

    /// Whether a variable is a Number or a Boolean on the stack of this function.
    fn is_plain_number(&self, symbol: SymbolId) -> bool {
        self.variable(symbol).is_some_and(|it| {
            it.is_held() && it.frame == self.frame && !it.is_checked && is_number(it.ty)
        })
    }

    fn shares_target(&mut self, it: &SimpleAssignmentTarget<'a>, found: &mut Found) -> Option<()> {
        match it {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                let symbol = self.symbol(id)?;
                found.own.contains_key(&symbol).then_some(())
            }
            it => self.shares_member(it.as_member_expression()?, true, found),
        }
    }

    fn shares_member(
        &mut self,
        it: &MemberExpression<'a>,
        is_written: bool,
        found: &mut Found,
    ) -> Option<()> {
        if it.optional() {
            return None;
        }
        if let Some(items) = self.items(it.object()) {
            if items.elements.are_bigints() || !self.is_here(it.object()) {
                return None;
            }
            let view = items.view?;
            let place = match it {
                MemberExpression::ComputedMemberExpression(it) => {
                    self.shares_value(&it.expression, found)?;
                    Some(self.span(&it.expression, found))
                }
                _ if it.static_property_name().is_some_and(|it| it == "length") && !is_written => {
                    None
                }
                _ => return None,
            };
            let array = found.arrays.iter().position(|it| it.view == view);
            let array = array.unwrap_or_else(|| {
                found.arrays.push(UsedArray {
                    view,
                    written: Vec::new(),
                    read: Vec::new(),
                });
                found.arrays.len() - 1
            });
            let array = &mut found.arrays[array];
            let places = if is_written {
                &mut array.written
            } else {
                &mut array.read
            };
            places.extend(place);
            return Some(());
        }
        // A field that holds a Number. None is assigned in the loop.
        let name = match it {
            MemberExpression::StaticMemberExpression(it) => it.property.name.to_string(),
            MemberExpression::PrivateFieldExpression(it) => {
                self.module.analysis.private_field(&it.field)
            }
            MemberExpression::ComputedMemberExpression(_) => return None,
        };
        let field = self.instance_field(it.object(), &name)?;
        let is_read = !is_written
            && !field.object.is_nullable
            && field.late.is_none()
            && is_number(field.ty)
            && is_held_by_variable(it.object())
            && self.is_here(it.object());
        is_read.then_some(())
    }

    /// Whether an object is in a variable of this function, or in a field of what is. Others
    /// belong to the thread that runs the program.
    fn is_here(&self, object: &Expression<'a>) -> bool {
        match object.get_inner_expression() {
            Expression::ThisExpression(_) => true,
            Expression::Identifier(id) => self
                .symbol(id)
                .and_then(|symbol| self.variable(symbol))
                .is_some_and(|it| it.is_held() && it.frame == self.frame && !it.is_checked),
            it => it
                .as_member_expression()
                .is_some_and(|it| !it.is_computed() && self.is_here(it.object())),
        }
    }

    /// Whether what [`Self::shares_value`] accepted is the same in all rounds, and doesn't depend on
    /// elements.
    fn stays(&self, it: &Expression<'a>, found: &Found) -> bool {
        let expression = it.get_inner_expression();
        match expression {
            Expression::NumericLiteral(_) => true,
            Expression::Identifier(id) => self
                .symbol(id)
                .is_none_or(|symbol| !found.is_changing(symbol)),
            Expression::UnaryExpression(it) => self.stays(&it.argument, found),
            Expression::BinaryExpression(it) => {
                self.stays(&it.left, found) && self.stays(&it.right, found)
            }
            Expression::CallExpression(it) => it
                .arguments
                .iter()
                .all(|it| it.as_expression().is_some_and(|it| self.stays(it, found))),
            _ => expression
                .as_member_expression()
                .is_some_and(|it| !it.is_computed()),
        }
    }

    /// Code for the `js::Span` of an expression that [`Self::shares_value`] accepted, if it is made of
    /// the loop's variable and others that are known.
    fn span(&mut self, it: &Expression<'a>, found: &Found) -> Option<Place> {
        if self.type_of(it) != Type::Number {
            return None;
        }
        if self.stays(it, found) {
            let number = self.expression(it).to_number();
            return Some(Place::same(&number));
        }
        match it.get_inner_expression() {
            Expression::Identifier(id) => {
                let symbol = self.symbol(id)?;
                if symbol == found.variable {
                    return Some(Place {
                        code: "js::Span::VARIABLE".to_owned(),
                        varies: true,
                    });
                }
                found.own.get(&symbol)?.clone()
            }
            Expression::BinaryExpression(it) => self.span_of_binary(it, found),
            _ => None,
        }
    }

    fn span_of_binary(&mut self, it: &BinaryExpression<'a>, found: &Found) -> Option<Place> {
        let operator = match it.operator {
            BinaryOperator::Addition => "+",
            BinaryOperator::Subtraction => "-",
            BinaryOperator::Multiplication => "*",
            _ => return None,
        };
        let left = self.span(&it.left, found)?;
        let right = self.span(&it.right, found)?;
        Some(Place {
            code: format!("({} {operator} {})", left.code, right.code),
            varies: left.varies || right.varies,
        })
    }
}

/// Adds what a loop costs to what is around it.
/// What a test like `counted < limit` compares, and the function that makes something of both. That
/// is `below` or `up_to`.
pub(super) fn compared<'e, 'a>(
    test: &'e Expression<'a>,
) -> Option<(&'e Expression<'a>, &'e Expression<'a>, &'static str)> {
    let Expression::BinaryExpression(test) = test.get_inner_expression() else {
        return None;
    };
    Some(match test.operator {
        BinaryOperator::LessThan => (&test.left, &test.right, "below"),
        BinaryOperator::LessEqualThan => (&test.left, &test.right, "up_to"),
        BinaryOperator::GreaterThan => (&test.right, &test.left, "below"),
        BinaryOperator::GreaterEqualThan => (&test.right, &test.left, "up_to"),
        _ => return None,
    })
}

fn close_loop(rounds: &str, found: &mut Found) {
    let cost = found.costs.pop().unwrap_or_default();
    if let Some(around) = found.costs.last_mut() {
        let _ = write!(around.loops, " + {rounds} * {}", cost.code());
    }
}

fn is_inside(label: &str, found: &Found) -> Option<()> {
    found.labels.iter().any(|it| it == label).then_some(())
}

/// Code that finds out whether no round uses an element that another one changes, if that is
/// possible and there are any that change.
fn are_apart(arrays: &[UsedArray]) -> Option<String> {
    let codes = |places: &[Place]| {
        let codes = places.iter().map(|it| it.code.as_str());
        codes.collect::<Vec<_>>().join(", ")
    };
    let mut tests = Vec::new();
    for (index, array) in arrays.iter().enumerate() {
        if array.written.is_empty() {
            continue;
        }
        let written: Vec<Place> = array.written.iter().cloned().collect::<Option<_>>()?;
        let read: Vec<Place> = array.read.iter().cloned().collect::<Option<_>>()?;
        if !written.iter().all(|it| it.varies) {
            return None;
        }
        tests.push(format!(
            "rounds.are_apart(&[{}], &[{}])",
            codes(&written),
            codes(&read)
        ));
        for (other, it) in arrays.iter().enumerate() {
            // Two that change are only compared once.
            if other != index && (it.written.is_empty() || other > index) {
                tests.push(format!("{}.is_apart(&{})", array.view, it.view));
            }
        }
    }
    (!tests.is_empty()).then(|| tests.join(" && "))
}

fn is_number(ty: Type) -> bool {
    matches!(
        ty,
        Type::Number | Type::Boolean | Type::OptionalNumber | Type::OptionalBoolean
    )
}

fn is_held_by_variable(it: &Expression<'_>) -> bool {
    matches!(
        it.get_inner_expression(),
        Expression::ThisExpression(_) | Expression::Identifier(_)
    )
}

pub(super) fn literal(it: &Expression<'_>) -> Option<i32> {
    let Expression::NumericLiteral(it) = it.get_inner_expression() else {
        return None;
    };
    #[expect(clippy::cast_possible_truncation, reason = "compared with the literal")]
    let integer = it.value as i32;
    #[expect(clippy::float_cmp, reason = "both are exact")]
    (f64::from(integer) == it.value).then_some(integer)
}

//! Which variables only hold integers that an `i64` can, and how large those get.
//!
//! What the whole-program analysis proves about a value comes first. Past 2^53, where its ranges
//! end, sums are followed here: a Number there is still an integer, only not every one, so the
//! generated code rounds what may get that large as a Number would be.

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentExpression, BinaryExpression, CallExpression, Expression, SimpleAssignmentTarget,
        UpdateExpression,
    },
};
use oxc_semantic::{Scoping, SymbolFlags};
use oxc_syntax::{
    operator::{BinaryOperator, UnaryOperator, UpdateOperator},
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::analysis::{Analysis, Assigned, Collector, MathFunction, Storage, Type, home};

/// Up to here every integer is a Number of its own.
const EXACT: i64 = 1 << 53;

/// The largest values followed: the sum of two of them still fits.
const LARGEST: i64 = 1 << 61;

/// How often the range of a variable can grow before it grows to the next of these at once.
const STEPS: [usize; 3] = [4, 8, 12];

/// How often what the variables are given is calculated again after that.
const NARROWINGS: usize = 3;

/// What an integer can be, both ends included. It is never `-0`, which no integer in Rust is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub min: i64,
    pub max: i64,
}

impl Range {
    /// Of code that never runs, or that nothing is known about yet.
    const EMPTY: Self = Self {
        min: i64::MAX,
        max: i64::MIN,
    };
    const I32: Self = Self {
        min: i32::MIN as i64,
        max: i32::MAX as i64,
    };
    /// Of a code unit of a string.
    const UNIT: Self = Self {
        min: 0,
        max: u16::MAX as i64,
    };
    const U32: Self = Self {
        min: 0,
        max: u32::MAX as i64,
    };

    /// The integers between two Numbers, unless there are too many to tell apart.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "both are integers in range"
    )]
    pub fn between(min: f64, max: f64) -> Option<Self> {
        #[expect(clippy::cast_precision_loss, reason = "a power of two")]
        let exact = EXACT as f64;
        (min >= -exact && max <= exact).then(|| Self {
            min: min.ceil() as i64,
            max: max.floor() as i64,
        })
    }

    /// The integer that a literal is.
    #[expect(clippy::float_cmp, reason = "integers are equal to their floor")]
    pub fn literal(value: f64) -> Option<Self> {
        let is_whole = value.floor() == value && !(value == 0.0 && value.is_sign_negative());
        is_whole.then(|| Self::between(value, value)).flatten()
    }

    /// Whether multiplying by a literal only changes the exponent of a Number.
    pub fn is_power_of_two(value: f64) -> bool {
        Self::literal(value).is_some_and(|it| it.min > 0 && it.min & (it.min - 1) == 0)
    }

    fn is_empty(self) -> bool {
        self.min > self.max
    }

    fn join(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    fn within(self, other: Option<Self>) -> Self {
        other.map_or(self, |other| Self {
            min: self.min.max(other.min),
            max: self.max.min(other.max),
        })
    }

    /// Whether every integer in it is a Number that no other integer rounds to.
    pub fn is_exact(self) -> bool {
        self.min > -EXACT && self.max < EXACT
    }

    /// The integers of `operator` on two of these, before they are rounded to Numbers.
    pub fn calculate(operator: BinaryOperator, left: Self, right: Self) -> Option<Self> {
        if left.is_empty() || right.is_empty() {
            return Some(Self::EMPTY);
        }
        match operator {
            BinaryOperator::Addition => Some(Self {
                min: left.min + right.min,
                max: left.max + right.max,
            }),
            BinaryOperator::Subtraction => Some(Self {
                min: left.min - right.max,
                max: left.max - right.min,
            }),
            BinaryOperator::Multiplication => {
                // `0 * -1` is `-0`.
                let zero = |range: Self| range.min <= 0 && range.max >= 0;
                if zero(left) && right.min < 0 || zero(right) && left.min < 0 {
                    return None;
                }
                let ends = [
                    left.min.checked_mul(right.min)?,
                    left.min.checked_mul(right.max)?,
                    left.max.checked_mul(right.min)?,
                    left.max.checked_mul(right.max)?,
                ];
                Some(ends.iter().fold(Self::EMPTY, |range, &end| {
                    range.join(Self { min: end, max: end })
                }))
            }
            // `-1 % 1` is `-0`.
            BinaryOperator::Remainder if left.min >= 0 && right.min > 0 => Some(Self {
                min: 0,
                max: left.max.min(right.max - 1),
            }),
            _ => None,
        }
    }

    /// The Numbers these are rounded to, if they aren't too large.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "this is the rounding"
    )]
    fn rounded(self) -> Option<Self> {
        if self.is_empty() {
            return Some(self);
        }
        let range = Self {
            min: self.min as f64 as i64,
            max: self.max as f64 as i64,
        };
        (range.min >= -LARGEST && range.max <= LARGEST).then_some(range)
    }
}

/// What is known about the variables while their ranges grow.
struct Ranges<'r, 'a> {
    analysis: &'r Analysis,
    scoping: &'r Scoping,
    candidates: FxHashMap<SymbolId, Range>,
    assigned: &'r FxHashMap<SymbolId, Vec<Assigned>>,
    nodes: &'r oxc_semantic::AstNodes<'a>,
}

impl Ranges<'_, '_> {
    fn of(&self, expression: &Expression<'_>) -> Option<Range> {
        self.analysis.range_in(self.scoping, expression, &|symbol| {
            self.candidates.get(&symbol).copied()
        })
    }

    fn or_proven(&self, expression: &Expression<'_>) -> Option<Range> {
        let known = &self.analysis.known;
        self.of(expression)
            .or_else(|| known.range(expression.node_id()))
    }

    /// The range of everything a variable is given, or nothing if an `i64` can't hold it.
    fn given(&self, symbol: SymbolId) -> Option<Range> {
        let current = self.candidates[&symbol];
        self.assigned[&symbol]
            .iter()
            .try_fold(Range::EMPTY, |range, how| {
                let given = match how {
                    Assigned::Declarator(node) => match self.nodes.kind(*node) {
                        AstKind::VariableDeclarator(it) => self.or_proven(it.init.as_ref()?)?,
                        _ => return None,
                    },
                    Assigned::Assignment(node) => match self.nodes.kind(*node) {
                        AstKind::AssignmentExpression(it) => match it.operator.to_binary_operator()
                        {
                            Some(operator) => {
                                let right = self.or_proven(&it.right)?;
                                self.analysis
                                    .compound_range(it, operator, current, right)?
                                    .1
                            }
                            None if it.operator.is_assign() => self.or_proven(&it.right)?,
                            None => return None,
                        },
                        _ => return None,
                    },
                    Assigned::Update(node) => match self.nodes.kind(*node) {
                        AstKind::UpdateExpression(it) => {
                            self.analysis.update_range(it, current).1.rounded()?
                        }
                        _ => return None,
                    },
                    _ => return None,
                };
                Some(range.join(given))
            })
    }

    /// Whether a variable is worth keeping as an integer: it counts, or is given what is one.
    fn is_natural(&self, symbol: SymbolId) -> bool {
        self.assigned[&symbol].iter().any(|how| match how {
            Assigned::Update(_) => true,
            Assigned::Declarator(node) | Assigned::Assignment(node) => {
                let value = match self.nodes.kind(*node) {
                    AstKind::VariableDeclarator(it) => it.init.as_ref(),
                    AstKind::AssignmentExpression(it) if !it.operator.is_assign() => return true,
                    AstKind::AssignmentExpression(it) => Some(&it.right),
                    _ => None,
                };
                value.is_some_and(|it| !is_literal(it) && self.of(it).is_some())
            }
            _ => false,
        })
    }

    /// Lets the ranges grow until they hold everything the variables are given.
    fn solve(&mut self) {
        let mut symbols: Vec<SymbolId> = self.candidates.keys().copied().collect();
        symbols.sort_unstable();
        'candidates: loop {
            symbols.retain(|symbol| self.candidates.contains_key(symbol));
            for symbol in &symbols {
                self.candidates.insert(*symbol, Range::EMPTY);
            }
            for round in 0.. {
                let mut changed = false;
                for symbol in &symbols {
                    let current = self.candidates[symbol];
                    let next = self
                        .given(*symbol)
                        .and_then(|given| grown(current, current.join(given), round));
                    let Some(next) = next else {
                        self.candidates.remove(symbol);
                        continue 'candidates;
                    };
                    changed |= next != current;
                    self.candidates.insert(*symbol, next);
                }
                if !changed {
                    break;
                }
            }
            // They can have grown too far, as what bounds them can come later. What follows from
            // ranges that hold everything holds everything too.
            for symbol in symbols.iter().cycle().take(symbols.len() * NARROWINGS) {
                if let Some(given) = self.given(*symbol) {
                    let current = self.candidates[symbol];
                    self.candidates.insert(*symbol, given.within(Some(current)));
                }
            }
            return;
        }
    }
}

/// `next`, further in the directions in which it has grown often.
fn grown(current: Range, next: Range, round: usize) -> Option<Range> {
    if next == current || round < STEPS[0] {
        return Some(next);
    }
    let end = match round {
        _ if round < STEPS[1] => EXACT,
        _ if round < STEPS[2] => LARGEST,
        _ => return None,
    };
    Some(Range {
        min: if next.min < current.min {
            next.min.min(-end)
        } else {
            next.min
        },
        max: if next.max > current.max {
            next.max.max(end)
        } else {
            next.max
        },
    })
}

/// The range of the results of an operator on bits.
fn bitwise(operator: BinaryOperator) -> Option<Range> {
    match operator {
        BinaryOperator::BitwiseAnd
        | BinaryOperator::BitwiseOR
        | BinaryOperator::BitwiseXOR
        | BinaryOperator::ShiftLeft
        | BinaryOperator::ShiftRight => Some(Range::I32),
        BinaryOperator::ShiftRightZeroFill => Some(Range::U32),
        _ => None,
    }
}

fn is_literal(expression: &Expression<'_>) -> bool {
    match expression {
        Expression::NumericLiteral(_) => true,
        Expression::UnaryExpression(it) => is_literal(&it.argument),
        Expression::ParenthesizedExpression(it) => is_literal(&it.expression),
        _ => false,
    }
}

impl Analysis {
    /// Finds the variables that can be an `i64`.
    pub(crate) fn find_integers(
        &mut self,
        collector: &Collector<'_, '_>,
        given: &FxHashSet<SymbolId>,
    ) {
        let candidates = collector.assigned.keys().filter(|symbol| {
            let flags = collector.scoping.symbol_flags(**symbol);
            let variable = self.variables.get(*symbol);
            variable.is_some_and(|it| {
                it.storage == Storage::Local && it.ty == Type::Number && !it.is_checked
            }) && !flags.intersects(SymbolFlags::FunctionScopedVariable)
                && !given.contains(*symbol)
        });
        let mut candidates: FxHashMap<SymbolId, Range> =
            candidates.map(|symbol| (*symbol, Range::EMPTY)).collect();
        for reference in &collector.references {
            if self.variables.get(&reference.symbol).is_some_and(|it| {
                // Functions are passed the values of others as Numbers.
                it.frame != home(&collector.frames, reference.frame)
            }) {
                candidates.remove(&reference.symbol);
            }
        }
        let mut ranges = Ranges {
            analysis: self,
            scoping: collector.scoping,
            candidates,
            assigned: &collector.assigned,
            nodes: collector.nodes,
        };
        loop {
            ranges.solve();
            // Without one, those that depend on it may no longer be worth it either.
            let symbols = ranges.candidates.iter();
            let others: Vec<SymbolId> = symbols
                .filter(|(symbol, range)| range.is_empty() || !ranges.is_natural(**symbol))
                .map(|(symbol, _)| *symbol)
                .collect();
            if others.is_empty() {
                break;
            }
            for symbol in others {
                ranges.candidates.remove(&symbol);
            }
        }
        for (symbol, range) in ranges.candidates {
            if let Some(variable) = self.variables.get_mut(&symbol) {
                variable.range = Some(range);
            }
        }
    }

    /// Whether a call is `text.charCodeAt(index)` with an index that is inside the string.
    pub fn is_code_inside(&self, scoping: &Scoping, it: &CallExpression<'_>) -> bool {
        self.inside.contains(&it.node_id.get())
            && self
                .code_range(scoping, it, &|symbol| self.variables[&symbol].range)
                .is_some()
    }

    /// The range of what that gives, if `it` is one whose index is less than the length.
    fn code_range(
        &self,
        scoping: &Scoping,
        it: &CallExpression<'_>,
        variable: &dyn Fn(SymbolId) -> Option<Range>,
    ) -> Option<Range> {
        let (text, _) = self.string_call(scoping, it)?;
        let index = match it
            .arguments
            .first()?
            .as_expression()?
            .get_inner_expression()
        {
            // Its value is the one before.
            Expression::UpdateExpression(it) => match &it.argument {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => id,
                _ => return None,
            },
            Expression::Identifier(id) => id,
            _ => return None,
        };
        let symbol = scoping
            .get_reference(index.reference_id.get()?)
            .symbol_id()?;
        self.variables.get(&symbol)?;
        let is_inside = variable(symbol)?.min >= 0 && self.type_of(scoping, text) == Type::String;
        is_inside.then_some(Range::UNIT)
    }

    /// The range of an expression that is calculated with integers.
    pub fn range(&self, scoping: &Scoping, expression: &Expression<'_>) -> Option<Range> {
        self.range_in(scoping, expression, &|symbol| self.variables[&symbol].range)
    }

    /// The same, or that of one that is only proven to be an integer.
    pub fn operand_range(&self, scoping: &Scoping, expression: &Expression<'_>) -> Option<Range> {
        self.range(scoping, expression)
            .or_else(|| self.known.range(expression.node_id()))
    }

    fn range_in(
        &self,
        scoping: &Scoping,
        expression: &Expression<'_>,
        variable: &dyn Fn(SymbolId) -> Option<Range>,
    ) -> Option<Range> {
        let of = |it: &Expression<'_>| self.range_in(scoping, it, variable);
        let known = |it: &Expression<'_>| self.known.range(it.node_id());
        let or_proven = |it: &Expression<'_>| of(it).or_else(|| known(it));
        let range = match expression {
            Expression::NumericLiteral(it) => Range::literal(it.value)?,
            Expression::ParenthesizedExpression(it) => return of(&it.expression),
            Expression::Identifier(it) => {
                let symbol = scoping.get_reference(it.reference_id.get()?).symbol_id()?;
                self.variables.get(&symbol)?;
                variable(symbol)?
            }
            Expression::StaticMemberExpression(it) if it.property.name == "length" => {
                let is_length = self.list(&it.object).is_some()
                    || !it.optional && self.type_of(scoping, &it.object) == Type::String;
                is_length.then_some(Range::U32)?
            }
            Expression::UnaryExpression(it) => match it.operator {
                UnaryOperator::BitwiseNot if self.is_number(scoping, &it.argument) => Range::I32,
                UnaryOperator::UnaryNegation if is_literal(&it.argument) => {
                    let range = of(&it.argument)?;
                    (range.min > 0).then_some(Range {
                        min: -range.max,
                        max: -range.min,
                    })?
                }
                _ => return None,
            },
            Expression::BinaryExpression(it) => self.binary_range_in(scoping, it, variable)?,
            Expression::CallExpression(it)
                if matches!(
                    self.math_call(scoping, it),
                    Some(MathFunction::Function2("imul"))
                ) =>
            {
                Range::I32
            }
            Expression::CallExpression(it) if self.inside.contains(&it.node_id.get()) => {
                self.code_range(scoping, it, variable)?
            }
            Expression::CallExpression(it) => {
                let division = self.whole_division(scoping, it)?;
                of(&division.left)?;
                quotient(or_proven(&division.left)?, or_proven(&division.right)?)?
            }
            _ => return None,
        };
        Some(range.within(known(expression)))
    }

    /// The range of what an operator makes of integers.
    pub fn binary_range(&self, scoping: &Scoping, it: &BinaryExpression<'_>) -> Option<Range> {
        self.binary_range_in(scoping, it, &|symbol| self.variables[&symbol].range)
    }

    fn binary_range_in(
        &self,
        scoping: &Scoping,
        it: &BinaryExpression<'_>,
        variable: &dyn Fn(SymbolId) -> Option<Range>,
    ) -> Option<Range> {
        let (left, right) = (&it.left, &it.right);
        let range = if let Some(range) = bitwise(it.operator) {
            let are_numbers = self.is_number(scoping, left) && self.is_number(scoping, right);
            are_numbers.then_some(range)?
        } else {
            let of = |it: &Expression<'_>| self.range_in(scoping, it, variable);
            let sides = (of(left), of(right));
            // Otherwise calculating with Numbers is as good.
            let is_natural = |range: Option<Range>, it| range.is_some() && !is_literal(it);
            if !is_natural(sides.0, left) && !is_natural(sides.1, right) {
                return None;
            }
            let known = |it: &Expression<'_>| self.known.range(it.node_id());
            let left = sides.0.or_else(|| known(left))?;
            let right = sides.1.or_else(|| known(right))?;
            Range::calculate(it.operator, left, right)?
        };
        range.within(self.known.range(it.node_id.get())).rounded()
    }

    fn is_number(&self, scoping: &Scoping, expression: &Expression<'_>) -> bool {
        self.type_of(scoping, expression) == Type::Number
    }

    /// The division in `Math.floor(a / b)` or `Math.trunc(a / b)`.
    pub fn whole_division<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<&'e BinaryExpression<'a>> {
        let MathFunction::Function("floor" | "trunc") = self.math_call(scoping, it)? else {
            return None;
        };
        let Expression::BinaryExpression(division) = it.arguments.first()?.as_expression()? else {
            return None;
        };
        (division.operator == BinaryOperator::Division).then_some(division)
    }

    /// The range that a variable has before `++` or `--`, given everything it can be, and what
    /// it gets, before that is rounded.
    pub fn update_range(&self, it: &UpdateExpression<'_>, all: Range) -> (Range, Range) {
        let mut before = all.within(self.known.range(it.argument.node_id()));
        if self.inside.contains(&it.node_id.get()) {
            before.max = before.max.min(Range::U32.max);
        }
        let one = Range { min: 1, max: 1 };
        let operator = match it.operator {
            UpdateOperator::Increment => BinaryOperator::Addition,
            UpdateOperator::Decrement => BinaryOperator::Subtraction,
        };
        let after = Range::calculate(operator, before, one).unwrap_or(Range::EMPTY);
        (before, after)
    }

    /// The range that a variable has before a compound assignment, given everything it can be,
    /// and what it gets.
    pub fn compound_range(
        &self,
        it: &AssignmentExpression<'_>,
        operator: BinaryOperator,
        all: Range,
        right: Range,
    ) -> Option<(Range, Range)> {
        let before = all.within(self.known.range(it.left.node_id()));
        let known = self.known.range(it.node_id.get());
        let range = bitwise(operator).or_else(|| Range::calculate(operator, before, right))?;
        Some((before, range.within(known).rounded()?))
    }
}

/// The range of the quotient of two integers without its fraction, if calculating it with
/// integers gives the same as with Numbers: then the quotient isn't rounded up to an integer.
pub fn quotient(left: Range, right: Range) -> Option<Range> {
    if left.is_empty() || right.is_empty() {
        return Some(Range::EMPTY);
    }
    (left.min >= 0 && left.max < EXACT && right.min > 0).then(|| Range {
        min: left.min / right.max,
        max: left.max / right.min,
    })
}

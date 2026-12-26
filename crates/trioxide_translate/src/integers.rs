//! Which expressions only give integers that an `i64` can hold, and how large those get.
//!
//! What the whole-program analysis proves about a value comes first. Past 2^53, where its ranges
//! end, sums are followed here: a Number there is still an integer, only not every one, so the
//! generated code rounds what may get that large as a Number would be.

use crate::{
    analysis::{Analysis, MathFunction, Type},
    structs::StructId,
};
use oxc_ast::ast::{
    Argument, AssignmentExpression, BinaryExpression, CallExpression, ComputedMemberExpression,
    Expression, SimpleAssignmentTarget, UpdateExpression,
};
use oxc_semantic::Scoping;
use oxc_syntax::{
    node::NodeId,
    operator::{AssignmentOperator, BinaryOperator, UnaryOperator, UpdateOperator},
    symbol::SymbolId,
};

/// Up to here every integer is a Number of its own.
pub const EXACT: i128 = 1 << 53;

/// The largest values followed. It is a Number, and the sum of two of them still fits.
pub const LARGEST: i128 = (1 << 62) - (1 << 9);

/// What an integer can be, both ends included. A Number is never `-0`, which no integer in Rust
/// is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub min: i128,
    pub max: i128,
}

impl Range {
    /// Of code that never runs, or that nothing is known about yet.
    pub const EMPTY: Self = Self {
        min: i128::MAX,
        max: i128::MIN,
    };
    const I32: Self = Self {
        min: i32::MIN as i128,
        max: i32::MAX as i128,
    };
    /// Of a code unit of a string.
    const UNIT: Self = Self {
        min: 0,
        max: u16::MAX as i128,
    };
    pub const U32: Self = Self {
        min: 0,
        max: u32::MAX as i128,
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
            min: min.ceil() as i128,
            max: max.floor() as i128,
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

    pub fn is_empty(self) -> bool {
        self.min > self.max
    }

    pub fn join(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    pub fn within(self, other: Option<Self>) -> Self {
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
                let range = ends.iter().fold(Self::EMPTY, |range, &end| {
                    range.join(Self { min: end, max: end })
                });
                // It is calculated as an `i64`.
                let fits = i64::try_from(range.min).is_ok() && i64::try_from(range.max).is_ok();
                fits.then_some(range)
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
    pub fn rounded(self) -> Option<Self> {
        if self.is_empty() {
            return Some(self);
        }
        let range = Self {
            min: self.min as f64 as i128,
            max: self.max as f64 as i128,
        };
        (range.min >= -LARGEST && range.max <= LARGEST).then_some(range)
    }
}

/// Something that keeps a Number, or gives one, of which only the whole program says what it is.
#[derive(Debug, Clone, Copy)]
pub enum Source {
    Variable(SymbolId),
    Field(StructId, usize),
    /// What a call or getter gives.
    Call(NodeId),
}

/// The range of each, if it is known.
pub type Ranges<'r> = &'r dyn Fn(Source) -> Option<Range>;

/// The range of the results of an operator on bits.
pub fn bitwise(operator: BinaryOperator) -> Option<Range> {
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

pub fn is_literal(expression: &Expression<'_>) -> bool {
    match expression {
        Expression::NumericLiteral(_) => true,
        Expression::UnaryExpression(it) => is_literal(&it.argument),
        Expression::ParenthesizedExpression(it) => is_literal(&it.expression),
        _ => false,
    }
}

impl Analysis {
    /// Whether a call is `text.charCodeAt(index)` with an index that is inside the string.
    pub fn is_code_inside(&self, scoping: &Scoping, it: &CallExpression<'_>) -> bool {
        self.inside.contains(&it.node_id.get())
            && self
                .code_range(scoping, it, &|source| self.source_range(source))
                .is_some()
    }

    /// The range of what that gives, if `it` is one whose index is less than the length.
    fn code_range(
        &self,
        scoping: &Scoping,
        it: &CallExpression<'_>,
        ranges: Ranges<'_>,
    ) -> Option<Range> {
        let (text, _) = self.string_call(scoping, it)?;
        let index = it.arguments.first()?.as_expression()?;
        let is_inside = self.is_not_negative(scoping, index, ranges)?
            && self.type_of(scoping, text) == Type::String;
        is_inside.then_some(Range::UNIT)
    }

    /// Whether the value of the variable that gives an index of [`Analysis::inside`] is known not to
    /// be negative.
    fn is_not_negative(
        &self,
        scoping: &Scoping,
        index: &Expression<'_>,
        ranges: Ranges<'_>,
    ) -> Option<bool> {
        let index = match index.get_inner_expression() {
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
        Some(ranges(Source::Variable(symbol))?.min >= 0)
    }

    /// Whether this is an element of a typed array of small integers, with an index that is inside
    /// the array.
    pub fn is_element_inside(&self, scoping: &Scoping, it: &ComputedMemberExpression<'_>) -> bool {
        self.element_range(scoping, it, &|source| self.source_range(source))
            .is_some()
    }

    /// The range of such an element.
    fn element_range(
        &self,
        scoping: &Scoping,
        it: &ComputedMemberExpression<'_>,
        ranges: Ranges<'_>,
    ) -> Option<Range> {
        let is_inside = self.inside.contains(&it.node_id.get())
            && self.is_not_negative(scoping, &it.expression, ranges)?;
        is_inside
            .then(|| self.typed_element_range(scoping, it))
            .flatten()
    }

    /// The variable, field or call whose value an expression is.
    pub fn source(&self, scoping: &Scoping, expression: &Expression<'_>) -> Option<Source> {
        match expression {
            Expression::Identifier(it) => {
                let symbol = scoping.get_reference(it.reference_id.get()?).symbol_id()?;
                self.variables.get(&symbol)?;
                Some(Source::Variable(symbol))
            }
            Expression::StaticMemberExpression(it) => {
                self.member_source(it.node_id.get(), &it.object, &it.property.name)
            }
            Expression::PrivateFieldExpression(it) => {
                let name = self.private_field(&it.field);
                self.member_source(it.node_id.get(), &it.object, &name)
            }
            Expression::CallExpression(it) if self.calls_directly(it.node_id.get()) => {
                Some(Source::Call(it.node_id.get()))
            }
            _ => None,
        }
    }

    /// What reading a property of an instance gives. `node` is the member expression.
    fn member_source(&self, node: NodeId, object: &Expression<'_>, name: &str) -> Option<Source> {
        if self.calls_directly(node) {
            return Some(Source::Call(node));
        }
        self.field_place(object, name)
            .map(|(of, index)| Source::Field(of, index))
    }

    /// The range of an expression that is calculated with integers.
    pub fn range(&self, scoping: &Scoping, expression: &Expression<'_>) -> Option<Range> {
        self.range_in(scoping, expression, &|source| self.source_range(source))
    }

    /// The same, or that of one that is only proven to be an integer.
    pub fn operand_range(&self, scoping: &Scoping, expression: &Expression<'_>) -> Option<Range> {
        self.range(scoping, expression)
            .or_else(|| self.known.range(expression.node_id()))
    }

    pub(crate) fn range_in(
        &self,
        scoping: &Scoping,
        expression: &Expression<'_>,
        ranges: Ranges<'_>,
    ) -> Option<Range> {
        let of = |it: &Expression<'_>| self.range_in(scoping, it, ranges);
        let known = |it: &Expression<'_>| self.known.range(it.node_id());
        let or_proven = |it: &Expression<'_>| of(it).or_else(|| known(it));
        // A BigInt isn't a Number, and neither is what may be `undefined`.
        let source = |source| {
            let is_other = |ty| {
                matches!(
                    ty,
                    Type::BigInt(_) | Type::OptionalBigInt(_) | Type::OptionalNumber
                )
            };
            ranges(source).filter(|_| !self.type_of_source(source).is_some_and(is_other))
        };
        let range = match expression {
            Expression::NumericLiteral(it) => Range::literal(it.value)?,
            Expression::ParenthesizedExpression(it) => return of(&it.expression),
            Expression::Identifier(it) => {
                let symbol = scoping.get_reference(it.reference_id.get()?).symbol_id()?;
                self.variables.get(&symbol)?;
                source(Source::Variable(symbol))?
            }
            Expression::StaticMemberExpression(it) if it.property.name == "length" => {
                let is_length = self.list(&it.object).is_some()
                    || !it.optional && self.type_of(scoping, &it.object) == Type::String;
                if is_length {
                    Range::U32
                } else {
                    source(self.member_source(it.node_id.get(), &it.object, "length")?)?
                }
            }
            Expression::StaticMemberExpression(it) => {
                source(self.member_source(it.node_id.get(), &it.object, &it.property.name)?)?
            }
            Expression::PrivateFieldExpression(it) => {
                let name = self.private_field(&it.field);
                source(self.member_source(it.node_id.get(), &it.object, &name)?)?
            }
            // One that is proven not to be `undefined`.
            Expression::ComputedMemberExpression(it)
                if let Some((list, _)) = self.list(&it.object)
                    && self.type_of(scoping, expression) == Type::Number =>
            {
                ranges(Source::Field(list.of, 0))?
            }
            Expression::ComputedMemberExpression(it)
                if self.type_of(scoping, expression) == Type::Number =>
            {
                self.typed_element_range(scoping, it)?
            }
            Expression::ComputedMemberExpression(it) => self.element_range(scoping, it, ranges)?,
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
            Expression::BinaryExpression(it) => self.binary_range_in(scoping, it, ranges)?,
            Expression::CallExpression(it)
                if matches!(
                    self.math_call(scoping, it),
                    Some(MathFunction::Function2("imul"))
                ) =>
            {
                Range::I32
            }
            Expression::CallExpression(it)
                if let Some(value) = self.number_of_bigint(scoping, it) =>
            {
                let range = self.bigint_range_in(scoping, value, ranges)?;
                range.is_exact().then_some(range)?
            }
            Expression::CallExpression(it) if let Some(read) = self.view_read(scoping, it) => {
                read.range?
            }
            Expression::CallExpression(it) if self.inside.contains(&it.node_id.get()) => {
                self.code_range(scoping, it, ranges)?
            }
            Expression::CallExpression(it) if self.calls_directly(it.node_id.get()) => {
                source(Source::Call(it.node_id.get()))?
            }
            Expression::CallExpression(it) => {
                if let Some((division, is_floor)) = self.whole_division(scoping, it) {
                    of(&division.left)?;
                    let (left, right) = (or_proven(&division.left)?, or_proven(&division.right)?);
                    quotient(left, right, is_floor)?
                } else {
                    let function = self.math_call(scoping, it)?;
                    let arguments = it.arguments.iter().map(Argument::as_expression);
                    let arguments: Vec<_> = arguments.collect::<Option<_>>()?;
                    join_natural(&arguments, &of, &known, |ranges| function.range(ranges))?
                }
            }
            Expression::ConditionalExpression(it) => {
                let values = [&it.consequent, &it.alternate];
                join_natural(&values, &of, &known, |ranges| Some(joined(ranges)))?
            }
            Expression::LogicalExpression(it) => {
                let values = [&it.left, &it.right];
                join_natural(&values, &of, &known, |ranges| Some(joined(ranges)))?
            }
            Expression::SequenceExpression(it) => return of(it.expressions.last()?),
            Expression::AssignmentExpression(it) if it.operator == AssignmentOperator::Assign => {
                return of(&it.right);
            }
            Expression::UpdateExpression(it) => {
                let argument = match &it.argument {
                    SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                        let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
                        self.variables.get(&symbol)?;
                        source(Source::Variable(symbol))?
                    }
                    _ => return None,
                };
                let (before, after) = self.update_range(it, argument);
                if it.prefix { after.rounded()? } else { before }
            }
            _ => return None,
        };
        Some(range.within(known(expression)))
    }

    /// The range of what an operator makes of integers.
    pub fn binary_range(&self, scoping: &Scoping, it: &BinaryExpression<'_>) -> Option<Range> {
        self.binary_range_in(scoping, it, &|source| self.source_range(source))
    }

    fn binary_range_in(
        &self,
        scoping: &Scoping,
        it: &BinaryExpression<'_>,
        ranges: Ranges<'_>,
    ) -> Option<Range> {
        let (left, right) = (&it.left, &it.right);
        let range = if let Some(range) = bitwise(it.operator) {
            // Next to a Number, or for `>>>`, a BigInt throws.
            let is_number = it.operator == BinaryOperator::ShiftRightZeroFill
                || self.is_number(scoping, left)
                || self.is_number(scoping, right);
            is_number.then_some(range)?
        } else {
            let of = |it: &Expression<'_>| self.range_in(scoping, it, ranges);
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

    /// The division in `Math.floor(a / b)` or `Math.trunc(a / b)`, and whether it is the former.
    pub fn whole_division<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<(&'e BinaryExpression<'a>, bool)> {
        let MathFunction::Function(name @ ("floor" | "trunc")) = self.math_call(scoping, it)?
        else {
            return None;
        };
        let Expression::BinaryExpression(division) = it.arguments.first()?.as_expression()? else {
            return None;
        };
        (division.operator == BinaryOperator::Division).then_some((&**division, name == "floor"))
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
    /// and what it gets. Operators on bits give integers whatever is on their right.
    pub fn compound_range(
        &self,
        it: &AssignmentExpression<'_>,
        operator: BinaryOperator,
        all: Range,
        right: Option<Range>,
    ) -> Option<(Range, Range)> {
        let before = all.within(self.known.range(it.left.node_id()));
        let known = self.known.range(it.node_id.get());
        let range = bitwise(operator).or_else(|| Range::calculate(operator, before, right?))?;
        Some((before, range.within(known).rounded()?))
    }
}

/// The range of the quotient of two integers without its fraction, if calculating it with
/// integers gives the same as with Numbers: then the quotient isn't rounded to an integer.
/// Unless it is rounded down, one that isn't negative is needed, as `Math.trunc(-1 / 2)` is `-0`.
pub fn quotient(left: Range, right: Range, is_floor: bool) -> Option<Range> {
    if left.is_empty() || right.is_empty() {
        return Some(Range::EMPTY);
    }
    let has_no_sign = left.min >= 0;
    (left.is_exact() && right.min > 0 && (is_floor || has_no_sign)).then(|| {
        let ends = [left.min, left.max].into_iter().flat_map(|left| {
            [right.min, right.max].map(|right| Range::only(left.div_euclid(right)))
        });
        ends.fold(Range::EMPTY, Range::join)
    })
}

/// The smallest range around all of these.
fn joined(ranges: &[Range]) -> Range {
    ranges.iter().copied().fold(Range::EMPTY, Range::join)
}

/// What `calculate` makes of the ranges of `values`, if one of them is an integer that isn't a
/// literal: calculating with Numbers is as good otherwise.
fn join_natural(
    values: &[&Expression<'_>],
    of: &dyn Fn(&Expression<'_>) -> Option<Range>,
    known: &dyn Fn(&Expression<'_>) -> Option<Range>,
    calculate: impl FnOnce(&[Range]) -> Option<Range>,
) -> Option<Range> {
    let found: Vec<_> = values.iter().map(|it| of(it)).collect();
    let mut natural = values.iter().zip(&found);
    if !natural.any(|(value, range)| range.is_some() && !is_literal(value)) {
        return None;
    }
    let ranges = values.iter().zip(found);
    let ranges: Option<Vec<_>> = ranges
        .map(|(value, range)| range.or_else(|| known(value)))
        .collect();
    calculate(&ranges?)
}

impl MathFunction {
    /// The range of what it gives for integers, if those are integers too and never `-0`.
    pub fn range(self, arguments: &[Range]) -> Option<Range> {
        if arguments.iter().any(|it| it.is_empty()) {
            return Some(Range::EMPTY);
        }
        let first = *arguments.first()?;
        match self {
            Self::Function("floor" | "ceil" | "round" | "trunc") => Some(first),
            Self::Function("abs") => Some(Range {
                min: first.min.max(-first.max).max(0),
                max: first.max.max(-first.min),
            }),
            Self::Function("sign") => Some(Range {
                min: first.min.signum(),
                max: first.max.signum(),
            }),
            Self::List("max_of") => Some(arguments.iter().fold(first, |all, it| Range {
                min: all.min.max(it.min),
                max: all.max.max(it.max),
            })),
            Self::List("min_of") => Some(arguments.iter().fold(first, |all, it| Range {
                min: all.min.min(it.min),
                max: all.max.min(it.max),
            })),
            _ => None,
        }
    }
}

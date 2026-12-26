//! Which expressions only give `BigInt`s that a Rust integer can hold, and how large those get.
//!
//! Integers in Rust are exact, as `BigInt`s are, so nothing here is ever rounded. What a program
//! wraps with `BigInt.asUintN(64, …)` and the like only needs the lowest bits of its operands,
//! however large the `BigInt`s in between would get.

use oxc_ast::ast::{Argument, BinaryExpression, CallExpression, Expression, IdentifierReference};
use oxc_semantic::Scoping;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};

use crate::{
    analysis::{Analysis, Type},
    globals::GlobalFunction,
    integers::{Range, Ranges, Source},
    structs::ListMethod,
};

/// The largest values followed: an `i128` holds the sum and difference of two of them.
const LARGEST: i128 = 1 << 126;

/// The Rust integer that holds a `BigInt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Width {
    /// Not known yet, while types are inferred.
    #[default]
    Unknown,
    /// An `i64`.
    Signed,
    /// A `u64`.
    Unsigned,
    /// An `i128`.
    Wide,
}

impl Width {
    /// The smallest that holds a range.
    pub fn of(range: Range) -> Self {
        let fits = |it: Range| range.min >= it.min && range.max <= it.max;
        if range.is_empty() || fits(Range::I64) {
            Self::Signed
        } else if fits(Range::U64) {
            Self::Unsigned
        } else {
            Self::Wide
        }
    }

    /// The smallest that holds a range and one more value, which stands for `undefined`.
    pub fn of_optional(range: Range) -> Self {
        let width = Self::of(range);
        let is_full = match width {
            Self::Signed => range.min == Range::I64.min,
            Self::Unsigned => range.max == Range::U64.max,
            Self::Wide | Self::Unknown => false,
        };
        if is_full { Self::Wide } else { width }
    }

    /// The Rust type.
    pub fn representation(self) -> &'static str {
        match self {
            Self::Signed => "i64",
            Self::Unsigned => "u64",
            Self::Wide => "i128",
            Self::Unknown => "js::Value",
        }
    }

    pub fn bits(self) -> u32 {
        if self == Self::Wide { 128 } else { 64 }
    }

    /// Code for an integer of this type.
    pub fn literal(self, value: i128) -> String {
        let ty = self.representation();
        if value < 0 {
            format!("({value}_{ty})")
        } else {
            format!("{value}_{ty}")
        }
    }
}

impl Range {
    pub(crate) const I64: Self = Self {
        min: i64::MIN as i128,
        max: i64::MAX as i128,
    };
    pub(crate) const U64: Self = Self {
        min: 0,
        max: u64::MAX as i128,
    };

    /// Only this integer.
    pub fn only(value: i128) -> Self {
        Self {
            min: value,
            max: value,
        }
    }

    /// The integer that this is, if it is only one.
    pub fn single(self) -> Option<i128> {
        (self.min == self.max).then_some(self.min)
    }

    fn contains(self, value: i128) -> bool {
        self.min <= value && value <= self.max
    }

    /// This, if it isn't too large to follow.
    pub fn followed(self) -> Option<Self> {
        (self.is_empty() || self.min >= -LARGEST && self.max <= LARGEST).then_some(self)
    }

    /// What the results of `calculate` for the ends of two ranges are between.
    fn between_ends(
        left: Self,
        right: Self,
        calculate: impl Fn(i128, i128) -> Option<i128>,
    ) -> Option<Self> {
        let mut range = Self::EMPTY;
        for x in [left.min, left.max] {
            for y in [right.min, right.max] {
                range = range.join(Self::only(calculate(x, y)?));
            }
        }
        Some(range)
    }

    /// The least powers of two that everything in two ranges is between.
    fn around_bits(left: Self, right: Self) -> Option<Self> {
        let all = left.join(right);
        let bits = |value: i128| 128 - if value < 0 { !value } else { value }.leading_zeros();
        let bits = bits(all.min).max(bits(all.max));
        let end = (bits <= 126).then(|| 1_i128 << bits)?;
        Some(Self {
            min: if all.min < 0 { -end } else { 0 },
            max: end - 1,
        })
    }

    /// The `BigInt`s that `operator` makes of two of these.
    pub fn of_bigints(operator: BinaryOperator, left: Self, right: Self) -> Option<Self> {
        if left.is_empty() || right.is_empty() {
            return Some(Self::EMPTY);
        }
        let magnitude = left.min.abs().max(left.max.abs());
        let range = match operator {
            BinaryOperator::Addition => Self {
                min: left.min + right.min,
                max: left.max + right.max,
            },
            BinaryOperator::Subtraction => Self {
                min: left.min - right.max,
                max: left.max - right.min,
            },
            BinaryOperator::Multiplication => Self::between_ends(left, right, i128::checked_mul)?,
            BinaryOperator::Division if right.min > 0 => {
                Self::between_ends(left, right, i128::checked_div)?
            }
            BinaryOperator::Division => Self {
                min: -magnitude,
                max: magnitude,
            },
            BinaryOperator::Remainder => {
                let largest = right.min.abs().max(right.max.abs()) - 1;
                let largest = largest.max(0);
                Self {
                    min: left.min.min(0).max(-largest),
                    max: left.max.max(0).min(largest),
                }
            }
            BinaryOperator::Exponential => {
                let exponent = u32::try_from(right.single()?).ok()?;
                Self::only(left.single()?.checked_pow(exponent)?)
            }
            BinaryOperator::ShiftLeft if right.min >= 0 && right.max < 127 => {
                Self::between_ends(left, right, |x, y| x.checked_mul(1 << y))?
            }
            BinaryOperator::ShiftRight if right.min >= 0 => {
                Self::between_ends(left, right, |x, y| Some(x >> y.min(127)))?
            }
            BinaryOperator::BitwiseAnd => match (left.min >= 0, right.min >= 0) {
                (true, true) => Self {
                    min: 0,
                    max: left.max.min(right.max),
                },
                (true, false) => Self { min: 0, ..left },
                (false, true) => Self { min: 0, ..right },
                (false, false) => Self::around_bits(left, right)?,
            },
            BinaryOperator::BitwiseOR | BinaryOperator::BitwiseXOR => {
                Self::around_bits(left, right)?
            }
            _ => return None,
        };
        range.followed()
    }

    /// The `BigInt`s that `-` or `~` makes of these.
    pub fn of_negated(operator: UnaryOperator, of: Self) -> Option<Self> {
        if of.is_empty() {
            return Some(of);
        }
        let one = match operator {
            UnaryOperator::UnaryNegation => 0,
            UnaryOperator::BitwiseNot => 1,
            _ => return None,
        };
        Self {
            min: -of.max - one,
            max: -of.min - one,
        }
        .followed()
    }

    /// Whether dividing one of the first by one of the second always gives a result that fits.
    pub fn divides(left: Self, right: Self) -> bool {
        !left.contains(i64::MIN.into()) || !right.contains(-1)
    }
}

/// A call of the global `BigInt`, or of one of its functions.
#[derive(Debug, Clone, Copy)]
pub enum BigIntCall<'e, 'a> {
    /// `BigInt(value)`.
    From(&'e Expression<'a>),
    /// `BigInt.asUintN(bits, value)`.
    Unsigned(u32, &'e Expression<'a>),
    /// `BigInt.asIntN(bits, value)`.
    Signed(u32, &'e Expression<'a>),
}

impl BigIntCall<'_, '_> {
    /// Everything that the last two can give.
    fn range(self) -> Option<Range> {
        match self {
            Self::From(_) | Self::Signed(0, _) => None,
            Self::Unsigned(bits, _) => Some(Range {
                min: 0,
                max: (1 << bits) - 1,
            }),
            Self::Signed(bits, _) => Some(Range {
                min: -(1 << (bits - 1)),
                max: (1 << (bits - 1)) - 1,
            }),
        }
    }
}

/// Whether evaluating something only loads or calculates constants, if its result is one.
fn is_plain(
    expression: &Expression<'_>,
    is_held: &dyn Fn(&IdentifierReference<'_>) -> bool,
) -> bool {
    match expression {
        Expression::BigIntLiteral(_) => true,
        Expression::Identifier(id) => is_held(id),
        Expression::ParenthesizedExpression(it) => is_plain(&it.expression, is_held),
        Expression::UnaryExpression(it) => is_plain(&it.argument, is_held),
        Expression::BinaryExpression(it) => {
            is_plain(&it.left, is_held) && is_plain(&it.right, is_held)
        }
        _ => false,
    }
}

impl Analysis {
    /// Whether what this keeps or gives is a `BigInt`.
    pub fn is_bigint_source(&self, source: Source) -> bool {
        let ty = self.type_of_source(source);
        matches!(ty, Some(Type::BigInt(_) | Type::OptionalBigInt(_)))
    }

    /// The type of what a variable and so on gives.
    pub fn type_of_source(&self, source: Source) -> Option<Type> {
        match source {
            Source::Variable(symbol) => self.variables.get(&symbol).map(|it| it.ty),
            Source::Field(of, index) => Some(self.structs.all[of.0].fields[index].ty),
            Source::Call(call) => self.type_of_called(call),
        }
    }

    /// The `BigInt` in `Number(value)`.
    pub fn number_of_bigint<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<&'e Expression<'a>> {
        let function = self.global_call(scoping, it)?;
        let value = it.arguments.first()?.as_expression()?;
        (function == GlobalFunction::Number
            && matches!(self.type_of(scoping, value), Type::BigInt(_)))
        .then_some(value)
    }

    /// The function of `BigInt` that a call calls.
    pub fn bigint_call<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<BigIntCall<'e, 'a>> {
        let is_global = |callee: &Expression<'_>| {
            matches!(callee, Expression::Identifier(id)
            if id.name == "BigInt" && id.reference_id.get().is_some_and(|reference| {
                scoping.get_reference(reference).symbol_id().is_none()
            }))
        };
        if self.changes.bigints || it.optional {
            return None;
        }
        match (&it.callee, &it.arguments[..]) {
            (callee, [value]) if is_global(callee) => {
                Some(BigIntCall::From(value.as_expression()?))
            }
            (
                Expression::StaticMemberExpression(member),
                [Argument::NumericLiteral(bits), value],
            ) if is_global(&member.object) && !member.optional => {
                let bits = Range::literal(bits.value)?.min;
                let bits = u32::try_from(bits).ok().filter(|it| *it <= 126)?;
                let value = value.as_expression()?;
                match member.property.name.as_str() {
                    "asUintN" => Some(BigIntCall::Unsigned(bits, value)),
                    "asIntN" => Some(BigIntCall::Signed(bits, value)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The range of an expression that gives `BigInt`s.
    pub fn bigint_range(&self, scoping: &Scoping, expression: &Expression<'_>) -> Option<Range> {
        self.bigint_range_in(scoping, expression, &|source| self.source_range(source))
    }

    pub(crate) fn bigint_range_in(
        &self,
        scoping: &Scoping,
        expression: &Expression<'_>,
        ranges: Ranges<'_>,
    ) -> Option<Range> {
        let of = |it: &Expression<'_>| self.bigint_range_in(scoping, it, ranges);
        match expression {
            Expression::BigIntLiteral(it) => Range::only(it.value.parse().ok()?).followed(),
            Expression::ParenthesizedExpression(it) => of(&it.expression),
            Expression::UnaryExpression(it) => Range::of_negated(it.operator, of(&it.argument)?),
            Expression::BinaryExpression(it) => self.bigint_binary_range_in(scoping, it, ranges),
            Expression::ConditionalExpression(it) => {
                Some(of(&it.consequent)?.join(of(&it.alternate)?))
            }
            Expression::LogicalExpression(it) if it.operator != LogicalOperator::And => {
                Some(of(&it.left)?.join(of(&it.right)?))
            }
            Expression::AssignmentExpression(it) if it.operator == AssignmentOperator::Assign => {
                of(&it.right)
            }
            Expression::ComputedMemberExpression(it)
                if let Some((list, _)) = self.list(&it.object) =>
            {
                ranges(Source::Field(list.of, 0))
                    .filter(|_| self.is_bigint_source(Source::Field(list.of, 0)))
            }
            Expression::ComputedMemberExpression(it)
                if let Some(range) = self.typed_bigint_range(scoping, it) =>
            {
                Some(range)
            }
            Expression::CallExpression(it) if let Some((_, method)) = self.list_call(it) => {
                let Expression::StaticMemberExpression(member) = &it.callee else {
                    return None;
                };
                let (list, _) = self.list(&member.object)?;
                let is_element = matches!(
                    method,
                    ListMethod::At | ListMethod::Pop | ListMethod::Shift | ListMethod::Find
                );
                ranges(Source::Field(list.of, 0))
                    .filter(|_| is_element && self.is_bigint_source(Source::Field(list.of, 0)))
            }
            Expression::CallExpression(it) if let Some(call) = self.bigint_call(scoping, it) => {
                match call {
                    BigIntCall::From(value) => {
                        let number = self.range_in(scoping, value, ranges);
                        number.or_else(|| self.known.range(value.node_id()))
                    }
                    BigIntCall::Unsigned(_, value) | BigIntCall::Signed(_, value) => {
                        let all = call.range()?;
                        // Wrapping doesn't change what fits.
                        let value = of(value).filter(|it| it.min >= all.min && it.max <= all.max);
                        Some(value.unwrap_or(all))
                    }
                }
            }
            _ => {
                let source = self.source(scoping, expression)?;
                ranges(source).filter(|_| self.is_bigint_source(source))
            }
        }
    }

    /// The range of what an operator makes of `BigInt`s.
    pub fn bigint_binary_range(
        &self,
        scoping: &Scoping,
        it: &BinaryExpression<'_>,
    ) -> Option<Range> {
        self.bigint_binary_range_in(scoping, it, &|source| self.source_range(source))
    }

    fn bigint_binary_range_in(
        &self,
        scoping: &Scoping,
        it: &BinaryExpression<'_>,
        ranges: Ranges<'_>,
    ) -> Option<Range> {
        let left = self.bigint_range_in(scoping, &it.left, ranges);
        let right = self.bigint_range_in(scoping, &it.right, ranges);
        match (left, right) {
            (Some(left), Some(right)) => Range::of_bigints(it.operator, left, right),
            // The other one is a `BigInt` too, as they can't be mixed.
            (Some(mask), None) | (None, Some(mask))
                if it.operator == BinaryOperator::BitwiseAnd && mask.min >= 0 =>
            {
                Some(Range { min: 0, ..mask })
            }
            _ => None,
        }
    }

    /// The `BigInt` that an expression always gives, if nothing else happens when it runs.
    pub fn constant_bigint(&self, scoping: &Scoping, expression: &Expression<'_>) -> Option<i128> {
        let is_held = |id: &IdentifierReference<'_>| {
            let reference = id.reference_id.get();
            let symbol = reference.and_then(|it| scoping.get_reference(it).symbol_id());
            symbol
                .and_then(|it| self.variables.get(&it))
                .is_some_and(|it| !it.is_checked)
        };
        is_plain(expression, &is_held)
            .then(|| self.bigint_range(scoping, expression)?.single())
            .flatten()
    }

    /// Whether the lowest 64 bits of a `BigInt` can be calculated from those of its parts.
    pub fn has_low_bits(&self, scoping: &Scoping, expression: &Expression<'_>) -> bool {
        let of = |it: &Expression<'_>| self.has_low_bits(scoping, it);
        let by_parts = match expression {
            Expression::ParenthesizedExpression(it) => of(&it.expression),
            Expression::UnaryExpression(it) => is_modular_unary(it.operator) && of(&it.argument),
            Expression::BinaryExpression(it) => match it.operator {
                BinaryOperator::ShiftLeft => {
                    let distance = self.bigint_range(scoping, &it.right);
                    let distance = distance.and_then(Range::single);
                    distance.is_some_and(|it| it >= 0) && of(&it.left)
                }
                operator => is_modular(operator) && of(&it.left) && of(&it.right),
            },
            _ => false,
        };
        by_parts || self.bigint_range(scoping, expression).is_some()
    }
}

/// Whether the lowest bits of the result of an operator only depend on those of its operands.
pub fn is_modular(operator: BinaryOperator) -> bool {
    matches!(
        operator,
        BinaryOperator::Addition
            | BinaryOperator::Subtraction
            | BinaryOperator::Multiplication
            | BinaryOperator::BitwiseAnd
            | BinaryOperator::BitwiseOR
            | BinaryOperator::BitwiseXOR
    )
}

/// The same for an operator with one operand.
pub fn is_modular_unary(operator: UnaryOperator) -> bool {
    matches!(
        operator,
        UnaryOperator::UnaryNegation | UnaryOperator::BitwiseNot
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every range between two small integers.
    fn ranges() -> Vec<Range> {
        let ends = -4..=4;
        let ranges = ends
            .clone()
            .flat_map(|min| (min..=4).map(move |max| Range { min, max }));
        ranges.collect()
    }

    type Calculate = fn(i128, i128) -> Option<i128>;

    #[test]
    fn ranges_hold_every_result() {
        use BinaryOperator as Op;
        let operators: [(Op, Calculate); 10] = [
            (Op::Addition, i128::checked_add),
            (Op::Subtraction, i128::checked_sub),
            (Op::Multiplication, i128::checked_mul),
            (Op::Division, i128::checked_div),
            (Op::Remainder, i128::checked_rem),
            (Op::BitwiseAnd, |x, y| Some(x & y)),
            (Op::BitwiseOR, |x, y| Some(x | y)),
            (Op::BitwiseXOR, |x, y| Some(x ^ y)),
            (Op::ShiftLeft, |x, y| (y >= 0).then(|| x << y)),
            (Op::ShiftRight, |x, y| (y >= 0).then(|| x >> y)),
        ];
        for (operator, calculate) in operators {
            for left in ranges() {
                for right in ranges() {
                    let Some(all) = Range::of_bigints(operator, left, right) else {
                        continue;
                    };
                    for x in left.min..=left.max {
                        for result in (right.min..=right.max).filter_map(|y| calculate(x, y)) {
                            assert!(
                                all.contains(result),
                                "{left:?} {operator:?} {right:?} can be {result}"
                            );
                        }
                    }
                }
            }
        }
    }
}

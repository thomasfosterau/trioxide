//! Arithmetic on `BigInt`s that are Rust integers.

use std::fmt::Write as _;

use oxc_ast::ast::{
    BinaryExpression, CallExpression, Expression, UnaryExpression, UpdateExpression,
};
use oxc_syntax::operator::{BinaryOperator, UnaryOperator, UpdateOperator};

use super::{Ex, Integer, Lowerer, assign::Place, integers::unsigned};
use crate::{
    analysis::Type,
    bigints::{BigIntCall, Width, is_modular, is_modular_unary},
    integers::Range,
};

impl Ex {
    /// A `BigInt` that is a Rust integer.
    pub(super) fn bigint(width: Width, code: String) -> Self {
        Self {
            ty: Type::BigInt(width),
            ..Self::value(code)
        }
    }

    /// The integer that a `BigInt` is, which fits in this width.
    pub(super) fn in_width(&self, width: Width) -> String {
        let ty = width.representation();
        match self.ty {
            Type::BigInt(own) if own == width => self.code.clone(),
            Type::BigInt(own) => {
                let suffix = format!("_{}", own.representation());
                match self.code.strip_suffix(&suffix) {
                    Some(digits) if digits.bytes().all(|it| it.is_ascii_digit()) => {
                        format!("{digits}_{ty}")
                    }
                    _ => format!("({} as {ty})", self.operand()),
                }
            }
            Type::OptionalBigInt(own) => {
                let code = format!("{}.operand()?", self.operand());
                Self::bigint(own, code).in_width(width)
            }
            _ => format!("js::known_bigint::<{ty}>({})?", self.by_ref()),
        }
    }

    /// The `js::OptionalBigInt` that it is, which fits in this width.
    pub(super) fn as_optional_bigint(&self, width: Width) -> String {
        let ty = width.representation();
        match self.ty {
            Type::OptionalBigInt(own) if own == width => self.code.clone(),
            Type::OptionalBigInt(_) => {
                format!("{}.converted(|it| it as {ty})", self.operand())
            }
            Type::BigInt(_) => format!("js::OptionalBigInt::of({})", self.in_width(width)),
            _ => format!("js::OptionalBigInt::<{ty}>::declared({})?", self.by_ref()),
        }
    }

    fn pure_if(self, is_pure: bool) -> Self {
        if is_pure { self.pure() } else { self }
    }
}

/// `operator` on two `BigInt`s in these ranges, whose result is in `result`.
fn calculated(
    operator: BinaryOperator,
    (left, left_range): (&Ex, Range),
    (right, right_range): (&Ex, Range),
    result: Range,
) -> Option<Ex> {
    use BinaryOperator as Op;
    let mut width = Width::of(left_range.join(result));
    let is_pure = left.is_pure && right.is_pure;
    let of = |width: Width, code: String| {
        let value = Ex::bigint(width, code);
        let code = value.in_width(Width::of(result));
        Ex::bigint(Width::of(result), code)
    };
    if matches!(operator, Op::ShiftLeft | Op::ShiftRight) {
        // The sign fills an integer that is shifted further than it has bits, if it has one.
        if width == Width::Unsigned && right_range.max >= width.bits().into() {
            width = Width::Wide;
        }
        let bits = width.bits();
        let is_inside = right_range.max < bits.into();
        let distance = match right_range.single() {
            Some(distance) => distance.min(i128::from(bits) - 1).to_string(),
            None if is_inside => right.in_width(Width::of(right_range)),
            None => format!(
                "({}).min({})",
                right.in_width(Width::of(right_range)),
                bits - 1
            ),
        };
        let symbol = if operator == Op::ShiftLeft {
            "<<"
        } else {
            ">>"
        };
        let code = format!("({} {symbol} {distance})", left.in_width(width));
        return Some(of(width, code).pure_if(is_pure));
    }
    width = Width::of(left_range.join(right_range).join(result));
    let symbol = match operator {
        Op::Addition => "+",
        Op::Subtraction => "-",
        Op::Multiplication => "*",
        Op::Division => "/",
        Op::Remainder => "%",
        Op::BitwiseAnd => "&",
        Op::BitwiseOR => "|",
        Op::BitwiseXOR => "^",
        _ => return None,
    };
    let is_quotient = matches!(operator, Op::Division | Op::Remainder);
    if is_quotient && !Range::divides(left_range, right_range) {
        width = Width::Wide;
    }
    let (x, y) = (left.in_width(width), right.in_width(width));
    if is_quotient
        && width == Width::Signed
        && right_range.min > 0
        && let Some(ty) = unsigned(left_range, right_range)
    {
        let code = format!("(({x} as {ty} {symbol} {y} as {ty}) as i64)");
        return Some(of(width, code).pure_if(is_pure));
    }
    if is_quotient && right_range.min <= 0 && right_range.max >= 0 {
        return Some(of(width, format!("({x} {symbol} js::divisor({y})?)")));
    }
    Some(of(width, format!("({x} {symbol} {y})")).pure_if(is_pure))
}

/// An operand of a comparison, which a Number can be too, in an integer of this width.
fn compared(side: &Ex, width: Width) -> String {
    match (side.ty, &side.integer) {
        (Type::Number, Some(Integer::Literal(value))) => {
            let value = Range::literal(*value).map_or(0, |it| it.min);
            width.literal(value)
        }
        (Type::Number, _) => Ex::bigint(Width::Signed, side.to_whole()).in_width(width),
        _ => side.in_width(width),
    }
}

impl<'a> Lowerer<'_, 'a> {
    fn bigint_range(&self, expression: &Expression<'a>) -> Option<Range> {
        let analysis = &self.module.analysis;
        analysis.bigint_range(&self.module.scoping, expression)
    }

    /// The `BigInt` that an expression always gives.
    pub(super) fn constant_bigint(&self, expression: &Expression<'a>) -> Option<i128> {
        let analysis = &self.module.analysis;
        analysis.constant_bigint(&self.module.scoping, expression)
    }

    /// The range of the `BigInt`s that a target holds, if that is known.
    pub(super) fn bigint_place_range(&self, place: &Place) -> Option<Range> {
        let (ty, range) = match place {
            Place::Variable(symbol) => {
                let variable = self.variable(*symbol)?;
                (variable.ty, variable.range)
            }
            Place::Field(_, field) => (field.ty, field.range),
            Place::Element(_, _, items) => return items.as_ref()?.elements.bigint_range(),
            Place::ListElement(_, element) => {
                let list = &self.module.analysis.structs.all[element.list.of.0];
                (element.element, list.fields.first()?.range)
            }
            _ => return None,
        };
        range.filter(|_| matches!(ty.defined(), Type::BigInt(_)))
    }

    /// `left + right`, `left < right` and so on, of `BigInt`s that are integers.
    pub(super) fn bigint_binary(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        let (analysis, scoping) = (&self.module.analysis, &self.module.scoping);
        let symbol = match it.operator {
            BinaryOperator::LessThan => Some("<"),
            BinaryOperator::GreaterThan => Some(">"),
            BinaryOperator::LessEqualThan => Some("<="),
            BinaryOperator::GreaterEqualThan => Some(">="),
            BinaryOperator::StrictEquality | BinaryOperator::Equality => Some("=="),
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => Some("!="),
            _ => None,
        };
        let sides = [&it.left, &it.right];
        if symbol.is_none() {
            let result = analysis.bigint_binary_range(scoping, it);
            // What is masked can be too large before that.
            if it.operator == BinaryOperator::BitwiseAnd
                && result.is_some_and(|it| Width::of(it) != Width::Wide)
                && sides.iter().any(|it| self.constant_bigint(it).is_some())
                && sides.iter().any(|it| self.bigint_range(it).is_none())
                && sides.iter().all(|it| analysis.has_low_bits(scoping, it))
            {
                let result = Width::of(result?);
                let code = format!(
                    "({} & {})",
                    self.low_bits(&it.left),
                    self.low_bits(&it.right)
                );
                let value = Ex::bigint(Width::Unsigned, code);
                return Some(Ex::bigint(result, value.in_width(result)));
            }
            let result = result?;
            let (left, right) = (self.bigint_range(&it.left)?, self.bigint_range(&it.right)?);
            let operands = self.operands(&sides);
            return calculated(
                it.operator,
                (&operands[0], left),
                (&operands[1], right),
                result,
            );
        }
        let ranges = sides.map(|side| self.bigint_range(side));
        let is_loose = !matches!(
            it.operator,
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
        );
        // `value < 10`.
        let number = |side: &Expression<'a>| analysis.range(scoping, side).filter(|_| is_loose);
        let (left, right) = match ranges {
            [Some(left), Some(right)] => (left, right),
            [Some(left), None] => (left, number(&it.right)?),
            [None, Some(right)] => (number(&it.left)?, right),
            [None, None] => return None,
        };
        let width = Width::of(left.join(right));
        let operands = self.operands(&sides);
        if operands.iter().any(|it| it.ty.is_optional()) {
            let width = Width::of_optional(left.join(right));
            return Some(self.optional_bigint_compared(symbol?, &operands, width));
        }
        let is_pure = operands.iter().all(|it| it.is_pure);
        let (left, right) = (compared(&operands[0], width), compared(&operands[1], width));
        Some(Ex::boolean(format!("{left} {} {right}", symbol?)).pure_if(is_pure))
    }

    /// `left < right` and so on, where one or both can be `undefined`, which is neither less nor
    /// more than anything.
    fn optional_bigint_compared(&mut self, symbol: &str, operands: &[Ex], width: Width) -> Ex {
        let names = ["left", "right"].map(|name| self.temporary(name));
        let mut code = String::from("{ ");
        let mut tests = Vec::new();
        for (name, operand) in names.iter().zip(operands) {
            let _ = write!(
                code,
                "let {name} = {}; ",
                match operand.ty {
                    ty if ty.is_optional() => {
                        tests.push(format!("!{name}.is_undefined()"));
                        operand.as_optional_bigint(width)
                    }
                    _ => compared(operand, width),
                }
            );
        }
        let values = names.iter().zip(operands).map(|(name, operand)| {
            let integer = if operand.ty.is_optional() {
                ".integer()"
            } else {
                ""
            };
            format!("{name}{integer}")
        });
        let [left, right] = &values.collect::<Vec<_>>()[..] else {
            unreachable!("there are two operands");
        };
        // Two that are `undefined` hold the same.
        if matches!(symbol, "==" | "!=") {
            if tests.len() == 2 {
                let _ = write!(code, "{left} {symbol} {right} }}");
            } else if symbol == "==" {
                let _ = write!(code, "{} && {left} == {right} }}", tests[0]);
            } else {
                let _ = write!(code, "!({} && {left} == {right}) }}", tests[0]);
            }
        } else {
            tests.push(format!("{left} {symbol} {right}"));
            let _ = write!(code, "{} }}", tests.join(" && "));
        }
        Ex::boolean(code)
    }

    /// `-value` and `~value`.
    pub(super) fn bigint_unary(&mut self, it: &UnaryExpression<'a>) -> Option<Ex> {
        let range = self.bigint_range(&it.argument)?;
        let result = Range::of_negated(it.operator, range)?;
        let width = Width::of(range.join(result));
        let value = self.expression(&it.argument);
        let symbol = if it.operator == UnaryOperator::BitwiseNot {
            "!"
        } else {
            "-"
        };
        let calculated = Ex::bigint(width, format!("({symbol}{})", value.in_width(width)));
        let result = Width::of(result);
        Some(Ex::bigint(result, calculated.in_width(result)).pure_if(value.is_pure))
    }

    /// The lowest 64 bits of a `BigInt` as a `u64`, if [`has_low_bits`] says that this works.
    ///
    /// [`has_low_bits`]: crate::analysis::Analysis::has_low_bits
    fn low_bits(&mut self, expression: &Expression<'a>) -> String {
        if let Some(value) = self.constant_bigint(expression) {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "these are the lowest bits"
            )]
            return format!("{}_u64", value as u64);
        }
        match expression {
            Expression::ParenthesizedExpression(it) => return self.low_bits(&it.expression),
            Expression::UnaryExpression(it) if is_modular_unary(it.operator) => {
                let value = self.low_bits(&it.argument);
                return match it.operator {
                    UnaryOperator::BitwiseNot => format!("(!{value})"),
                    _ => format!("{value}.wrapping_neg()"),
                };
            }
            Expression::BinaryExpression(it) if it.operator == BinaryOperator::ShiftLeft => {
                let distance = self.bigint_range(&it.right).and_then(Range::single);
                if let Some(distance) = distance.and_then(|it| u32::try_from(it).ok()) {
                    let value = self.low_bits(&it.left);
                    return if distance < 64 {
                        format!("({value} << {distance})")
                    } else {
                        format!("({value} & 0)")
                    };
                }
            }
            Expression::BinaryExpression(it) if is_modular(it.operator) => {
                let (left, right) = (self.low_bits(&it.left), self.low_bits(&it.right));
                return match it.operator {
                    BinaryOperator::Addition => format!("{left}.wrapping_add({right})"),
                    BinaryOperator::Subtraction => format!("{left}.wrapping_sub({right})"),
                    BinaryOperator::Multiplication => format!("{left}.wrapping_mul({right})"),
                    BinaryOperator::BitwiseAnd => format!("({left} & {right})"),
                    BinaryOperator::BitwiseOR => format!("({left} | {right})"),
                    _ => format!("({left} ^ {right})"),
                };
            }
            _ => {}
        }
        self.expression(expression).in_width(Width::Unsigned)
    }

    /// `BigInt(value)`, `BigInt.asUintN(bits, value)`, `Number(value)` and so on.
    pub(super) fn bigint_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let (analysis, scoping) = (&self.module.analysis, &self.module.scoping);
        if let Some(value) = analysis.number_of_bigint(scoping, it) {
            let range = self.bigint_range(value)?;
            let value = self.expression(value);
            let number = if range.is_exact() {
                Ex::wide(value.in_width(Width::Signed))
            } else {
                let code = value.in_width(Width::of(range));
                Ex::number(format!("({code} as f64)")).simple()
            };
            return Some(number.pure_if(value.is_pure));
        }
        let (bits, value, is_signed) = match analysis.bigint_call(scoping, it)? {
            BigIntCall::From(value) => {
                analysis.operand_range(scoping, value)?;
                let width = Width::of(analysis.operand_range(scoping, value)?);
                let value = self.expression(value);
                let whole = Ex::bigint(Width::Signed, value.to_whole());
                return Some(Ex::bigint(width, whole.in_width(width)).pure_if(value.is_pure));
            }
            BigIntCall::Unsigned(bits, value) => (bits, value, false),
            BigIntCall::Signed(bits, value) => (bits, value, true),
        };
        let width = match &it.arguments[..] {
            _ if bits == 0 || bits > 64 => return None,
            _ if is_signed || bits < 64 => Width::Signed,
            _ => Width::Unsigned,
        };
        // Wrapping doesn't change what fits.
        let end = 1_i128 << (bits - u32::from(is_signed));
        let range = self.bigint_range(value);
        if let Some(range) = range
            && range.max < end
            && range.min >= if is_signed { -end } else { 0 }
        {
            let value = self.expression(value);
            let width = Width::of(range);
            // `undefined` isn't one.
            return Some(if value.ty.is_optional() {
                Ex::bigint(width, value.in_width(width))
            } else {
                value
            });
        }
        let low = if analysis.has_low_bits(scoping, value) {
            self.low_bits(value)
        } else {
            let value = self.expression(value);
            format!("js::to_low_bits({})?", value.by_ref())
        };
        let unused = 64 - bits;
        let code = match (is_signed, unused) {
            (true, 0) => format!("({low} as i64)"),
            (true, _) => format!("(({low} << {unused}) as i64 >> {unused})"),
            (false, 0) => low,
            (false, _) => format!("(({low} & {}) as i64)", end - 1),
        };
        Some(Ex::bigint(width, code))
    }

    /// The new value of what holds a `BigInt` in the range `all`, for `+=` and so on.
    pub(super) fn bigint_compound(
        &self,
        operator: BinaryOperator,
        right: &Expression<'a>,
        all: Range,
        left: &Ex,
        right_value: &Ex,
        is_limited: bool,
    ) -> Option<Ex> {
        let range = self.bigint_range(right)?;
        let result = match (Range::of_bigints(operator, all, range), operator) {
            (Some(result), _) => result,
            // It holds everything that it is given.
            (None, BinaryOperator::Addition | BinaryOperator::Subtraction) => all,
            (None, _) => return None,
        };
        // Elements of typed arrays hold what is left of it, but it can be used too.
        let result = if is_limited {
            result.within(Some(all))
        } else {
            result
        };
        calculated(operator, (left, all), (right_value, range), result)
    }

    /// `++` and `--` of what holds a `BigInt` in the range `all`. `code` is the start of a block.
    pub(super) fn update_bigint(
        &mut self,
        it: &UpdateExpression<'a>,
        place: &Place,
        current: &Ex,
        all: Range,
        is_used: bool,
        mut code: String,
    ) -> Ex {
        let operator = match it.operator {
            UpdateOperator::Increment => "+",
            UpdateOperator::Decrement => "-",
        };
        let width = match place {
            Place::Element(..) => Width::Wide,
            _ => Width::of(all),
        };
        let updated = |old: &str| Ex::bigint(width, format!("({old} {operator} 1)"));
        let current = current.in_width(width);
        if !is_used {
            let put = self.put(place, &updated(&current));
            return Ex::value(if code == "{ " && !put.starts_with("let ") {
                put.trim_end_matches(';').to_owned()
            } else {
                format!("{code}{put} }}")
            });
        }
        let (old, new) = (self.temporary("old"), self.temporary("updated"));
        let put = self.put(place, &Ex::bigint(width, new.clone()));
        let result = if it.prefix { &new } else { &old };
        let _ = write!(
            code,
            "let {old} = {current}; let {new} = {}; {put} {result} }}",
            updated(&old).code
        );
        Ex::bigint(width, format!("({code})"))
    }
}

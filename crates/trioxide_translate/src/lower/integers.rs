//! Arithmetic on variables and lengths that are integers.

use std::fmt::Write as _;

use oxc_ast::ast::{
    AssignmentExpression, BinaryExpression, CallExpression, ConditionalExpression, UpdateExpression,
};
use oxc_syntax::{
    operator::{BinaryOperator, UpdateOperator},
    symbol::SymbolId,
};

use super::{Capture, Ex, Integer, Lowerer, assign::Place};
use crate::{
    analysis::{MathFunction, Type},
    integers::{Range, quotient},
};

impl Ex {
    /// The Number as an `i64`, if it is made of an integer.
    pub(super) fn whole(&self) -> Option<String> {
        Some(match self.integer.as_ref()? {
            Integer::Signed(code) | Integer::Unsigned(code) => format!("i64::from({code})"),
            Integer::Wide(code) => code.clone(),
            Integer::Proven(code) => format!("js::known_integer({code})"),
            Integer::Literal(value) => format!("{}_i64", Range::literal(*value)?.min),
            Integer::Optional(_) => return None,
        })
    }

    /// The same for one that is proven to be an integer.
    pub(super) fn to_whole(&self) -> String {
        if let Some(Integer::Optional(code)) = &self.integer {
            return format!("{code}.integer()");
        }
        self.whole()
            .unwrap_or_else(|| format!("js::known_integer({})", self.to_number()))
    }

    /// A Number as an index: an `i64` or an `f64`.
    pub(super) fn index(&self) -> String {
        if self.is_counted() {
            self.to_whole()
        } else {
            self.to_number()
        }
    }

    /// A Number that may be `undefined` as an index.
    pub(super) fn any_index(&self) -> String {
        match self.ty {
            Type::Number => self.index(),
            _ => self.optional_index(),
        }
    }

    /// What may be `undefined` as an index.
    pub(super) fn optional_index(&self) -> String {
        match &self.integer {
            Some(Integer::Optional(code)) => code.clone(),
            _ => self.represented_as(Type::OptionalNumber),
        }
    }

    /// Whether it is an integer that isn't known yet.
    pub(super) fn is_counted(&self) -> bool {
        !matches!(
            self.integer,
            None | Some(Integer::Literal(_) | Integer::Optional(_))
        )
    }

    /// Whether it already is a Rust integer. Arithmetic on others is cheaper as they are.
    pub(super) fn is_whole(&self) -> bool {
        !matches!(
            self.integer,
            None | Some(Integer::Literal(_) | Integer::Proven(_) | Integer::Optional(_))
        )
    }

    /// An `f64` that is proven to be an integer.
    pub(super) fn known_whole(code: String) -> Self {
        Self {
            integer: Some(Integer::Proven(code.clone())),
            ..Self::number(code).simple()
        }
    }

    /// What a `js::OptionalInteger` stands for.
    pub(super) fn optional_integer(code: String) -> Self {
        let value = Self::optional(Type::OptionalNumber, format!("{code}.optional()"));
        Self {
            integer: Some(Integer::Optional(code)),
            ..value
        }
    }

    /// As a `js::OptionalInteger`, if this is proven to fit in one.
    pub(super) fn as_optional_integer(&self) -> String {
        if let Some(Integer::Optional(code)) = &self.integer {
            return code.clone();
        }
        if self.code == "js::Value::Undefined" {
            return super::undefined(Type::OptionalInteger).to_owned();
        }
        match self.whole().filter(|_| self.ty == Type::Number) {
            Some(code) => format!("js::OptionalInteger::of({code})"),
            None => format!(
                "js::OptionalInteger::known({})",
                self.represented_as(Type::OptionalNumber)
            ),
        }
    }

    pub(super) fn wide(code: String) -> Self {
        Self::integer(Integer::Wide(code))
    }
}

/// Two integers compared, where at least one of them isn't a literal.
pub(super) fn compared(symbol: &str, left: &Ex, right: &Ex) -> Option<Ex> {
    let optional = |it: &Ex| match &it.integer {
        Some(Integer::Optional(code)) => Some(code.clone()),
        _ => None,
    };
    let (one, other) = (optional(left), optional(right));
    if one.is_some() || other.is_some() {
        let function = match symbol {
            "<" => "is_less",
            ">" => "is_greater",
            "<=" => "is_at_most",
            ">=" => "is_at_least",
            _ => return None,
        };
        let (x, y) = (
            one.or_else(|| left.whole())?,
            other.or_else(|| right.whole())?,
        );
        return Some(Ex::boolean(format!("js::{function}({x}, {y})")).simple());
    }
    if !left.is_whole() && !right.is_whole() {
        return None;
    }
    let (x, y) = (left.whole()?, right.whole()?);
    let is_pure = left.is_pure && right.is_pure;
    let result = Ex::boolean(format!("{x} {symbol} {y}"));
    Some(if is_pure { result.pure() } else { result })
}

/// The unsigned Rust type for dividing integers in these ranges, if they have no sign. That is
/// quicker than with one.
pub(super) fn unsigned(left: Range, right: Range) -> Option<&'static str> {
    let all = left.join(right);
    (all.min >= 0 && all.max <= i64::MAX.into()).then(|| {
        if all.max <= u32::MAX.into() {
            "u32"
        } else {
            "u64"
        }
    })
}

/// `operator` on two integers in these ranges, whose result is in `result`.
fn calculated(
    operator: BinaryOperator,
    (left, left_range): (&Ex, Range),
    (right, right_range): (&Ex, Range),
    result: Range,
) -> Option<Ex> {
    let symbol = match operator {
        BinaryOperator::Addition => "+",
        BinaryOperator::Subtraction => "-",
        BinaryOperator::Multiplication => "*",
        BinaryOperator::Remainder => "%",
        _ => return None,
    };
    let range = Range::calculate(operator, left_range, right_range)?;
    let (x, y) = (left.to_whole(), right.to_whole());
    let code = match unsigned(left_range, right_range) {
        Some(ty) if operator == BinaryOperator::Remainder => {
            format!("(({x} as {ty} % {y} as {ty}) as i64)")
        }
        _ => format!("({x} {symbol} {y})"),
    };
    // Of the operators here, only `*` by one of these never rounds a Number.
    let is_scaled = operator == BinaryOperator::Multiplication && [left, right].iter().any(|it| {
        it.whole().is_some()
            && matches!(it.integer, Some(Integer::Literal(value)) if Range::is_power_of_two(value))
    });
    let value = Ex::wide(if range.is_exact() || result.is_exact() || is_scaled {
        code
    } else {
        format!("js::rounded_integer{code}")
    });
    let is_pure = left.is_pure && right.is_pure;
    Some(if is_pure { value.pure() } else { value })
}

impl<'a> Lowerer<'_, 'a> {
    /// The range of what a target holds, if that is known.
    pub(super) fn place_range(&self, place: &Place) -> Option<Range> {
        match place {
            Place::Variable(symbol) => {
                let variable = self.variable(*symbol)?;
                variable.range.filter(|_| variable.ty == Type::Number)
            }
            Place::Field(_, field) => field.range.filter(|_| field.ty == Type::Number),
            _ => None,
        }
    }

    /// `left + right` and so on, as integers.
    pub(super) fn whole_binary(
        &self,
        it: &BinaryExpression<'a>,
        left: &Ex,
        right: &Ex,
    ) -> Option<Ex> {
        let (analysis, scoping) = (&self.module.analysis, &self.module.scoping);
        if !left.is_whole() && !right.is_whole() {
            return None;
        }
        let result = analysis.binary_range(scoping, it)?;
        let left_range = analysis.operand_range(scoping, &it.left)?;
        let right_range = analysis.operand_range(scoping, &it.right)?;
        calculated(
            it.operator,
            (left, left_range),
            (right, right_range),
            result,
        )
    }

    /// The new value of what holds an integer in the range `all`, for `+=` and so on.
    pub(super) fn whole_compound(
        &self,
        it: &AssignmentExpression<'a>,
        all: Range,
        left: &Ex,
        right: &Ex,
    ) -> Option<Ex> {
        let (analysis, scoping) = (&self.module.analysis, &self.module.scoping);
        if !left.is_whole() && !right.is_whole() {
            return None;
        }
        let operator = it.operator.to_binary_operator()?;
        let right_range = analysis.operand_range(scoping, &it.right)?;
        let (before, result) = analysis.compound_range(it, operator, all, Some(right_range))?;
        calculated(operator, (left, before), (right, right_range), result)
    }

    /// `Math.floor(a / b)` and `Math.trunc(a / b)` of integers.
    pub(super) fn whole_quotient(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let (analysis, scoping) = (&self.module.analysis, &self.module.scoping);
        let (division, is_floor) = analysis.whole_division(scoping, it)?;
        analysis.range(scoping, &division.left)?;
        let left_range = analysis.operand_range(scoping, &division.left)?;
        let right_range = analysis.operand_range(scoping, &division.right)?;
        quotient(left_range, right_range, is_floor)?;
        let operands = self.operands(&[&division.left, &division.right]);
        let [left, right] = &operands[..] else {
            return None;
        };
        let (x, y) = (left.to_whole(), right.to_whole());
        // Without a sign, dividing by a power of two is only a shift.
        let value = Ex::wide(match unsigned(left_range, right_range) {
            Some(ty) => format!("(({x} as {ty} / {y} as {ty}) as i64)"),
            None => format!("({x}).div_euclid({y})"),
        });
        let is_pure = left.is_pure && right.is_pure;
        Some(if is_pure { value.pure() } else { value })
    }

    /// A function of `Math` on integers, if that gives one.
    pub(super) fn whole_math(
        &self,
        function: MathFunction,
        it: &CallExpression<'a>,
        numbers: &[Ex],
    ) -> Option<Ex> {
        let (analysis, scoping) = (&self.module.analysis, &self.module.scoping);
        if !numbers.iter().any(Ex::is_whole) {
            return None;
        }
        let ranges = it.arguments.iter().map(|it| {
            let argument = it.as_expression()?;
            analysis.operand_range(scoping, argument)
        });
        function.range(&ranges.collect::<Option<Vec<_>>>()?)?;
        let mut arguments = numbers.iter().map(Ex::to_whole);
        let first = arguments.next()?;
        let value = Ex::wide(match function {
            MathFunction::Function("abs") => format!("({first}).abs()"),
            MathFunction::Function("sign") => format!("({first}).signum()"),
            MathFunction::List("max_of") => {
                arguments.fold(first, |all, it| format!("({all}).max({it})"))
            }
            MathFunction::List("min_of") => {
                arguments.fold(first, |all, it| format!("({all}).min({it})"))
            }
            _ => first,
        });
        let is_pure = numbers.iter().all(|it| it.is_pure);
        Some(if is_pure { value.pure() } else { value })
    }

    /// `if test { consequent } else { alternate }` of integers.
    pub(super) fn whole_choice(
        &self,
        it: &ConditionalExpression<'a>,
        test: &str,
        consequent: &Ex,
        alternate: &Ex,
    ) -> Option<Ex> {
        let (analysis, scoping) = (&self.module.analysis, &self.module.scoping);
        if !consequent.is_whole() && !alternate.is_whole() {
            return None;
        }
        analysis.operand_range(scoping, &it.consequent)?;
        analysis.operand_range(scoping, &it.alternate)?;
        let (consequent, alternate) = (consequent.to_whole(), alternate.to_whole());
        Some(Ex::wide(format!(
            "(if {test} {{ {consequent} }} else {{ {alternate} }})"
        )))
    }

    /// `++` and `--` of a Rust variable that is an integer.
    pub(super) fn update_whole(
        &self,
        it: &UpdateExpression<'a>,
        symbol: SymbolId,
        all: Range,
        is_used: bool,
    ) -> Ex {
        let name = self.name(Capture::Symbol(symbol));
        let operator = match it.operator {
            UpdateOperator::Increment => "+",
            UpdateOperator::Decrement => "-",
        };
        let (_, after) = self.module.analysis.update_range(it, all);
        let step = if after.is_exact() {
            format!("{name} {operator}= 1")
        } else {
            format!("{name} = js::rounded_integer({name} {operator} 1)")
        };
        if !is_used {
            return Ex::number(step);
        }
        let mut code = "{ ".to_owned();
        let old = self.temporary("old");
        let _ = if it.prefix {
            write!(code, "{step}; {name} }}")
        } else {
            write!(code, "let {old} = {name}; {step}; {old} }}")
        };
        Ex::wide(format!("({code})"))
    }

    /// The same of anything else that holds one, `current`. `code` is the start of a block.
    pub(super) fn update_whole_place(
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
        let (_, after) = self.module.analysis.update_range(it, all);
        let updated = |old: &str| {
            Ex::wide(if after.is_exact() {
                format!("({old} {operator} 1)")
            } else {
                format!("js::rounded_integer({old} {operator} 1)")
            })
        };
        let current = current.to_whole();
        if !is_used {
            let put = self.put(place, &updated(&current));
            return Ex::value(if code == "{ " && !put.starts_with("let ") {
                put.trim_end_matches(';').to_owned()
            } else {
                format!("{code}{put} }}")
            });
        }
        let (old, new) = (self.temporary("old"), self.temporary("updated"));
        let put = self.put(place, &Ex::wide(new.clone()));
        let result = if it.prefix { &new } else { &old };
        let _ = write!(
            code,
            "let {old} = {current}; let {new} = {}; {put} {result} }}",
            updated(&old).to_whole()
        );
        Ex::wide(format!("({code})"))
    }
}

//! Calls of global functions and of `test` of regular expressions.

use oxc_ast::ast::{CallExpression, Expression};

use super::{Ex, Lowerer, quote};
use crate::{analysis::Type, globals::GlobalFunction};

impl<'a> Lowerer<'_, 'a> {
    /// `Number(text)` and the like, of values whose types are known.
    pub(super) fn global_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let function = self.module.analysis.global_call(&self.module.scoping, it)?;
        let arguments: Option<Vec<_>> = it.arguments.iter().map(|it| it.as_expression()).collect();
        let arguments = arguments?;
        let ty = self.type_of(arguments[0]);
        let radix = match arguments.get(1) {
            None => 0,
            Some(Expression::NumericLiteral(it)) if (2.0..=36.0).contains(&it.value) => {
                super::literal_to_uint32(it.value)
            }
            Some(_) => return None,
        };
        let is_handled = match function {
            GlobalFunction::Number => matches!(
                ty,
                Type::Number | Type::Boolean | Type::String | Type::OptionalNumber
            ),
            GlobalFunction::String => matches!(ty, Type::Number | Type::String),
            GlobalFunction::ParseFloat | GlobalFunction::ParseInt => ty == Type::String,
            _ => ty == Type::Number,
        };
        if !is_handled {
            return None;
        }
        let value = self.expression(arguments[0]);
        let looking = value.place();
        let text = || {
            if value.stored.is_some() {
                looking.place.clone()
            } else {
                value.string_ref()
            }
        };
        let number = |code: String| Ex::number(code).simple();
        Some(match function {
            GlobalFunction::Number if ty == Type::String => {
                number(looking.wrap(&format!("js::string_to_number({})", text())))
            }
            GlobalFunction::Number => number(value.to_number()),
            GlobalFunction::String if ty == Type::String => value,
            GlobalFunction::String => Ex::string(format!("js::number_to_string({})", value.code)),
            GlobalFunction::ParseFloat => {
                number(looking.wrap(&format!("js::parse_float({})", text())))
            }
            GlobalFunction::ParseInt => {
                number(looking.wrap(&format!("js::parse_int({}, {radix})", text())))
            }
            GlobalFunction::IsNan => Ex::boolean(format!("{}.is_nan()", value.operand())).simple(),
            GlobalFunction::IsFinite => {
                Ex::boolean(format!("{}.is_finite()", value.operand())).simple()
            }
            GlobalFunction::IsInteger => {
                Ex::boolean(format!("js::is_integer({})", value.code)).simple()
            }
        })
    }

    /// `/pattern/.test(text)`.
    pub(super) fn pattern_test(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let analysis = &self.module.analysis;
        let (pattern, text) = analysis.pattern_test(&self.module.scoping, it)?;
        if self.type_of(text) != Type::String {
            return None;
        }
        let is_remembered = analysis.changes.last_match;
        let text = self.expression(text).string_ref();
        let (source, flags) = (quote(&pattern.source), quote(&pattern.flags));
        let code = format!("js::regexp_test!({source}, {flags}, {text}, {is_remembered})?");
        Some(Ex::boolean(code).simple())
    }
}

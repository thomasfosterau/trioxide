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
        if function == GlobalFunction::String && matches!(ty, Type::Instance(_)) {
            let parts = self.primitive(arguments[0]).string_parts("to_string");
            return Some(Ex::concatenation(parts));
        }
        if function == GlobalFunction::Number && matches!(ty, Type::Instance(_)) {
            return Some(Ex::number(self.primitive(arguments[0]).to_number()));
        }
        let is_handled = match function {
            GlobalFunction::Number => matches!(
                ty,
                Type::Number
                    | Type::Boolean
                    | Type::String
                    | Type::OptionalNumber
                    | Type::OptionalString
            ),
            GlobalFunction::String | GlobalFunction::Boolean => !matches!(ty, Type::Instance(_)),
            GlobalFunction::ParseFloat | GlobalFunction::ParseInt => {
                matches!(ty, Type::String | Type::OptionalString)
            }
            _ => ty == Type::Number,
        };
        if !is_handled {
            return None;
        }
        let value = self.expression(arguments[0]);
        let looking = value.place();
        let text = || {
            if ty == Type::OptionalString {
                format!("&{}.or_undefined()", looking.place)
            } else if value.stored.is_some() {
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
            GlobalFunction::String if ty == Type::Number => {
                Ex::string(format!("js::number_to_string({})", value.code))
            }
            GlobalFunction::String => Ex::string(format!("js::string_of({})?", value.by_ref())),
            GlobalFunction::Boolean => Ex::boolean(value.condition()),
            GlobalFunction::ParseFloat => {
                number(looking.wrap(&format!("js::parse_float({})", text())))
            }
            GlobalFunction::ParseInt => {
                number(looking.wrap(&format!("js::parse_int({}, {radix})", text())))
            }
            GlobalFunction::FromCharCode => {
                let unit = format!("js::unit_of({})", value.to_number());
                super::strings::unit_as(
                    Type::String,
                    format!("::std::option::Option::Some({unit})"),
                    true,
                )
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

    /// A reference to `object`, if this is `Object.entries(object)`.
    pub(super) fn entries_of(&mut self, it: &Expression<'a>) -> Option<String> {
        let Expression::CallExpression(it) = it.without_parentheses() else {
            return None;
        };
        let function = self.module.analysis.built_in(&self.module.scoping, it)?;
        let is_entries = function.rust == "object_entries";
        let object = it.arguments.first()?.as_expression()?;
        is_entries.then(|| self.expression(object).by_ref())
    }

    /// A call of a function of `Object` or `Array`.
    pub(super) fn built_in(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let function = self.module.analysis.built_in(&self.module.scoping, it)?;
        let arguments: Vec<_> = it
            .arguments
            .iter()
            .map(super::expression::argument_expression)
            .collect();
        let operands = self.operands(&arguments);
        let is_generic = matches!(function.rust, "object_has_own" | "has_own_property");
        let as_argument = |(index, it): (usize, &Ex)| {
            if is_generic && index == 1 {
                it.as_operand()
            } else {
                it.by_ref()
            }
        };
        let arguments: Vec<String> = operands.iter().enumerate().map(as_argument).collect();
        let code = format!("js::{}({})?", function.rust, arguments.join(", "));
        Some(match function.returns {
            Type::Boolean => Ex::boolean(code).simple(),
            Type::String => Ex::string(code),
            _ => Ex::value(code),
        })
    }

    /// `/pattern/.test(text)`.
    pub(super) fn pattern_test(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let analysis = &self.module.analysis;
        let (pattern, text) = analysis.pattern_test(&self.module.scoping, it)?;
        let ty = self.type_of(text);
        if matches!(ty, Type::Instance(_)) {
            return None;
        }
        let is_remembered = analysis.changes.last_match;
        let text = self.expression(text);
        let text = match ty {
            Type::String => text.string_ref(),
            _ => format!("&js::to_string({})?", text.by_ref()),
        };
        let (source, flags) = (quote(&pattern.source), quote(&pattern.flags));
        let code = format!("js::regexp_test!({source}, {flags}, {text}, {is_remembered})?");
        Some(Ex::boolean(code).simple())
    }

    /// `object.test(argument)`, which mostly is a regular expression's.
    pub(super) fn pattern_test_in(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let [argument] = &it.arguments[..] else {
            return None;
        };
        let argument = argument.as_expression()?;
        let changes = self.module.analysis.changes;
        let is_plain = !changes.patterns
            && !it.optional
            && !member.optional
            && member.property.name == "test"
            && !matches!(member.object, Expression::Super(_))
            && self.type_of(&member.object) == Type::Any
            && !matches!(self.type_of(argument), Type::Instance(_))
            // Finding the method comes first, which may throw.
            && self.is_quiet(argument);
        if !is_plain {
            return None;
        }
        let source = quote(&self.describe(&it.callee));
        let site = super::site(&member.property.name);
        let operands = self.operands(&[&member.object, argument]);
        Some(Ex::value(format!(
            "js::regexp_test_in({}, {}, {site}, {source}, {})?",
            operands[0].by_ref(),
            operands[1].by_ref(),
            changes.last_match
        )))
    }

    /// `text.replace(/pattern/, replacement)`.
    pub(super) fn pattern_replace(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let analysis = &self.module.analysis;
        let call = analysis.pattern_replace(&self.module.scoping, it)?;
        // Anything else than a String may throw before the replacement is evaluated.
        let is_quiet = matches!(
            call.replacement,
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
        ) || self.is_quiet(call.replacement);
        if call.ty != Type::String && !is_quiet {
            return None;
        }
        let is_remembered = analysis.changes.last_match;
        let (source, flags) = (quote(&call.pattern.source), quote(&call.pattern.flags));
        let operands = self.operands(&[call.object, call.replacement]);
        let replacement = operands[1].by_ref();
        if call.ty == Type::String {
            let text = operands[0].string_ref();
            return Some(Ex::string(format!(
                "js::regexp_replace!({source}, {flags}, {text}, {replacement}, {is_remembered})?"
            )));
        }
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let (method, code) = (
            quote(&member.property.name),
            quote(&self.describe(&it.callee)),
        );
        let code = format!(
            "js::regexp_replace_in!({source}, {flags}, {method}, {}, {replacement}, {is_remembered}, {code})?",
            operands[0].by_ref()
        );
        Some(if call.ty == Type::OptionalString {
            Ex::string(format!("js::known_string(&{code}).clone()"))
        } else {
            Ex::value(code)
        })
    }
}

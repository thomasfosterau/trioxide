//! Calls of global functions and of `test` of regular expressions.

use std::fmt::Write as _;

use oxc_ast::ast::{
    Argument, AssignmentExpression, AssignmentTarget, CallExpression, Expression, NumericLiteral,
};
use oxc_syntax::{operator::UnaryOperator, symbol::SymbolId};

use super::{Ex, Lowerer, quote};
use crate::{
    analysis::{Capture, Type},
    globals::{GlobalFunction, Pattern, Tested},
    held_patterns::HeldPattern,
    structs::replacing::Groups,
};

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
            GlobalFunction::Boolean => true,
            GlobalFunction::String | GlobalFunction::FromCharCode => {
                !matches!(ty, Type::Instance(_))
            }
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
                value.looked_ref()
            }
        };
        let number = |code: String| Ex::number(code).simple();
        Some(match function {
            GlobalFunction::Number if ty == Type::String => {
                number(looking.wrap(&format!("js::string_to_number({})", text())))
            }
            GlobalFunction::Number => number(value.to_number()),
            GlobalFunction::String if ty == Type::String => value,
            GlobalFunction::String if ty == Type::Number => Ex::number_text(&value.code),
            GlobalFunction::String => Ex::string(value.converted("string_of")),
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
            GlobalFunction::IsNan => Ex::boolean(format!("f64::is_nan({})", value.code)).simple(),
            GlobalFunction::IsFinite => {
                Ex::boolean(format!("f64::is_finite({})", value.code)).simple()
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

    /// `Object.prototype.toString.call(value).slice(8, -1)`.
    pub(super) fn object_tag(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let Expression::CallExpression(text) = member.object.without_parentheses() else {
            return None;
        };
        let [
            Argument::NumericLiteral(start),
            Argument::UnaryExpression(end),
        ] = &it.arguments[..]
        else {
            return None;
        };
        let is = |it: &NumericLiteral<'_>, number: f64| it.value.to_bits() == number.to_bits();
        let is_last = end.operator == UnaryOperator::UnaryNegation
            && matches!(&end.argument, Expression::NumericLiteral(it) if is(it, 1.0));
        let is_kind = member.property.name == "slice"
            && !it.optional
            && !member.optional
            && is(start, 8.0)
            && is_last;
        let analysis = &self.module.analysis;
        let function = (is_kind && !analysis.changes.strings)
            .then(|| analysis.built_in(&self.module.scoping, text))
            .flatten()?;
        if function.rust != "object_to_string" {
            return None;
        }
        let value = text.arguments.first()?.as_expression()?;
        let value = self.expression(value).by_ref();
        Some(Ex::string(format!("js::object_tag({value})?")))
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
        if function.rust == "object_is"
            && let [left, right] = &operands[..]
            && [left, right].iter().all(|it| it.ty == Type::Number)
        {
            let (left, right) = (&left.code, &right.code);
            return Some(Ex::boolean(format!("js::same_number({left}, {right})")).simple());
        }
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
            Type::String => text.looked_ref(),
            _ => format!("&{}", text.converted("to_string")),
        };
        let code = match pattern {
            Tested::Stateless(pattern) => {
                let pattern = self.regexp(&pattern.source, &pattern.flags);
                format!("js::regexp_test!({pattern}, {text}, {is_remembered})?")
            }
            Tested::Held(symbol) => {
                let pattern = self.held_pattern(symbol)?;
                format!("{pattern}.test({text}, {is_remembered})")
            }
        };
        Some(Ex::boolean(code).simple())
    }

    /// Code for the `&'static js::Pattern` that a constant holds, if it is such a one.
    pub(super) fn held_pattern(&mut self, symbol: SymbolId) -> Option<String> {
        let pattern = match self.module.analysis.held_patterns.get(&symbol)? {
            HeldPattern::Other => return Some(self.name(Capture::Symbol(symbol))),
            HeldPattern::Literal(pattern) => pattern,
        };
        let name = if let Some(name) = self.held_patterns.get(&symbol) {
            name.clone()
        } else {
            let name = self.item_names.unique("pattern".to_owned());
            let made = self.regexp(&pattern.source, &pattern.flags);
            let _ = write!(
                self.items,
                "\nfn {name}() -> &'static js::Pattern {{ js::pattern!({made}) }}\n"
            );
            self.held_patterns.insert(symbol, name.clone());
            name
        };
        Some(format!("{name}()"))
    }

    /// `pattern.exec(text)` of such a constant, if that makes an array.
    pub(super) fn held_exec(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let analysis = &self.module.analysis;
        let (symbol, text) = analysis.held_exec(&self.module.scoping, it)?;
        let is_remembered = analysis.changes.last_match;
        let text = self.expression(text);
        let text = match text.ty {
            Type::String => text.string_ref(),
            _ => format!("&{}", text.converted("to_string")),
        };
        let pattern = self.held_pattern(symbol)?;
        Some(Ex::value(format!(
            "{pattern}.exec_to_array({text}, {is_remembered})"
        )))
    }

    /// `pattern.lastIndex = value` of such a constant, as an expression that is a Number.
    pub(super) fn held_assignment(&mut self, it: &AssignmentExpression<'a>) -> Option<String> {
        let AssignmentTarget::StaticMemberExpression(member) = &it.left else {
            return None;
        };
        let analysis = &self.module.analysis;
        let symbol = analysis.held_pattern(&self.module.scoping, &member.object)?;
        let value = self.expression(&it.right).to_number();
        let pattern = self.held_pattern(symbol)?;
        Some(format!("{pattern}.set_last_index({value})"))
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

    /// `text.replace(/pattern/, (match, group) => …)` with a closure.
    fn replaced_by_closure(&mut self, it: &CallExpression<'a>) -> Option<String> {
        let analysis = &self.module.analysis;
        let is_remembered = analysis.changes.last_match;
        let (function, pattern) = analysis.replacing(it)?;
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let direct = &analysis.direct[&function.node_id()];
        let returns = direct.returns;
        let groups = Groups::of(pattern);
        let found = self.temporary("found");
        let mut given = Vec::new();
        let mut arguments = Vec::new();
        for (index, symbol) in direct.parameters().iter().enumerate() {
            let is_unused = self.module.scoping.symbol_is_unused(*symbol);
            let after = index.checked_sub(groups.arguments() - 2);
            let (ty, argument) = match (groups.argument(index), after) {
                _ if is_unused => (Type::Any, "js::Value::Undefined".to_owned()),
                (ty @ Type::OptionalString, _) => (ty, format!("{found}.part({index})")),
                (ty @ Type::Number, _) => (ty, format!("{found}.position()")),
                (ty, Some(_)) => (ty, format!("{found}.whole()")),
                (ty, None) => (ty, format!("{found}.text({index})")),
            };
            given.push(ty);
            arguments.push(argument);
        }
        let pattern = Pattern::new(pattern);
        let pattern = self.regexp(&pattern.source, &pattern.flags);
        let text = self.expression(&member.object);
        // The function can assign the variable.
        let text = match text.ty {
            Type::String => text.string_owned(),
            _ => text.converted("to_string"),
        };
        let closure = self.closure(function, &given, &|_| false, None, (returns, false));
        let call = format!("({closure})({})", arguments.join(", "));
        let result = match returns {
            Type::String => call,
            returns => {
                let result = super::expression::returned(returns, "replaced".to_owned());
                let result = result.converted("to_string");
                format!("{{ let replaced = {call}?; Ok({result}) }}")
            }
        };
        Some(format!(
            "js::regexp_replace_with!({pattern}, &{text}, {is_remembered}, |{found}| {result})?"
        ))
    }

    /// `text.replace(/pattern/, replacement)`.
    pub(super) fn pattern_replace(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        if let Some(code) = self.replaced_by_closure(it) {
            return Some(Ex::string(code));
        }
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
        let pattern = self.regexp(&call.pattern.source, &call.pattern.flags);
        let operands = self.operands(&[call.object, call.replacement]);
        let replacement = operands[1].by_ref();
        if call.ty == Type::String {
            let text = operands[0].string_ref();
            return Some(Ex::string(format!(
                "js::regexp_replace!({pattern}, {text}, {replacement}, {is_remembered})?"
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
            "js::regexp_replace_in!({pattern}, {method}, {}, {replacement}, {is_remembered}, {code})?",
            operands[0].by_ref()
        );
        Some(if call.ty == Type::OptionalString {
            Ex::string(format!("js::known_string(&{code}).clone()"))
        } else {
            Ex::value(code)
        })
    }
}

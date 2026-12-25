//! Strings whose type is known, which are `js::JsString`s.

use oxc_ast::ast::{
    CallExpression, ComputedMemberExpression, Expression, StaticMemberExpression, TemplateLiteral,
};

use super::{Ex, Integer, Kind, Lowerer, expression::returned, quote};
use crate::analysis::Type;

impl Ex {
    /// A `js::JsString` that nothing else owns.
    pub(super) fn string(code: impl Into<String>) -> Self {
        Self {
            ty: Type::String,
            ..Self::value(code)
        }
    }

    /// The concatenation of code for `js::Part`s, evaluated in order.
    pub(super) fn concatenation(parts: Vec<String>) -> Self {
        let code = format!("js::concat(&[{}])?", parts.join(", "));
        Self {
            parts: Some(parts),
            ..Self::string(code)
        }
    }

    /// A String as a `&js::JsString`.
    pub(super) fn string_ref(&self) -> String {
        match self.kind {
            Kind::Reference => self.code.clone(),
            _ => format!("&{}", self.operand()),
        }
    }

    /// A String as an owned `js::JsString`.
    pub(super) fn string_owned(&self) -> String {
        match self.kind {
            Kind::Owned => self.code.clone(),
            _ => format!("{}.clone()", self.operand()),
        }
    }

    /// What a reference refers to, or a value as it is, for comparisons.
    pub(super) fn string_place(&self) -> String {
        match self.kind {
            Kind::Reference => format!("*{}", self.operand()),
            _ => self.operand(),
        }
    }

    /// The `js::Part`s that this adds to a String. `convert` is what converts a value that
    /// isn't primitive.
    fn string_parts(&self, convert: &str) -> Vec<String> {
        if let Some(parts) = &self.parts {
            return parts.clone();
        }
        if let Some(text) = &self.text {
            return vec![format!("js::Part::ascii({text})")];
        }
        vec![match self.ty {
            Type::String => format!("js::Part::text({})", self.string_ref()),
            Type::Number => format!("js::Part::number({})", self.code),
            Type::Boolean => format!("js::Part::boolean({})", self.code),
            Type::OptionalString => format!("js::Part::optional({})", self.string_ref()),
            _ => format!("js::Part::text(&js::{convert}({})?)", self.by_ref()),
        }]
    }
}

impl<'a> Lowerer<'_, 'a> {
    /// `left + right`, where one is a String.
    pub(super) fn added(&self, left: &Ex, right: &Ex) -> Ex {
        let is_primitive = !matches!(left.ty.defined(), Type::Any | Type::Unknown);
        // Both are evaluated before the left one is converted.
        if !is_primitive && !right.is_pure && !matches!(right.kind, Kind::Variable(_)) {
            let (x, y) = (self.temporary("left"), self.temporary("right"));
            let bound = Ex {
                ty: right.ty,
                kind: Kind::Variable(None),
                ..Ex::value(y.clone())
            };
            return Ex::string(format!(
                "{{ let {x} = {}; let {y} = {}; js::concat(&[js::Part::text(&js::to_text(&{x})?), {}])? }}",
                left.owned(),
                right.represented_as(right.ty),
                bound.string_parts("to_text").join(", ")
            ));
        }
        let mut parts = left.string_parts("to_text");
        parts.extend(right.string_parts("to_text"));
        Ex::concatenation(parts)
    }

    /// A template without a tag, which has expressions.
    pub(super) fn template_parts(&mut self, it: &TemplateLiteral<'a>) -> Ex {
        let mut parts = Vec::new();
        for (index, quasi) in it.quasis.iter().enumerate() {
            if let Some(cooked) = quasi.value.cooked
                && !cooked.is_empty()
            {
                parts.push(match cooked.as_str() {
                    Some(text) if text.is_ascii() => format!("js::Part::ascii({})", quote(text)),
                    Some(text) => format!("js::Part::text(&js::text!({}))", quote(text)),
                    None => format!("js::Part::text(&{})", super::units(cooked)),
                });
            }
            if let Some(expression) = it.expressions.get(index) {
                let mut value = self.expression(expression);
                let later: Vec<&Expression<'a>> = it.expressions.iter().skip(index + 1).collect();
                self.keep(&mut value, &later);
                parts.extend(value.string_parts("to_string"));
            }
        }
        Ex::concatenation(parts)
    }

    /// `text[index]`, for a String and a Number.
    pub(super) fn string_element(&mut self, it: &ComputedMemberExpression<'a>) -> Option<Ex> {
        let is_known = !it.optional
            && self.type_of(&it.object) == Type::String
            && self.type_of(&it.expression) == Type::Number;
        if !is_known {
            return None;
        }
        let operands = self.operands(&[&it.object, &it.expression]);
        let (text, index) = (operands[0].operand(), operands[1].to_number());
        Some(returned(
            Type::OptionalString,
            format!("{text}.element({index})"),
        ))
    }

    /// `text.length`, of a String or one that may be `undefined`.
    pub(super) fn string_length(&mut self, it: &StaticMemberExpression<'a>) -> Option<Ex> {
        if it.property.name != "length" || it.optional {
            return None;
        }
        let check = match self.type_of(&it.object) {
            Type::String => "",
            Type::OptionalString => ".reading(\"length\")?",
            _ => return None,
        };
        let text = self.expression(&it.object).operand();
        let length = format!("{text}{check}.length()");
        Some(Ex::integer(Integer::Unsigned(length)))
    }

    /// A call of a method of a String that nothing can have changed.
    pub(super) fn string_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let analysis = &self.module.analysis;
        let (object, method) = analysis.string_call(&self.module.scoping, it)?;
        let is_optional = self.type_of(object) == Type::OptionalString;
        if !is_optional && self.type_of(object) != Type::String {
            return None;
        }
        let expressions: Option<Vec<_>> =
            it.arguments.iter().map(|it| it.as_expression()).collect();
        let expressions = expressions?;
        let types: Vec<Type> = expressions.iter().map(|it| self.type_of(it)).collect();
        if !method.accepts(&types) {
            return None;
        }
        let mut all = vec![object];
        all.extend(&expressions);
        let operands = self.operands(&all);
        let count = method.required.len() + method.optional.len();
        let arguments: Vec<String> = (0..count)
            .map(|index| {
                let Some(value) = operands.get(index + 1) else {
                    return "::std::option::Option::None".to_owned();
                };
                let code = match value.ty {
                    Type::String => value.string_ref(),
                    _ => value.to_number(),
                };
                if index < method.required.len() {
                    code
                } else {
                    format!("::std::option::Option::Some({code})")
                }
            })
            .collect();
        let check = if method.throws { "?" } else { "" };
        let text = if is_optional {
            let name = match &it.callee {
                Expression::StaticMemberExpression(member) => member.property.name.as_str(),
                _ => return None,
            };
            format!("{}.reading({})?", operands[0].operand(), quote(name))
        } else {
            operands[0].operand()
        };
        let code = format!("{text}.{}({}){check}", method.rust, arguments.join(", "));
        Some(returned(method.returns(&types), code))
    }
}

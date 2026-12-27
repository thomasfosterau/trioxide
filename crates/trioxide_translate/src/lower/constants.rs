//! Long array literals of constants, as JSON.
//!
//! As code each element is a few calls, and rustc takes minutes and gigabytes for tens of
//! thousands of them. The runtime's parser takes milliseconds.

use std::fmt::Write as _;

use oxc_ast::ast::{ArrayExpression, ArrayExpressionElement, Expression, UnaryOperator};
use oxc_str::JSStr;

use super::{Lowerer, quote};

/// How many elements a literal has at least.
const LONG: usize = 1024;

/// Whether this is such a literal of arrays, like a table. Those have to be ordinary arrays then,
/// which the parser can make.
pub fn is_long_table(it: &ArrayExpression<'_>) -> bool {
    fn is_constant(it: &Expression<'_>) -> bool {
        match it.without_parentheses() {
            Expression::NullLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::StringLiteral(_) => true,
            Expression::UnaryExpression(it) => {
                it.operator == UnaryOperator::UnaryNegation
                    && matches!(it.argument, Expression::NumericLiteral(_))
            }
            Expression::ArrayExpression(it) => are_constant(it),
            _ => false,
        }
    }
    fn are_constant(it: &ArrayExpression<'_>) -> bool {
        let mut elements = it.elements.iter();
        elements.all(|it| it.as_expression().is_some_and(is_constant))
    }
    let mut elements = it.elements.iter();
    it.elements.len() >= LONG
        && elements.any(|it| matches!(it, ArrayExpressionElement::ArrayExpression(_)))
        && are_constant(it)
}

impl<'a> Lowerer<'_, 'a> {
    /// A `Vec` of a literal's elements, if it is long and has only constants.
    pub(super) fn constants(&self, it: &ArrayExpression<'a>) -> Option<String> {
        if it.elements.len() < LONG {
            return None;
        }
        let mut json = String::new();
        self.write_array(it, &mut json)?;
        Some(format!("js::constants({})", quote(&json)))
    }

    fn write_array(&self, it: &ArrayExpression<'a>, out: &mut String) -> Option<()> {
        out.push('[');
        for (index, element) in it.elements.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            self.write_constant(element.as_expression()?, out)?;
        }
        out.push(']');
        Some(())
    }

    fn write_constant(&self, it: &Expression<'a>, out: &mut String) -> Option<()> {
        let mut write_number = |value: f64| write!(out, "{value}").ok();
        match it.without_parentheses() {
            Expression::NullLiteral(_) => out.push_str("null"),
            Expression::BooleanLiteral(it) => out.push_str(if it.value { "true" } else { "false" }),
            Expression::NumericLiteral(it) if it.value.is_finite() => write_number(it.value)?,
            Expression::UnaryExpression(it) if it.operator == UnaryOperator::UnaryNegation => {
                match &it.argument {
                    Expression::NumericLiteral(it) if it.value.is_finite() => {
                        write_number(-it.value)?;
                    }
                    _ => return None,
                }
            }
            Expression::StringLiteral(it) => write_text(it.value, out)?,
            // Others have a type of their own.
            Expression::ArrayExpression(it) if !self.is_struct(it) => self.write_array(it, out)?,
            _ => return None,
        }
        Some(())
    }

    fn is_struct(&self, it: &ArrayExpression<'a>) -> bool {
        let types = &self.module.analysis.structs.types;
        types.contains_key(&it.node_id.get())
            || it.elements.iter().any(ArrayExpressionElement::is_elision)
    }
}

fn write_text(text: JSStr<'_>, out: &mut String) -> Option<()> {
    out.push('"');
    for unit in text.encode_utf16() {
        match char::from_u32(unit.into()) {
            Some(it @ (' ' | '!' | '#'..='[' | ']'..='~')) => out.push(it),
            _ => write!(out, "\\u{unit:04x}").ok()?,
        }
    }
    out.push('"');
    Some(())
}

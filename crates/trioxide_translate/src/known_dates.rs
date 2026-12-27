//! What a program does with values that its types say are `Date`s, which the runtime's `js::Date`
//! has Rust methods for.

use oxc_ast::ast::{CallExpression, Expression, NewExpression};
use oxc_semantic::Scoping;
use trioxide_types::BuiltInClass;

use crate::{
    analysis::{Analysis, Type},
    globals::is_unresolved,
};

/// A call of a method of a `Date`, without arguments.
#[derive(Debug, Clone, Copy)]
pub struct DateCall<'e, 'a> {
    pub date: &'e Expression<'a>,
    /// The method of `js::Date`.
    pub method: &'static str,
    pub returns: Type,
}

/// `js::Date`'s method for one of `Date`'s, and what that returns.
fn method(name: &str) -> Option<(&'static str, Type)> {
    let method = match name {
        "getDate" => "get_date",
        "getDay" => "get_day",
        "getFullYear" => "get_full_year",
        "getHours" => "get_hours",
        "getMilliseconds" => "get_milliseconds",
        "getMinutes" => "get_minutes",
        "getMonth" => "get_month",
        "getSeconds" => "get_seconds",
        "getTime" => "get_time",
        "getTimezoneOffset" => "get_timezone_offset",
        "getUTCDate" => "get_utc_date",
        "getUTCDay" => "get_utc_day",
        "getUTCFullYear" => "get_utc_full_year",
        "getUTCHours" => "get_utc_hours",
        "getUTCMilliseconds" => "get_utc_milliseconds",
        "getUTCMinutes" => "get_utc_minutes",
        "getUTCMonth" => "get_utc_month",
        "getUTCSeconds" => "get_utc_seconds",
        "valueOf" => "value_of",
        "toISOString" => return Some(("to_iso_string", Type::String)),
        _ => return None,
    };
    Some((method, Type::Number))
}

/// Whether this makes a `Date`, unless something replaced the global variable.
pub fn is_new_date(scoping: &Scoping, it: &NewExpression<'_>) -> bool {
    matches!(&it.callee, Expression::Identifier(id)
        if id.name == "Date" && is_unresolved(scoping, id))
}

impl Analysis {
    /// The call of a `Date`'s method that this is. While types are inferred, that is also one of a
    /// value that nothing is known about yet.
    pub fn date_call<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<DateCall<'e, 'a>> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        if it.optional || member.optional || !it.arguments.is_empty() {
            return None;
        }
        let (method, returns) = method(&member.property.name)?;
        let returns = match self.type_of(scoping, &member.object) {
            Type::BuiltIn(BuiltInClass::Date) => returns,
            Type::Unknown => Type::Unknown,
            _ => return None,
        };
        Some(DateCall {
            date: &member.object,
            method,
            returns,
        })
    }
}

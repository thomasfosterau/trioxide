//! `Date`s, through the runtime's `js::Date`.

use oxc_ast::ast::{CallExpression, NewExpression};

use trioxide_types::BuiltInClass;

use super::{Ex, Lowerer, quote};
use crate::{analysis::Type, globals::new_built_in};

impl<'a> Lowerer<'_, 'a> {
    /// `date.getTime()` and the like.
    pub(super) fn date_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let call = self.module.analysis.date_call(&self.module.scoping, it)?;
        if call.returns == Type::Unknown {
            return None;
        }
        let source = quote(&self.describe(&it.callee));
        let date = self.expression(call.date);
        let date = match date.ty {
            Type::BuiltIn(_) => date.own_ref(),
            _ => date.by_ref(),
        };
        let code = format!("js::Date::of({date}).{}({source})?", call.method);
        Some(match call.returns {
            Type::String => Ex::string(code),
            _ => Ex::number(code),
        })
    }

    /// `new Date(time)` with a Number.
    pub(super) fn new_date(&mut self, it: &NewExpression<'a>) -> Option<Ex> {
        let [time] = &it.arguments[..] else {
            return None;
        };
        let time = time.as_expression()?;
        if new_built_in(&self.module.scoping, it) != Some(BuiltInClass::Date)
            || self.type_of(time) != Type::Number
        {
            return None;
        }
        let mut constructor = self.expression(&it.callee);
        self.keep(&mut constructor, &[time]);
        let constructor = constructor.by_ref();
        let time = self.expression(time).to_number();
        Some(Ex::of(
            Type::BuiltIn(BuiltInClass::Date),
            format!("js::OwnDate::create({constructor}, {time})?"),
        ))
    }
}

//! The functions that programs pass to the methods of lists. They become Rust closures, whose
//! code uses the variables around them like any other code there.

use std::fmt::Write as _;

use oxc_ast::ast::{ArrowFunctionBody, CallExpression, Expression, Statement};

use super::{
    Body, Ex, Kind, Lender, Lowerer,
    expression::returned,
    structs::{lent, method_receiver, stored_element},
};
use crate::{
    analysis::Type,
    structs::{Callback, InstanceType, ListMethod, Results},
};

impl<'a> Lowerer<'_, 'a> {
    /// A call of a list's method that calls a closure. `object` is the list, of type `ty`.
    pub(super) fn callback_call(
        &mut self,
        it: &CallExpression<'a>,
        object: &Ex,
        ty: InstanceType,
        element: Type,
    ) -> Option<Ex> {
        let Callback {
            method,
            function,
            initial,
        } = Callback::of(it)?;
        let direct = self.module.analysis.direct.get(&function.node_id())?;
        let stored = stored_element(element);
        let mapped = self.module.analysis.structs.types.get(&it.node_id.get());
        let mapped = mapped.copied().filter(|_| method == ListMethod::Map);
        let returns = match method {
            ListMethod::Map => match mapped {
                Some(list) => stored_element(self.element_type(list)?),
                None => Type::Any,
            },
            ListMethod::Reduce => direct.returns,
            ListMethod::Sort => Type::Number,
            ListMethod::ForEach => Type::Any,
            _ => Type::Boolean,
        };
        let given = match method {
            ListMethod::Sort => vec![stored, stored],
            ListMethod::Reduce => vec![returns, stored, Type::Number],
            _ => vec![stored, Type::Number],
        };

        // Those of `sort` are of a copy.
        let is_lent =
            !stored.is_copied() && self.module.analysis.unchanged.contains(&it.node_id.get());
        let is_lent_at = |index: usize| match method {
            ListMethod::Sort => true,
            ListMethod::Reduce => is_lent && index == 1,
            _ => is_lent && index == 0,
        };

        // The closure can change what the list is read from.
        let mut code = String::from("{ ");
        let list = if matches!(object.kind, Kind::Variable(_)) || self.is_lasting(object) {
            object.clone()
        } else {
            let name = self.temporary("list");
            let _ = write!(code, "let {name} = {};", object.owned());
            Ex {
                ty: object.ty,
                kind: Kind::Variable(None),
                ..Ex::value(name)
            }
            .simple()
        };
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let mut list = method_receiver(&list, &member.property.name);
        if is_lent && method != ListMethod::Sort {
            list.push_str(".lent()");
        }
        let initial = initial.map(|initial| {
            let value = self.expression(initial).represented_as(returns);
            let name = self.temporary("initial");
            let _ = write!(code, "let {name} = {value};");
            name
        });
        let closure = self.closure(function, &given, &is_lent_at, returns);
        let list_type = InstanceType {
            is_nullable: false,
            ..ty
        };
        let call = match method {
            ListMethod::ForEach => {
                let _ = write!(code, "{list}.for_each({closure})?; js::Value::Undefined }}");
                return Some(Ex::value(code));
            }
            ListMethod::Some => format!("some({closure})"),
            ListMethod::Every => format!("every({closure})"),
            ListMethod::Find => format!("find({closure})"),
            ListMethod::FindIndex => format!("find_index({closure})"),
            ListMethod::Map if let Some(mapped) = mapped => {
                let name = self.type_name(mapped.of);
                format!("map::<{name}>({closure})")
            }
            ListMethod::Map => format!("map_to_values({closure})"),
            ListMethod::Filter => format!("filter({closure})"),
            ListMethod::Sort => format!("sort({closure})"),
            _ => {
                if let Some(initial) = initial {
                    format!("reduce({initial}, {closure})")
                } else {
                    let first = if is_lent {
                        lent(stored, "first".to_owned())
                    } else {
                        returned(stored, "first".to_owned())
                    };
                    let first = first.represented_as(returns);
                    format!("reduce_all(|first| {first}, {closure})")
                }
            }
        };
        let ty = match method {
            ListMethod::Some | ListMethod::Every => Type::Boolean,
            ListMethod::Find => stored,
            ListMethod::FindIndex => Type::Number,
            ListMethod::Map => mapped.map_or(Type::Any, Type::Instance),
            ListMethod::Reduce => returns,
            _ => Type::Instance(list_type),
        };
        let _ = write!(code, "{list}.{call}? }}");
        Some(returned(ty, code))
    }

    /// A Rust closure that takes parameters of the types `given`, of which some are references to
    /// where the values are stored.
    pub(super) fn closure(
        &mut self,
        function: &Expression<'a>,
        given: &[Type],
        is_lent: &dyn Fn(usize) -> bool,
        returns: Type,
    ) -> String {
        let direct = &self.module.analysis.direct[&function.node_id()];
        let results = direct.results();
        let body = Body {
            returns,
            results,
            // An arrow function has the `this` of the code around it.
            receiver: matches!(function, Expression::ArrowFunctionExpression(_))
                .then_some(self.body.receiver)
                .flatten(),
            ..Body::PLAIN
        };
        let body = std::mem::replace(&mut self.body, body);
        let jumps = std::mem::take(&mut self.jumps);
        let mut out = String::new();
        let mut signature = Vec::new();
        for (index, ty) in given.iter().enumerate() {
            let symbol = direct.parameters().get(index).copied();
            let symbol = symbol.filter(|it| !self.module.scoping.symbol_is_unused(*it));
            let mut representation = self.representation(*ty);
            if is_lent(index) {
                representation.insert(0, '&');
            }
            let Some(symbol) = symbol else {
                signature.push(format!("_: {representation}"));
                continue;
            };
            let name = self.temporary(&format!("argument_{index}"));
            signature.push(format!("{name}: {representation}"));
            let value = match ty {
                ty if !is_lent(index) => returned(*ty, name),
                ty if ty.is_copied() => returned(*ty, format!("(*{name})")),
                ty => Ex {
                    borrows: Some(Lender::Scope),
                    ..lent(*ty, name)
                },
            };
            self.declare_early(symbol, &mut out);
            self.declare(symbol, &value.simple(), &mut out);
        }
        match function {
            Expression::ArrowFunctionExpression(it) => match &it.body {
                ArrowFunctionBody::FunctionBody(body) => {
                    self.closure_body(&body.statements, &mut out);
                }
                body => {
                    let value = self.result(body.to_expression(), &mut out);
                    let _ = write!(out, "Ok({value})");
                }
            },
            Expression::FunctionExpression(it) => {
                if let Some(body) = &it.body {
                    self.closure_body(&body.statements, &mut out);
                }
            }
            _ => {}
        }
        self.body = body;
        self.jumps = jumps;
        let returns = self.representation(returns);
        let signature = signature.join(", ");
        format!("|{signature}| -> js::Completion<{returns}> {{ {out} }}")
    }

    fn closure_body(&mut self, statements: &[Statement<'a>], out: &mut String) {
        self.hoist_block(statements, out, None);
        self.scoped_statements(statements, out);
        if !Self::is_left(statements) {
            let value = Ex::undefined().represented_as(self.body.returns);
            let _ = write!(out, "Ok({value})");
        }
    }

    /// Code for what a function returns, in the representation it is returned in.
    pub(super) fn result(&mut self, value: &Expression<'a>, out: &mut String) -> String {
        match self.body.results {
            Results::Nothing => {
                self.discard(value, out);
                "js::Value::Undefined".to_owned()
            }
            Results::Condition if !self.is_in_boundary() => self.condition(value),
            _ => {
                let consumed = self.consumed.len();
                if !self.is_in_boundary() && !self.body.suspends() {
                    self.consume(value);
                }
                let value = self.expression(value);
                self.consumed.truncate(consumed);
                if !self.is_in_boundary() {
                    value.represented_as(self.body.returns)
                } else if self.keeps_result() {
                    let value = value.represented_as(self.body.returns);
                    let _ = write!(out, "returned = Some({value});");
                    "js::Value::Undefined".to_owned()
                } else {
                    value.owned()
                }
            }
        }
    }
}

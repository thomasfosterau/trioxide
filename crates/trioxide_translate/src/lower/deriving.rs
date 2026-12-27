//! Calls of `then`, `catch` and `finally` of promises that need no objects.

use oxc_ast::ast::{CallExpression, Expression};

use super::{
    Ex, Lowerer, awaits::nullish_instance, closures::passed_as, expression::returned,
    structs::receiver,
};
use crate::{
    analysis::Type,
    structs::{
        Derives, Deriving, Handler, InstanceType, StructId, parameter_field, returns_promise,
    },
};

impl<'a> Lowerer<'_, 'a> {
    /// The promise that such a call returns.
    pub(super) fn derived_promise(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let derived = *self
            .module
            .analysis
            .structs
            .derived
            .get(&it.node_id.get())?;
        let parts = Derives::of(it)?;
        let functions = [
            (parts.on_fulfilled, derived.on_fulfilled),
            (parts.on_rejected, derived.on_rejected),
        ];
        let functions: Vec<(&Expression<'a>, Handler<StructId>)> = functions
            .into_iter()
            .filter_map(|(it, of)| Some((it?, of?)))
            .collect();
        let expressions: Vec<_> = functions.iter().map(|it| it.0).collect();
        let mut promise = self.expression(parts.promise);
        if matches!(promise.ty, Type::Instance(ty) if ty.is_nullable) {
            let name = match parts.method {
                Deriving::Then => "then",
                Deriving::Catch => "catch",
                Deriving::Finally => "finally",
            };
            let code = format!("{}.clone()", receiver(&promise, name));
            promise = Ex::instance(
                code,
                InstanceType {
                    of: derived.from,
                    is_nullable: false,
                },
            );
        }
        self.keep(&mut promise, &expressions);
        let values = self.operands(&expressions);
        let values = values.iter().zip(&functions);
        let mut types = Vec::new();
        let mut reports = Vec::new();
        let values = values.enumerate().map(|(index, (it, (_, handler)))| {
            let (ty, value) = match handler {
                Handler::Known(of) => {
                    let ty = self.type_name(*of);
                    if let Some(value) = made_struct(it) {
                        // Nothing else gets this one, so it needs no place of its own.
                        reports.push(format!("js::Cyclic::trace(&functions.{index}, links);"));
                        types.push(ty);
                        return value;
                    }
                    (format!("js::Instance<{ty}>"), it.owned())
                }
                Handler::Any => ("js::Value".to_owned(), it.clone().handed().owned()),
            };
            reports.push(format!("(js::reports!({ty}))(&functions.{index}, links);"));
            types.push(ty);
            value
        });
        let values: Vec<String> = values.collect();

        let to = self.promised_type(derived.to);
        let from = self.promised_type(derived.from);
        let pass = Self::passing_on(from, to);
        let value = if from == Type::Any {
            Ex::value("value".to_owned())
        } else {
            returned(from, "from.shared_result()".to_owned())
        };
        let reason = Ex::value("throw.into_value()".to_owned());
        let fulfilled = derived.on_fulfilled;
        let run = match (parts.method, fulfilled, derived.on_rejected) {
            (Deriving::Then, Some(first), None) => {
                let first = self.handled_by(first, 0, &value, to, &pass);
                format!("let value = outcome?; {first}")
            }
            (Deriving::Then, Some(first), Some(second)) => {
                let first = self.handled_by(first, 0, &value, to, &pass);
                let second = self.handled_by(second, 1, &reason, to, "Err(throw)");
                format!(
                    "match outcome {{ Ok(value) => {{ {first} }} Err(throw) => {{ {second} }} }}"
                )
            }
            (Deriving::Catch, _, Some(only)) => {
                let only = self.handled_by(only, 0, &reason, to, "Err(throw)");
                format!("match outcome {{ Ok(value) => {{ {pass} }} Err(throw) => {{ {only} }} }}")
            }
            (Deriving::Finally, Some(Handler::Known(only)), _) => {
                let call = self.outcome_call(only, 0, &Ex::undefined());
                match self.promise_from(only, &call) {
                    Some((task, _)) => format!(
                        "js::Promised::adopt_after(to, &{task}, from.share(), outcome, |from, to, value| {{ {pass} }});"
                    ),
                    None => format!(
                        "let _ = {call}; js::Promised::adopt(to, from.share(), |from, to, value| {{ {pass} }});"
                    ),
                }
            }
            _ => return None,
        };
        let run = if run.ends_with(';') {
            format!("{run} Ok(())")
        } else {
            run
        };
        let to_reports = match self.reports(to) {
            Some(it) => format!("::std::option::Option::Some({it})"),
            None => "::std::option::Option::None".to_owned(),
        };
        let tuple = |parts: &[String]| format!("({},)", parts.join(", "));
        let code = format!(
            "js::Task::of_promise({}).derive::<{}, {}>({to_reports}, ({}, |functions, links| {{ {} }}),
                |functions, from, to, outcome| {{ {run} }})",
            promise.owned(),
            self.representation(to),
            tuple(&types),
            tuple(&values),
            reports.join(" "),
        );
        Some(Ex::instance(
            code,
            InstanceType {
                of: derived.to,
                is_nullable: false,
            },
        ))
    }

    /// The call of one of the functions, which has the kind `of`.
    fn outcome_call(&self, of: StructId, index: usize, given: &Ex) -> String {
        let fields = &self.structure(of).0.fields;
        let mut passed = vec![self.code_of(of, &format!("functions.{index}"))];
        let undefined = Ex::undefined();
        for (index, field) in fields[parameter_field(0)..].iter().enumerate() {
            let given = if index == 0 { given } else { &undefined };
            passed.push(passed_as(given, field.ty));
        }
        if self.gives_called(of) {
            passed.push("None".to_owned());
        }
        format!("{})?", passed.join(", "))
    }

    /// If such a call gives a promise that needs no object, that as a `js::Task`, and the type of
    /// what it is for.
    fn promise_from(&self, of: StructId, call: &str) -> Option<(String, Type)> {
        if self.structure(of).0.settles {
            let ty = self.settled_type(of);
            return Some((format!("{call}.into_task()?{}", self.tracing(ty)), ty));
        }
        let promise = returns_promise(&self.module.analysis.structs.all, of)?;
        Some((
            format!("js::Task::of_promise({call})"),
            self.promised_type(promise.of),
        ))
    }

    /// Code that settles the promise `to` with what one of the functions returns, or does what
    /// `otherwise` says if that is none.
    fn handled_by(
        &self,
        handler: Handler<StructId>,
        index: usize,
        given: &Ex,
        to: Type,
        otherwise: &str,
    ) -> String {
        match handler {
            Handler::Known(of) => self.settled_by(of, index, given, to),
            Handler::Any => format!(
                "if js::is_callable(&functions.{index}) {{
                    let given = {};
                    to.resolve_any(js::call(&functions.{index}, &js::Value::Undefined, &[given])?);
                    Ok(())
                }} else {{ {otherwise} }}",
                given.clone().handed().owned()
            ),
        }
    }

    /// The same for a function of a kind.
    fn settled_by(&self, of: StructId, index: usize, given: &Ex, to: Type) -> String {
        let call = self.outcome_call(of, index, given);
        let promise = returns_promise(&self.module.analysis.structs.all, of);
        if promise.is_some_and(|it| it.is_nullable) && !self.structure(of).0.settles {
            let nullish = match to {
                Type::Instance(ty) => format!("to.resolve({})", nullish_instance(ty, "returned")),
                _ => "to.resolve_any(returned.nullish())".to_owned(),
            };
            let start = format!(
                "let returned = {call}; if returned.is_nullish() {{ {nullish}; return Ok(()); }} "
            );
            let from = promise.map_or(Type::Any, |it| self.promised_type(it.of));
            let pass = Self::passing_on(from, to);
            return format!(
                "{start}js::Promised::adopt(to, js::Task::of_promise(returned.known()), |from, to, value| {{ {pass} }}); Ok(())"
            );
        }
        if let Some((task, from)) = self.promise_from(of, &call) {
            let pass = Self::passing_on(from, to);
            return format!(
                "js::Promised::adopt(to, {task}, |from, to, value| {{ {pass} }}); Ok(())"
            );
        }
        let value = self.seen_from(of, call);
        format!("{}; Ok(())", resolved(&value, to))
    }

    /// Code that settles the promise `to` with what the settled promise `from` is for. That is
    /// `value` if it can be anything.
    fn passing_on(from: Type, to: Type) -> String {
        let (start, value) = if from == Type::Any {
            ("", Ex::value("value".to_owned()))
        } else {
            (
                "let _ = value; ",
                returned(from, "from.shared_result()".to_owned()),
            )
        };
        format!("{start}{}; Ok(())", resolved(&value, to))
    }
}

/// The struct of a function without a pointer to its code, if `function` makes an instance of that.
fn made_struct(function: &Ex) -> Option<String> {
    let made = function.code.strip_prefix("js::Instance::new(")?;
    let made = made.strip_suffix(')').filter(|it| it.ends_with('}'))?;
    (!made.contains("js::Captures::new(")).then(|| made.to_owned())
}

fn resolved(value: &Ex, to: Type) -> String {
    if to == Type::Any {
        format!("to.resolve_any({})", value.clone().handed().owned())
    } else {
        format!("to.resolve({})", value.represented_as(to))
    }
}

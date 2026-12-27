//! The functions that programs pass to the methods of lists. They become Rust closures, whose
//! code uses the variables around them like any other code there.

use std::fmt::Write as _;

use oxc_ast::ast::{ArrowFunctionBody, CallExpression, Expression, NewExpression, Statement};
use oxc_syntax::symbol::SymbolId;

use super::{
    Body, Ex, Kind, Lender, Lowerer,
    expression::returned,
    quote,
    structs::{lent, method_receiver, stored_element},
    writers::{MISSING, is_text, written},
};
use crate::{
    analysis::Type,
    structs::{
        Callback, InstanceType, ListMethod, Results, Settler, StructId, executor, parameter_field,
    },
};

impl<'a> Lowerer<'_, 'a> {
    /// A call of a list's method that calls a closure. `object` is the list, of type `ty`, or the
    /// parts that it would have (`is_parts`).
    pub(super) fn callback_call(
        &mut self,
        it: &CallExpression<'a>,
        object: &Ex,
        ty: InstanceType,
        element: Type,
        is_parts: bool,
    ) -> Option<Ex> {
        let Callback {
            method,
            function,
            initial,
        } = Callback::of(it).or_else(|| Callback::given(it))?;
        let given_function = self.module.analysis.given_function(it).map(|it| it.1);
        let result = match given_function {
            Some(kind) if method.is_reduction() => {
                self.structure(kind.of).0.fields[parameter_field(0)].ty
            }
            Some(_) => Type::Any,
            None => {
                self.module
                    .analysis
                    .direct
                    .get(&function.node_id())?
                    .returns
            }
        };
        let joined = self
            .joined
            .take_if(|(map, _)| *map == it.node_id.get())
            .map(|(_, separator)| separator);
        let stored = stored_element(element);
        let mapped = self.module.analysis.structs.types.get(&it.node_id.get());
        let maps = matches!(method, ListMethod::Map | ListMethod::FlatMap);
        let mapped = mapped.copied().filter(|_| maps);
        let returns = match method {
            ListMethod::Map => match mapped {
                Some(list) => stored_element(self.element_type(list)?),
                None => Type::Any,
            },
            ListMethod::FlatMap => mapped.map_or(Type::Any, Type::Instance),
            method if method.is_reduction() => result,
            method if method.is_sort() => Type::Number,
            ListMethod::ForEach => Type::Any,
            _ => Type::Boolean,
        };
        let given = match method {
            method if method.is_sort() => vec![stored, stored],
            method if method.is_reduction() => vec![returns, stored, Type::Number],
            _ => vec![stored, Type::Number],
        };

        // Those of `sort` are of a copy.
        let is_lent = !is_parts
            && !stored.is_copied()
            && self.module.analysis.unchanged.contains(&it.node_id.get());
        let is_lent_at = |index: usize| match method {
            method if method.is_sort() => true,
            method if method.is_reduction() => is_lent && index == 1,
            _ => is_lent && index == 0,
        };

        // The closure can change what the list is read from.
        let mut code = String::from("{ ");
        let list =
            if is_parts || matches!(object.kind, Kind::Variable(_)) || self.is_lasting(object) {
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
        let receiver = method_receiver(&list, &member.property.name);
        let whole = InstanceType {
            is_nullable: false,
            ..ty
        };
        let whole = Ex::instance(format!("{receiver}.clone()"), whole);
        let mut list = if is_parts {
            object.code.clone()
        } else {
            receiver
        };
        if method == ListMethod::ToSorted {
            list.push_str(".without_holes()");
        } else if is_lent && !method.is_sort() {
            list.push_str(".lent()");
        }
        let called = given_function.map(|kind| {
            let value = self.expression(function);
            let name = self.temporary("function");
            let _ = write!(code, "let {name} = {};", value.owned());
            if matches!(value.ty, Type::Instance(ty) if ty.is_nullable) {
                let source = quote(&self.describe(function));
                let _ = write!(code, "let {name} = {name}.callable({source})?;");
            }
            (kind, name)
        });
        let initial = initial.map(|initial| {
            let value = self.expression(initial).represented_as(returns);
            let name = self.temporary("initial");
            let _ = write!(code, "let {name} = {value};");
            name
        });
        let joins = method == ListMethod::Map && self.module.analysis.gives_tasks(function);
        let separator = joined.filter(|_| mapped.is_some() && !joins);
        let closure = match called {
            _ if joins => {
                let is_async = self.module.analysis.direct[&function.node_id()].is_async();
                let (closure, ty) = if is_async {
                    self.async_closure(function, &given, &is_lent_at, &whole, &mut code)?
                } else {
                    self.task_closure(function, &given, &is_lent_at, &whole)
                };
                let _ = write!(code, "{list}.map_to_tasks({closure})? }}");
                return Some(Ex {
                    ty,
                    ..Ex::value(code)
                });
            }
            Some((kind, name)) => {
                let results = method.callback()?.1;
                let returns = (results, returns);
                let called =
                    self.closure_of_kind(&name, kind, &given, &is_lent_at, &whole, returns);
                match separator {
                    Some(_) => format!(
                        "|element, index, joined_text| joined_text.add(&({called})(element, index)?)"
                    ),
                    None => called,
                }
            }
            None => {
                let returns = (returns, separator.is_some());
                self.closure(function, &given, &is_lent_at, Some(&whole), returns)
            }
        };
        let list_type = InstanceType {
            is_nullable: false,
            ..ty
        };
        let call = match method {
            ListMethod::ForEach => {
                let method = if is_parts {
                    "for_each_part"
                } else {
                    "for_each"
                };
                let _ = write!(code, "{list}.{method}({closure})?; js::Value::Undefined }}");
                return Some(Ex::value(code));
            }
            ListMethod::Some => format!("some({closure})"),
            ListMethod::Every => format!("every({closure})"),
            ListMethod::Find => format!("find({closure})"),
            ListMethod::FindIndex => format!("find_index({closure})"),
            ListMethod::FindLast => format!("find_last({closure})"),
            ListMethod::FindLastIndex => format!("find_last_index({closure})"),
            ListMethod::FlatMap if let Some(mapped) = mapped => {
                let name = self.type_name(mapped.of);
                format!("flat_map::<{name}>({closure})")
            }
            ListMethod::FlatMap => format!("flat_map_to_values({closure})"),
            ListMethod::Map if let Some(separator) = separator => {
                let [written, joined] = if is_parts {
                    ["write_parts_joined", "map_parts_joined"]
                } else {
                    ["write_joined", "map_joined"]
                };
                return Some(Ex {
                    written: Some(
                        format!("{code}{list}.{written}(joined_text, {separator}, {closure})? }}")
                            .into(),
                    ),
                    ..Ex::string(format!("{code}{list}.{joined}({separator}, {closure})? }}"))
                });
            }
            ListMethod::Map if let Some(mapped) = mapped => {
                let name = self.type_name(mapped.of);
                let method = if is_parts { "map_parts" } else { "map" };
                format!("{method}::<{name}>({closure})")
            }
            ListMethod::Map => format!("map_to_values({closure})"),
            ListMethod::Filter if is_parts => {
                let name = self.type_name(ty.of);
                format!("filter_parts::<{name}>({closure})")
            }
            ListMethod::Filter => format!("filter({closure})"),
            method if method.is_sort() => format!("sort({closure})"),
            _ => {
                let name = if method == ListMethod::Reduce {
                    "reduce"
                } else {
                    "reduce_right"
                };
                if let Some(initial) = initial {
                    format!("{name}({initial}, {closure})")
                } else {
                    let first = if is_lent {
                        lent(stored, "first".to_owned())
                    } else {
                        returned(stored, "first".to_owned())
                    };
                    let first = first.represented_as(returns);
                    format!("{name}_all(|first| {first}, {closure})")
                }
            }
        };
        let ty = match method {
            ListMethod::Some | ListMethod::Every => Type::Boolean,
            ListMethod::Find | ListMethod::FindLast => stored,
            ListMethod::FindIndex | ListMethod::FindLastIndex => Type::Number,
            ListMethod::Map | ListMethod::FlatMap => mapped.map_or(Type::Any, Type::Instance),
            method if method.is_reduction() => returns,
            _ => Type::Instance(list_type),
        };
        let _ = write!(code, "{list}.{call}? }}");
        Some(returned(ty, code))
    }

    /// Lowers `new Promise(…)` if its function can be a Rust closure.
    pub(super) fn new_promise(&mut self, it: &NewExpression<'a>) -> Option<Ex> {
        let (_, callback) = executor(it)?;
        let settlers = &self.module.analysis.structs.settlers;
        if let Some(settler) = settlers.get(&it.node_id.get()).copied() {
            return Some(self.settled_promise(callback.function, settler));
        }
        let direct = self
            .module
            .analysis
            .direct
            .get(&callback.function.node_id());
        let parameters = direct.filter(|it| it.is_callback())?.parameters();
        let is_used = |it: &SymbolId| !self.module.scoping.symbol_is_unused(*it);
        let (make, count) = if parameters.get(1).is_some_and(is_used) {
            ("promise_with", 2)
        } else {
            // Then there needs to be no function to reject it.
            ("promise_resolved_by", 1)
        };
        let given = &[Type::Any; 2][..count];
        let closure = self.closure(
            callback.function,
            given,
            &|_| false,
            None,
            (Type::Any, false),
        );
        Some(Ex::value(format!("js::{make}({closure})")))
    }

    /// The same if neither the promise nor the functions that settle it need an object.
    fn settled_promise(&mut self, function: &Expression<'a>, settler: Settler) -> Ex {
        let analysis = &self.module.analysis;
        let is_used = |it: &SymbolId| !self.module.scoping.symbol_is_unused(*it);
        let parameters = analysis.direct[&function.node_id()].parameters();
        let functions = [(settler.resolve, false), (settler.reject, true)];
        let functions: Vec<(StructId, bool)> = functions
            .into_iter()
            .zip(parameters)
            .filter(|(_, it)| is_used(it))
            .map(|it| it.0)
            .collect();
        let count = functions.last().map_or(0, |it| 1 + usize::from(it.1));
        // What a parameter that isn't used gets doesn't matter.
        let given = [(settler.resolve, false), (settler.reject, true)].map(|it| {
            if functions.contains(&it) {
                Type::Instance(InstanceType {
                    of: it.0,
                    is_nullable: false,
                })
            } else {
                Type::Any
            }
        });
        let promise = self.temporary("promise");
        let made: Vec<String> = [(settler.resolve, false), (settler.reject, true)][..count]
            .iter()
            .map(|&(of, is_reject)| {
                if functions.contains(&(of, is_reject)) {
                    self.settling_function(of, settler.promise, &promise, is_reject)
                } else {
                    "js::Value::Undefined".to_owned()
                }
            })
            .collect();
        let closure = self.closure(
            function,
            &given[..count],
            &|_| false,
            None,
            (Type::Any, false),
        );
        let ty = self.promised_type(settler.promise);
        let reports = match self.reports(ty) {
            Some(it) => format!("::std::option::Option::Some({it})"),
            None => "::std::option::Option::None".to_owned(),
        };
        let code = format!(
            "js::Promised::<{}>::executed({reports}, |{promise}| ({closure})({}))",
            self.representation(ty),
            made.join(", ")
        );
        Ex::instance(
            code,
            InstanceType {
                of: settler.promise,
                is_nullable: false,
            },
        )
    }

    /// A Rust closure that takes parameters of the types `given`, of which some are references to
    /// where the values are stored. A parameter after those gets `whole`. One that `is_joined` adds
    /// what it returns to a `js::TextWriter`.
    pub(super) fn closure(
        &mut self,
        function: &Expression<'a>,
        given: &[Type],
        is_lent: &dyn Fn(usize) -> bool,
        whole: Option<&Ex>,
        (returns, is_joined): (Type, bool),
    ) -> String {
        let mut out = String::new();
        let (signature, _) = self.closure_parts(
            function,
            given,
            (is_lent, whole),
            (returns, is_joined),
            &mut out,
        );
        let returns = if is_joined {
            "()".to_owned()
        } else {
            self.representation(returns)
        };
        format!("|{signature}| -> js::Completion<{returns}> {{ {out} }}")
    }

    /// The same for an arrow function that returns what the call of an async function gives, as a
    /// `js::Task`. Also returns the type of what that is for.
    fn task_closure(
        &mut self,
        function: &Expression<'a>,
        given: &[Type],
        is_lent: &dyn Fn(usize) -> bool,
        whole: &Ex,
    ) -> (String, Type) {
        let mut out = String::new();
        let lent = (is_lent, Some(whole));
        let (signature, call) =
            self.closure_parts(function, given, lent, (Type::Any, false), &mut out);
        let (task, ty) = call.map_or((String::new(), Type::Any), |it| (it.code, it.ty));
        (format!("|{signature}| {{ {out} Ok({task}) }}"), ty)
    }

    /// The parameters of a closure, and its code in `out`. If that ends with a call which gives a
    /// task, returns that instead.
    fn closure_parts(
        &mut self,
        function: &Expression<'a>,
        given: &[Type],
        (is_lent, whole): (&dyn Fn(usize) -> bool, Option<&Ex>),
        (returns, is_joined): (Type, bool),
        out: &mut String,
    ) -> (String, Option<Ex>) {
        let direct = &self.module.analysis.direct[&function.node_id()];
        let results = direct.results();
        let body = Body {
            returns,
            results,
            is_joined,
            // An arrow function has the `this` of the code around it.
            receiver: matches!(function, Expression::ArrowFunctionExpression(_))
                .then_some(self.body.receiver)
                .flatten(),
            ..Body::PLAIN
        };
        let body = std::mem::replace(&mut self.body, body);
        let jumps = std::mem::take(&mut self.jumps);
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
            self.declare_early(symbol, out);
            self.declare(symbol, &value.simple(), out);
        }
        let last = direct.parameters().get(given.len()).copied();
        let last = last.filter(|it| !self.module.scoping.symbol_is_unused(*it));
        if let (Some(symbol), Some(whole)) = (last, whole) {
            self.declare_early(symbol, out);
            self.declare(symbol, whole, out);
        }
        let mut task = None;
        match function {
            Expression::ArrowFunctionExpression(it) => match &it.body {
                ArrowFunctionBody::FunctionBody(body) => {
                    self.closure_body(&body.statements, out);
                }
                body if let Expression::CallExpression(call) = body.to_expression()
                    && self.module.analysis.gives_task(call.node_id.get()) =>
                {
                    task = Some(self.expression(body.to_expression()));
                }
                body => {
                    let value = self.result(body.to_expression(), out);
                    let _ = write!(out, "Ok({value})");
                }
            },
            Expression::FunctionExpression(it) => {
                if let Some(body) = &it.body {
                    self.closure_body(&body.statements, out);
                }
            }
            _ => {}
        }
        self.body = body;
        self.jumps = jumps;
        if is_joined {
            signature.push("joined_text: &mut js::TextWriter".to_owned());
        }
        (signature.join(", "), task)
    }

    fn closure_body(&mut self, statements: &[Statement<'a>], out: &mut String) {
        self.hoist_block(statements, out, None);
        self.scoped_statements(statements, out);
        if !Self::is_left(statements) {
            let value = self.no_result();
            let _ = write!(out, "Ok({value})");
        }
    }

    /// What a function returns that returns nothing.
    pub(super) fn no_result(&self) -> String {
        if self.body.is_writer && self.body.returns == Type::OptionalString {
            return MISSING.to_owned();
        }
        if self.body.is_joined {
            return "()".to_owned();
        }
        Ex::undefined().represented_as(self.body.returns)
    }

    /// Code that adds the value of an expression to a text that a list is joined to.
    fn joined_result(&mut self, value: &Expression<'a>) -> String {
        match value {
            Expression::ParenthesizedExpression(it) => self.joined_result(&it.expression),
            Expression::ConditionalExpression(it) => {
                let test = self.condition(&it.test);
                let consequent = self.joined_result(&it.consequent);
                let alternate = self.joined_result(&it.alternate);
                format!("if {test} {{ {consequent} }} else {{ {alternate} }}")
            }
            value => {
                let value = self.expression(value);
                self.joined_element(&value)
            }
        }
    }

    /// The same for a value.
    pub(super) fn joined_element(&self, value: &Ex) -> String {
        if self.body.is_writer && self.body.returns == Type::OptionalString {
            if is_text(value.ty) {
                return written(&value.string_parts("to_text"));
            }
            let value = value.represented_as(Type::OptionalString);
            return format!("joined_text.concat(&[js::Part::optional(&{value})])");
        }
        if matches!(value.ty, Type::String | Type::Number | Type::Boolean) {
            return written(&value.string_parts("to_text"));
        }
        let value = value.represented_as(self.body.returns);
        format!("joined_text.add(&{value})?")
    }

    /// Code for what a function returns, in the representation it is returned in.
    pub(super) fn result(&mut self, value: &Expression<'a>, out: &mut String) -> String {
        if let Some(kind) = self.body.settles {
            return self.settled_result(value, kind);
        }
        if self.body.gives_task {
            return self.passed_task(value).code;
        }
        match self.body.results {
            Results::Nothing => {
                self.discard(value, out);
                "js::Value::Undefined".to_owned()
            }
            Results::Condition if !self.is_in_boundary() => self.condition(value),
            _ => {
                if let Some(rest) = self.rest_of_text(value) {
                    let _ = write!(out, "{rest}");
                    return "()".to_owned();
                }
                let (consumed, renewed) = (self.consumed.len(), self.renewed.len());
                if !self.is_in_boundary() && !self.body.suspends() {
                    self.consume(value);
                }
                if self.body.is_joined && !self.is_in_boundary() {
                    let code = self.joined_result(value);
                    let code = if self.body.is_writer && !self.text_variables.is_empty() {
                        format!("joined_text.cut(text_start); {code}")
                    } else {
                        code
                    };
                    let code = format!("{{ {code} }}");
                    self.consumed.truncate(consumed);
                    self.renewed.truncate(renewed);
                    return code;
                }
                let value =
                    if self.body.is_async && !self.body.is_generator && !self.is_in_boundary() {
                        self.late_value(value)
                    } else {
                        self.expression(value)
                    };
                self.consumed.truncate(consumed);
                self.renewed.truncate(renewed);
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

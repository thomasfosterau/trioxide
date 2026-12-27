//! Calls of async functions, and `await` (ECMA-262 §15.8).
//!
//! An async function that is called directly is a Rust `async fn`. If its caller awaits the call,
//! nothing else sees its promise, so it needs none: its code runs as part of the caller's. Other
//! callers start it with a promise.

use std::fmt::Write as _;

use oxc_ast::{
    AstKind,
    ast::{ArrayExpression, AwaitExpression, CallExpression, Expression},
};
use oxc_syntax::{node::NodeId, scope::ScopeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    Ex, Lowerer,
    expression::returned,
    structs::{public, stored_element},
};
use crate::{
    analysis::{Analysis, Capture, Direct, FrameId, FunctionPlace, Storage, Type, Variable, home},
    module::{Graph, Module},
    structs::{Form, InstanceType, MadePromise, StructId, array_from, implied_call},
};

impl<'a> Lowerer<'_, 'a> {
    pub(super) fn await_expression(&mut self, it: &AwaitExpression<'a>) -> Ex {
        if let Some(call) = self.module.analysis.awaited_call(it) {
            self.awaited.insert(call.node_id.get());
            return self.call(call);
        }
        if let Some(all) = self.module.analysis.awaited_all(it) {
            return self.await_all(it.node_id.get(), all, "all");
        }
        if let Some(map) = self.module.analysis.mapped_all(it) {
            return self.await_mapped(it.node_id.get(), map, "all");
        }
        if let Some((name, ty)) = self.held_task(&it.argument) {
            let any = if ty == Type::Any { "_any" } else { "" };
            let future = format!("coroutine.task{any}(&{name})");
            let future = self.keeping(it.node_id.get(), &future);
            return returned(ty, format!("{future}.await?"));
        }
        if let Some((call, kind)) = called_kind(&self.module.analysis, &it.argument)
            && self.names.async_kinds.contains(&kind)
            && let Some(called) = self.call_of_kind(call, "Some(coroutine.handle())")
        {
            let call = self.keeping(it.node_id.get(), &format!("coroutine.call_value({called})"));
            return Ex::value(format!("{call}.await?"));
        }
        if let Some(all) = self.await_listed(it) {
            return all;
        }
        let value = self.expression(&it.argument);
        if let Some(ty) = self.module.analysis.promised(value.ty) {
            return self.await_promise(it.node_id.get(), &value, ty, "");
        }
        match value.ty {
            Type::Any | Type::Unknown | Type::Undefined | Type::Instance(_) => {
                if value.is_pure {
                    let settled = format!("coroutine.await_value({})", value.owned());
                    let settled = self.keeping(it.node_id.get(), &settled);
                    return Ex::value(format!("{settled}.await?"));
                }
                // What the value is made of would live as long as the `await` in one expression.
                let name = self.temporary("awaited");
                let settled = format!("coroutine.await_value({name})");
                let settled = self.keeping(it.node_id.get(), &settled);
                Ex::value(format!(
                    "{{ let {name} = {}; {settled}.await? }}",
                    value.owned()
                ))
            }
            ty => {
                let value = value.represented_as(ty);
                let name = self.temporary("awaited");
                returned(
                    ty,
                    format!("{{ let {name} = {value}; coroutine.turn().await; {name} }}"),
                )
            }
        }
    }

    /// A call whose promise an async function returns, if this is one that needs no object. It stands
    /// for what the promise is for.
    pub(super) fn late_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let analysis = &self.module.analysis;
        let id = it.node_id.get();
        if let Some(all) = analysis.late_all(it) {
            return Some(self.await_all(id, all, "all_late"));
        }
        if let Some(map) = analysis.late_mapped_all(it) {
            return Some(self.await_mapped(id, map, "all_late"));
        }
        if !analysis.late.contains(&id) || !analysis.gives_task(id) {
            return None;
        }
        let made = self.call(it);
        let task = self.unique("task");
        let any = if made.ty == Type::Any { "_any" } else { "" };
        let future = format!("coroutine.task{any}_late(&{task})");
        let future = self.keeping_with(id, &future, std::slice::from_ref(&task));
        let code = format!("{{ let {task} = {}; {future}.await? }}", made.code);
        Some(returned(made.ty, code))
    }

    /// A value that an async function returns. If that is a promise without an object, then this is
    /// what that is for.
    pub(super) fn late_value(&mut self, it: &Expression<'a>) -> Ex {
        let value = self.expression(it);
        match self.module.analysis.promised(value.ty) {
            Some(ty) => self.await_promise(it.node_id(), &value, ty, "_late"),
            None => value,
        }
    }

    /// Waits for a promise that is a value, or for one job if it is nullish. What it is for has the
    /// type `ty`.
    fn await_promise(&mut self, node: NodeId, promise: &Ex, ty: Type, late: &str) -> Ex {
        let Type::Instance(of) = promise.ty else {
            unreachable!("promises without objects are instances");
        };
        let result = self.promised_type(of.of);
        let any = if result == Type::Any { "_any" } else { "" };
        let task = self.unique("task");
        let future = format!("coroutine.task{any}{late}(&{task})");
        let future = self.keeping_with(node, &future, std::slice::from_ref(&task));
        if !of.is_nullable {
            let code = format!(
                "{{ let {task} = js::Task::of_promise({}); {future}.await? }}",
                promise.owned()
            );
            return returned(result, code);
        }
        let ty = if ty == Type::Unknown { Type::Any } else { ty };
        let nullish = match ty {
            Type::Instance(of) => nullish_instance(of, &task),
            _ => format!("{task}.nullish()"),
        };
        let turn = if late.is_empty() {
            "coroutine.turn().await; "
        } else {
            ""
        };
        let value = returned(result, format!("{future}.await?"));
        let value = match ty {
            Type::Instance(_) => value.represented_as(ty),
            _ => value.handed().owned(),
        };
        returned(
            ty,
            format!(
                "{{ let {task} = {}; if {task}.is_nullish() {{ {turn}{nullish} }} else {{
                    let {task} = js::Task::of_promise({task}.known()); {value} }} }}",
                promise.owned()
            ),
        )
    }

    /// The type of what a kind of promise is for.
    pub(super) fn promised_type(&self, of: StructId) -> Type {
        match self.module.analysis.structs.all[of.0].fields[0].ty {
            Type::Unknown | Type::Undefined => Type::Any,
            ty => ty,
        }
    }

    /// The value for the promise that a call `made` as a `js::Task`.
    pub(super) fn promise(&self, made: &Ex, of: StructId) -> Ex {
        let turned = self.turned(made.ty, self.promised_type(of));
        let ty = InstanceType {
            of,
            is_nullable: false,
        };
        Ex::instance(format!("{}{turned}.promise()", made.code), ty)
    }

    /// The promise of a call of a function of `Promise`, if that needs no object.
    pub(super) fn made_promise(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let promises = &self.module.analysis.structs.promises;
        let of = *promises.get(&it.node_id.get())?;
        let ty = self.promised_type(of);
        let made = match MadePromise::of(it)?.1 {
            MadePromise::All(list) => {
                let list = self.expression(list);
                let result = self.listed_results(&list, ty, ("tasks", "results"));
                let any = if ty == Type::Any { "_any" } else { "" };
                format!(
                    "js::Task::all{any}(js::Tasks::listed({}), |tasks, results| Ok({result}))",
                    list.owned()
                )
            }
            MadePromise::Resolved(value) => {
                let value = value.map_or_else(Ex::undefined, |it| self.expression(it));
                if ty == Type::Any {
                    format!("js::Task::settled_any({})", value.handed().owned())
                } else {
                    format!("js::Task::settled({})", value.represented_as(ty))
                }
            }
        };
        let made = Ex {
            code: format!("{made}{}", self.tracing(ty)),
            ty,
            ..Ex::undefined()
        };
        Some(self.promise(&made, of))
    }

    /// `await Promise.all(list)` of a list of promises without objects.
    fn await_listed(&mut self, it: &AwaitExpression<'a>) -> Option<Ex> {
        let Expression::CallExpression(call) = it.argument.get_inner_expression() else {
            return None;
        };
        let promises = &self.module.analysis.structs.promises;
        let ty = self.promised_type(*promises.get(&call.node_id.get())?);
        let (_, MadePromise::All(list)) = MadePromise::of(call)? else {
            return None;
        };
        let list = self.expression(list);
        let (tasks, results) = (self.unique("tasks"), self.unique("results"));
        let future = format!("coroutine.all({tasks}.elements())");
        let future = self.keeping_with(it.node_id.get(), &future, std::slice::from_ref(&tasks));
        let made = self.listed_results(&list, ty, (&tasks, &format!("&{results}")));
        let code = format!(
            "{{ let {tasks} = js::Tasks::listed({}); let {results} = {future}.await?; {made} }}",
            list.owned()
        );
        Some(returned(ty, code))
    }

    /// The array for a `Promise.all` of the promises in `list`, whose `tasks` are settled.
    fn listed_results(&self, list: &Ex, ty: Type, (tasks, results): (&str, &str)) -> String {
        let element = match list.ty {
            Type::Instance(list) => self.element_type(list),
            _ => None,
        };
        let of = element.and_then(Type::structure);
        let from = of.map_or(Type::Any, |of| self.promised_type(of));
        let value = returned(from, "result".to_owned());
        let to = match ty {
            Type::Instance(list) => self.element_type(list).map(stored_element),
            _ => None,
        };
        let value = match to {
            Some(to) if to != Type::Any => value.represented_as(to),
            _ => value.handed().owned(),
        };
        let values = if from == Type::Any {
            format!("{tasks}.values({results}, |result| Ok({value}))?")
        } else {
            format!("{tasks}.shared_results(|result| Ok({value}))?")
        };
        match ty {
            Type::Instance(list) => {
                let made = format!(
                    "js::Instance::<{}>::collected({values})",
                    self.type_name(list.of)
                );
                let of = InstanceType {
                    is_nullable: false,
                    ..list
                };
                Ex::instance(made, of).represented_as(ty)
            }
            _ => format!("js::Value::Object(js::create_array_from_list({values}))"),
        }
    }

    /// Declares the kinds of promises that need no objects.
    pub(super) fn promise_types(&self) -> String {
        let mut out = String::new();
        let structs = &self.module.analysis.structs.all;
        for (index, it) in structs.iter().enumerate() {
            if it.module == self.place && it.form == Form::Promise {
                let id = it.id(index);
                let ty = self.representation(self.promised_type(id));
                let _ = writeln!(
                    out,
                    "{}type {} = js::Promised<{ty}>;",
                    public(it),
                    self.type_name(id)
                );
            }
        }
        out
    }

    /// The `js::Task` for the call that a function returns the promise of. The type is that of what
    /// the promise is for.
    pub(super) fn passed_task(&mut self, value: &Expression<'a>) -> Ex {
        let Expression::CallExpression(it) = value.get_inner_expression() else {
            unreachable!("only the value of a call is passed on");
        };
        let analysis = &self.module.analysis;
        let (code, group, pattern, result) = if let Some(all) = analysis.late_all(it) {
            let parts = self.parts_of_all(all);
            let nested = |names: &[String]| {
                let all = names.iter().rev();
                all.fold("()".to_owned(), |rest, name| format!("({name}, {rest})"))
            };
            let group = nested(&parts.tasks);
            let result = self.gathered(all, &parts, "results");
            (parts.code, group.clone(), group, result)
        } else if let Some(map) = analysis.late_mapped_all(it) {
            let made = self.call(map);
            let result = self.gathered_from(map, made.ty, "tasks", "results");
            (String::new(), made.code, "tasks".to_owned(), result)
        } else {
            return self.call(it);
        };
        let any = if result.ty == Type::Any { "_any" } else { "" };
        let tracing = self.tracing(result.ty);
        let code = format!(
            "{{ {code} js::Task::all{any}({group}, |{pattern}, results| Ok({})){tracing} }}",
            result.code
        );
        Ex { code, ..result }
    }

    /// Code after that for a `js::Task`, which lets the collector see what a result of type `ty`
    /// refers to.
    pub(super) fn tracing(&self, ty: Type) -> String {
        self.reports(ty)
            .map_or_else(String::new, |it| format!(".tracing({it})"))
    }

    /// What lets the collector see such a value, if that can refer to others.
    pub(super) fn reports(&self, ty: Type) -> Option<String> {
        matches!(ty, Type::Instance(_) | Type::Mixed(_))
            .then(|| format!("js::reports!({})", self.representation(ty)))
    }

    /// The type of what the `js::Task` is for that a function returns.
    pub(super) fn task_type(&self, place: FunctionPlace) -> Type {
        let (mut next, mut passed) = (place, None);
        // Others pass on what a function returns.
        while let Some(call) = self.graph.0[next.0].analysis.direct[&next.1].passes() {
            let Some(called) = self.graph.0[next.0].analysis.called(next.0, call) else {
                passed = Some(call);
                break;
            };
            next = called;
        }
        let Module {
            analysis, nodes, ..
        } = &self.graph.0[next.0];
        let ty = match passed.map(|it| nodes.kind(it)) {
            Some(AstKind::CallExpression(all)) => {
                let literal = analysis.late_all(all).map(|it| it.node_id.get());
                let map = || Some(analysis.late_mapped_all(all)?.node_id.get());
                let made = literal.or_else(map);
                let ty = made.and_then(|it| analysis.structs.types.get(&it));
                ty.map_or(Type::Any, |it| Type::Instance(*it))
            }
            _ => analysis.direct[&next.1].result(),
        };
        match ty {
            Type::Unknown | Type::Undefined => Type::Any,
            ty => ty,
        }
    }

    /// The Rust variable of a constant that holds a task, if this reads one, and what that is for.
    fn held_task(&self, it: &Expression<'a>) -> Option<(String, Type)> {
        let Expression::Identifier(id) = it.get_inner_expression() else {
            return None;
        };
        let symbol = self.symbol(id)?;
        let ty = *self.tasks.get(&symbol)?;
        Some((self.name(Capture::Symbol(symbol)), ty))
    }

    /// `await Promise.all([…])`, where each promise that nothing else sees has no object. `method`
    /// waits for them.
    fn await_all(&mut self, node: NodeId, all: &ArrayExpression<'a>, method: &str) -> Ex {
        let parts = self.parts_of_all(all);
        let tasks = parts.tasks.iter();
        let elements: Vec<_> = tasks.map(|it| format!("{it}.element()")).collect();
        let future = format!("coroutine.{method}([{}])", elements.join(", "));
        let own = parts.tasks.iter().filter(|it| !parts.held.contains(it));
        let own: Vec<_> = own.cloned().collect();
        let future = self.keeping_with(node, &future, &own);
        let results = self.unique("results");
        let made = self.gathered(all, &parts, &results);
        Ex {
            code: format!(
                "{{ {}let {results} = {future}.await?; {} }}",
                parts.code, made.code
            ),
            ..made
        }
    }

    /// Code that starts what is in the literal of a `Promise.all([…])`.
    fn parts_of_all(&mut self, all: &ArrayExpression<'a>) -> Parts {
        let mut parts = Parts::default();
        for element in all.elements.iter().filter_map(|it| it.as_expression()) {
            if let Some((task, ty)) = self.held_task(element) {
                parts.held.push(task.clone());
                parts.tasks.push(task);
                parts.types.push(ty);
                continue;
            }
            let task = self.unique("task");
            let value = self.expression(element);
            let is_task = matches!(element, Expression::CallExpression(call)
                if self.module.analysis.gives_task(call.node_id.get()));
            let kind = match value.ty {
                Type::Instance(kind) if !is_task => Some(kind),
                _ => None,
            };
            let promised = self.module.analysis.promised(value.ty);
            let (made, ty) = match value.ty {
                ty if is_task => (value.code, ty),
                _ if let (Some(kind), Some(ty)) = (kind, promised) => {
                    let of = self.promised_type(kind.of);
                    parts.shared.push((task.clone(), kind.is_nullable, of));
                    if kind.is_nullable {
                        (value.owned(), ty)
                    } else {
                        (format!("js::Task::of_promise({})", value.owned()), of)
                    }
                }
                Type::Any | Type::Unknown | Type::Undefined => {
                    (format!("js::Task::given({})", value.owned()), Type::Any)
                }
                ty => {
                    let value = value.represented_as(ty);
                    let tracing = self.tracing(ty);
                    (format!("js::Task::settled({value}){tracing}"), ty)
                }
            };
            let _ = write!(parts.code, "let {task} = {made}; ");
            parts.tasks.push(task);
            parts.types.push(ty);
        }
        parts
    }

    /// What a promise that is a value was for, as something of type `ty`. If that can be any value,
    /// then it is `value`.
    fn shared_part((task, is_nullable, of): &(String, bool, Type), ty: Type, value: &str) -> Ex {
        if *of == Type::Any {
            return Ex::value(value.to_owned());
        }
        if !is_nullable {
            return returned(ty, format!("{task}.shared_result()"));
        }
        let known = format!("js::Task::of_promise({task}.known()).shared_result()");
        let known = returned(*of, known);
        let (nullish, known) = match ty {
            Type::Instance(of) => (nullish_instance(of, task), known.represented_as(ty)),
            _ => (format!("{task}.nullish()"), known.handed().owned()),
        };
        returned(
            ty,
            format!("if {task}.is_nullish() {{ {nullish} }} else {{ {known} }}"),
        )
    }

    /// The array that such a `Promise.all([…])` is for, made of what the tasks and `results` have.
    fn gathered(&mut self, all: &ArrayExpression<'a>, parts: &Parts, results: &str) -> Ex {
        let values = parts.tasks.iter().zip(&parts.types).enumerate();
        let values = values.map(|(index, (task, ty))| match *ty {
            _ if let Some(shared) = parts.shared.iter().find(|it| it.0 == *task) => {
                Self::shared_part(shared, *ty, &format!("{results}.value({index})"))
            }
            Type::Any => Ex::value(format!("{results}.value({index})")),
            ty if parts.held.contains(task) => returned(ty, format!("{task}.shared_result()")),
            ty => returned(ty, format!("{task}.result()")),
        });
        let values: Vec<_> = values.collect();
        let structs = &self.module.analysis.structs;
        if let Some(ty) = structs.types.get(&all.node_id.get()) {
            return self.list_of(&values, *ty);
        }
        let values = values.into_iter().map(|it| it.handed().owned());
        let values = values.collect::<Vec<_>>().join(", ");
        Ex::value(format!(
            "js::Value::Object(js::create_array_from_list([{values}]))"
        ))
    }

    /// `await Promise.all(list.map((it) => f(it)))`, where the promises have no objects.
    fn await_mapped(&mut self, node: NodeId, map: &CallExpression<'a>, method: &str) -> Ex {
        let tasks_made = self.call(map);
        let (tasks, results) = (self.unique("tasks"), self.unique("results"));
        let future = format!("coroutine.{method}({tasks}.elements())");
        let future = self.keeping_with(node, &future, std::slice::from_ref(&tasks));
        let made = self.gathered_from(map, tasks_made.ty, &tasks, &format!("&{results}"));
        Ex {
            code: format!(
                "{{ let {tasks} = {}; let {results} = {future}.await?; {} }}",
                tasks_made.code, made.code
            ),
            ..made
        }
    }

    /// The array that it is for, made of what the `tasks` and `results`, a reference, have. Each task is for a
    /// value of type `ty`.
    fn gathered_from(
        &mut self,
        map: &CallExpression<'a>,
        ty: Type,
        tasks: &str,
        results: &str,
    ) -> Ex {
        let result = match ty {
            Type::Any => Ex::value("result".to_owned()),
            ty => returned(ty, "result".to_owned()),
        };
        let list = self.module.analysis.structs.types.get(&map.node_id.get());
        let element = list.and_then(|list| Some((*list, self.element_type(*list)?)));
        let stored = match (element, result.ty) {
            (None | Some((_, Type::Any)), _) => result.handed().owned(),
            (Some((_, element)), _) => result.represented_as(stored_element(element)),
        };
        let values = if ty == Type::Any {
            format!("{tasks}.values({results}, |result| Ok({stored}))?")
        } else {
            format!("{tasks}.results(|result| Ok({stored}))?")
        };
        match element {
            Some((list, _)) => {
                let name = self.type_name(list.of);
                Ex::instance(format!("js::Instance::<{name}>::collected({values})"), list)
            }
            None => Ex::value(format!(
                "js::Value::Object(js::create_array_from_list({values}))"
            )),
        }
    }

    /// What a direct call of a function at `path` gives, which is a promise if the function is async
    /// and the call isn't awaited.
    pub(super) fn called_result(
        &self,
        call: NodeId,
        place: FunctionPlace,
        function: &Direct,
        path: &str,
        arguments: &[String],
    ) -> Ex {
        let arguments = arguments.join(", ");
        if function.passes().is_some() {
            let ty = self.task_type(place);
            let made = format!("{path}({arguments})?");
            if self.module.analysis.is_joined(call) {
                return Ex {
                    ty,
                    ..Ex::value(made)
                };
            }
            if !self.awaited.contains(&call) {
                return Ex::value(format!("{path}_start({arguments})?"));
            }
            let task = self.temporary("passed");
            let any = if ty == Type::Any { "_any" } else { "" };
            let future = format!("coroutine.task{any}(&{task})");
            let future = self.keeping_with(call, &future, std::slice::from_ref(&task));
            return returned(ty, format!("{{ let {task} = {made}; {future}.await? }}"));
        }
        if !function.is_coroutine() {
            return returned(function.result(), format!("{path}({arguments})?"));
        }
        if let Some(coroutine) = self.generating.borrow_mut().remove(&call) {
            let is_typed = function.yields().is_some();
            let body = match coroutine {
                Some((own, yields)) if is_typed => {
                    format!("{path}_each(&{own}, &{yields}, {arguments})?")
                }
                Some((own, _)) => format!("{path}_each(&{own}, {arguments})?"),
                None if is_typed => format!("{path}(&coroutine, &yields, {arguments})"),
                None => format!("{path}(&coroutine, {arguments})"),
            };
            return Ex::value(if self.names.recursive.contains(&place) {
                format!("::std::boxed::Box::pin({body})")
            } else {
                body
            });
        }
        if self.module.analysis.is_joined(call) {
            let ty = match function.result() {
                Type::Unknown | Type::Undefined => Type::Any,
                ty => ty,
            };
            return Ex {
                ty,
                ..Ex::value(format!("{path}_task({arguments})?"))
            };
        }
        if function.is_generator() || !self.awaited.contains(&call) {
            return Ex::value(format!("{path}_start({arguments})?"));
        }
        let method = match (function.returns, self.names.recursive.contains(&place)) {
            (Type::Any, false) => "call_any",
            (Type::Any, true) => "call_any_recursive",
            (_, false) => "call",
            (_, true) => "call_recursive",
        };
        let body = format!("coroutine.{method}({path}(&coroutine, {arguments}))");
        let body = self.keeping(call, &body);
        returned(function.result(), format!("{body}.await?"))
    }

    /// Code for a future that the code at `node` awaits, which lets the collector see what the
    /// variables there refer to.
    pub(super) fn keeping(&self, node: NodeId, future: &str) -> String {
        self.keeping_with(node, future, &[])
    }

    /// The same with variables that aren't in the source.
    pub(super) fn keeping_with(&self, node: NodeId, future: &str, own: &[String]) -> String {
        let analysis = &self.module.analysis;
        let scoping = &self.module.scoping;
        let mut names = own.to_vec();
        names.extend_from_slice(&self.kept.names);
        let mut add = |symbol: SymbolId| {
            // Another variable can have the name now. Each may only be reported once.
            let name = self.name(Capture::Symbol(symbol));
            if !names.contains(&name) {
                names.push(name);
            }
        };
        let can_refer = |variable: Variable| {
            let is_any = matches!(variable.ty, Type::Any | Type::Unknown | Type::Undefined);
            let is_instance = matches!(variable.ty, Type::Instance(_) | Type::Mixed(_));
            match variable.storage {
                Storage::Shared => true,
                Storage::Local | Storage::Fixed => is_any || is_instance,
                _ => false,
            }
        };
        let scopes = scoping.scope_ancestors(self.module.nodes.get_node(node).scope_id());
        let scopes: Vec<_> = scopes.collect();
        for symbol in &self.kept.symbols {
            let Some(variable) = self.variable(*symbol) else {
                continue;
            };
            let is_in_scope = if self.is_hoisted(*symbol) {
                scopes.contains(&scoping.symbol_scope_id(*symbol))
            } else {
                self.is_around(*symbol, node, &scopes)
            };
            let is_plain = !self.is_slot(*symbol) && !self.borrowed.contains(symbol);
            // One for instances may have no value yet.
            let is_set = variable.storage == Storage::Shared
                || !self.is_hoisted(*symbol)
                || !matches!(variable.ty, Type::Instance(_) | Type::Mixed(_));
            let can_refer = self.tasks.contains_key(symbol) || can_refer(variable);
            if is_in_scope && is_plain && is_set && can_refer {
                add(*symbol);
            }
        }
        if analysis
            .slots
            .keys()
            .any(|it| analysis.variables[it].frame == self.frame)
        {
            names.push(self.name(Capture::Scope(self.frame)));
        }
        if names.is_empty() {
            return future.to_owned();
        }
        keeping(future, &names)
    }

    /// Whether the Rust variable for one that its declaration declares is visible at `node`, which is
    /// in `scopes`.
    fn is_around(&self, symbol: SymbolId, node: NodeId, scopes: &[ScopeId]) -> bool {
        let Module { scoping, nodes, .. } = self.module;
        let declarator = scoping.symbol_declaration(symbol);
        if !matches!(nodes.kind(declarator), AstKind::VariableDeclarator(_)) {
            return scopes.contains(&scoping.symbol_scope_id(symbol));
        }
        // The scope of the symbol is still the function for a `var` that is like a `let`.
        let place = nodes.parent_id(nodes.parent_id(declarator));
        let is_in_case = matches!(nodes.kind(place), AstKind::SwitchCase(_));
        scopes.contains(&nodes.get_node(declarator).scope_id())
            && (!is_in_case || nodes.ancestor_ids(node).any(|it| it == place))
    }

    /// Lowers the call that gives the generator which `it` is or has, if the generator needs no
    /// object, to the generator's code, for something that goes through all of it right away. That
    /// runs with the coroutine called `own.0`, or as part of the code here. Also returns the type of
    /// what it puts into the variable `own.1`, if it yields instances. `is_async` is whether it has
    /// to be an async generator, instead of one that isn't.
    pub(super) fn generating(
        &mut self,
        it: &Expression<'a>,
        is_async: bool,
        own: Option<(&str, &str)>,
    ) -> Option<(String, Option<Type>)> {
        if self.module.analysis.changes.generators {
            return None;
        }
        let is_generator = |call: NodeId| {
            let called = self.called(call);
            called.is_some_and(|(_, it)| it.is_generator() && it.is_async_generator() == is_async)
        };
        let implied = implied_call(it);
        let call = match it.get_inner_expression() {
            Expression::CallExpression(call) if is_generator(call.node_id.get()) => Some(call),
            _ if is_generator(implied) => None,
            _ => return None,
        };
        let node = call.map_or(implied, |it| it.node_id.get());
        let yields = self.called(node).and_then(|(_, it)| it.yields());
        let own = own.map(|(channel, yields)| (channel.to_owned(), yields.to_owned()));
        self.generating.borrow_mut().insert(node, own);
        let body = match call {
            Some(call) => Some(self.call(call)),
            None => self.implied_generator(it, is_async),
        };
        let is_missed = self.generating.borrow_mut().remove(&node).is_some();
        body.filter(|_| !is_missed).map(|it| (it.code, yields))
    }

    /// The parameter that a generator gets for the instances that it yields, with a reference that
    /// lives as long as `lifetime` says.
    pub(super) fn yields_parameter(&self, function: &Direct, lifetime: &str) -> String {
        let ty = function.yields().map(|it| self.representation(it));
        ty.map_or_else(String::new, |it| {
            format!("yields: &{lifetime} js::Yields<{it}>, ")
        })
    }

    /// Code for a `Vec` of all that the generator which `it` is or has yields, if that needs no
    /// object.
    pub(super) fn generated(&mut self, it: &Expression<'a>) -> Option<String> {
        let channel = self.temporary("channel");
        let yields = self.temporary("yields");
        let (body, ty) = self.generating(it, false, Some((&channel, &yields)))?;
        // Those that yield instances are for typed lists.
        ty.is_none().then(|| {
            format!(
                "{{ let {channel} = js::Coroutine::default(); js::generated(&{channel}, {body})? }}"
            )
        })
    }

    /// The same as an iterator over items of type `item`, for a typed list.
    pub(super) fn generated_items(&mut self, it: &Expression<'a>, item: Type) -> Option<String> {
        let channel = self.temporary("channel");
        let yields = self.temporary("yields");
        let (body, ty) = self.generating(it, false, Some((&channel, &yields)))?;
        let value = returned(ty.unwrap_or(Type::Any), "item".to_owned()).represented_as(item);
        let (made, next) = match ty {
            Some(ty) => (
                format!(
                    "let {yields} = js::Yields::<{}>::default();",
                    self.representation(ty)
                ),
                format!("|it| it.step_into(&{yields})"),
            ),
            None => (String::new(), "|it| it.step_value()".to_owned()),
        };
        Some(format!(
            "{{ let {channel} = js::Coroutine::default(); {made}
                js::generated_as(&{channel}, {body}, {next}, |item| Ok({value}))? }}.into_iter()"
        ))
    }

    /// `Array.from` of such a generator.
    pub(super) fn array_of_generated(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let iterable = array_from(it)?;
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let is_global = matches!(&member.object,
            Expression::Identifier(id) if self.symbol(id).is_none());
        if !is_global || self.module.analysis.changes.globals {
            return None;
        }
        let values = self.generated(iterable)?;
        Some(Ex::value(format!(
            "js::Value::Object(js::create_array_from_list({values}))"
        )))
    }

    /// The function that starts an async one with a promise, or makes a generator for the code of
    /// one, given the types of its parameters and whether it has an `await`.
    pub(super) fn starting_function(
        &mut self,
        id: NodeId,
        name: &str,
        public: &str,
        types: &[String],
        function: &Direct,
        suspends: bool,
    ) {
        let returns = function.result();
        if self.names.joined.contains(&(self.place, id)) {
            self.task_function(name, public, types, function, suspends);
        }
        // Otherwise a promise can't be for an instance.
        let is_opened = |of: StructId| self.module.analysis.structs.all[of.0].is_opened;
        if returns.structure().is_some_and(|of| !is_opened(of)) {
            return;
        }
        let Passing {
            signature,
            kept,
            passed,
            owned,
        } = Passing::of(types);
        if !suspends && !function.is_generator() {
            let passed = passed.replace("&argument_", "argument_");
            let result = returned(returns, format!("self::{name}(&coroutine{passed}).await?"));
            let _ = write!(
                self.items,
                "\n{public}fn {name}_start({signature}) -> js::Completion {{
                    let _depth = js::Depth::enter()?;
                    let coroutine = js::Coroutine::idle();
                    js::async_function_run(async {{ Ok({}) }})
                }}\n",
                result.handed().owned()
            );
            return;
        }
        if function.yields().is_some() {
            return self.each_function(id, name, public, function, (&signature, &kept, &passed));
        }
        let mut body = format!("self::{name}(&coroutine{passed})");
        if !owned.is_empty() {
            body = keeping(&body, &owned);
        }
        let result = returned(returns, format!("{body}.await?"));
        let start = match (function.is_generator(), function.is_async_generator()) {
            (false, _) => "async_function_start",
            (true, false) => "generator",
            (true, true) => "async_generator",
        };
        let _ = write!(
            self.items,
            "\n{public}fn {name}_start({signature}) -> js::Completion {{
                let _depth = js::Depth::enter()?; {kept}
                js::{start}(move |coroutine| async move {{ Ok({}) }})
            }}\n",
            result.handed().owned()
        );
        self.each_function(id, name, public, function, (&signature, &kept, &passed));
    }

    /// The function that gives an object for the promise that the one with this `name` returns as a
    /// `js::Task`.
    pub(super) fn object_function(
        &mut self,
        place: FunctionPlace,
        name: &str,
        public: &str,
        types: &[String],
    ) {
        let ty = self.task_type(place);
        // Otherwise a promise can't be for an instance.
        let is_opened = |of: StructId| self.module.analysis.structs.all[of.0].is_opened;
        if ty.structure().is_some_and(|of| !is_opened(of)) {
            return;
        }
        let (mut signature, mut passed) = (String::new(), String::new());
        for (index, ty) in types.iter().enumerate() {
            let _ = write!(signature, "argument_{index}: {ty}, ");
            let _ = write!(passed, "argument_{index}, ");
        }
        let object = if ty == Type::Any {
            "object_any()".to_owned()
        } else {
            let value = returned(ty, "value".to_owned()).handed().owned();
            format!("object(|value| {value})")
        };
        let _ = write!(
            self.items,
            "\n{public}fn {name}_start({signature}) -> js::Completion {{
                Ok(self::{name}({passed})?.{object})
            }}\n"
        );
    }

    /// The function that starts an async one without an object for its promise.
    fn task_function(
        &mut self,
        name: &str,
        public: &str,
        types: &[String],
        function: &Direct,
        suspends: bool,
    ) {
        let Passing {
            signature,
            kept,
            passed,
            owned,
        } = Passing::of(types);
        let returns = function.result();
        let any = match returns {
            Type::Any | Type::Unknown | Type::Undefined => "_any",
            _ => "",
        };
        let ty = self.representation(returns);
        let tracing = self.tracing(returns);
        let body = if suspends {
            let mut body = format!("self::{name}(&coroutine{passed})");
            if !owned.is_empty() {
                body = keeping(&body, &owned);
            }
            format!(
                "{kept} Ok(js::Task::start{any}(move |coroutine| async move {{ {body}.await }}){tracing})"
            )
        } else {
            let passed = passed.replace("&argument_", "argument_");
            format!(
                "let coroutine = js::Coroutine::idle();
                Ok(js::Task::run{any}(self::{name}(&coroutine{passed})){tracing})"
            )
        };
        let _ = write!(
            self.items,
            "\n{public}fn {name}_task({signature}) -> js::Completion<js::Task<{ty}>> {{
                let _depth = js::Depth::enter()?; {body}
            }}\n"
        );
    }

    /// The function that gives a loop the code of a generator, if there is such a loop. It keeps the
    /// arguments, which come with the code that declares, keeps and passes them.
    fn each_function(
        &mut self,
        id: NodeId,
        name: &str,
        public: &str,
        function: &Direct,
        (signature, kept, passed): (&str, &str, &str),
    ) {
        if !self.names.looped.contains(&(self.place, id)) {
            return;
        }
        let parameter = self.yields_parameter(function, "'c");
        let yields = if parameter.is_empty() { "" } else { ", yields" };
        let _ = write!(
            self.items,
            "\n{public}fn {name}_each<'c>(coroutine: &'c js::Coroutine, {parameter}{signature}) -> js::Completion<
                impl ::std::future::Future<Output = js::StatementCompletion<js::Value>> + use<'c>
            > {{
                let _depth = js::Depth::enter()?; {kept}
                Ok(async move {{ self::{name}(coroutine{yields}{passed}).await }})
            }}\n",
        );
    }
}

/// The `null` or `undefined` that the nullable promise `task` is, for an instance.
pub(super) fn nullish_instance(ty: InstanceType, task: &str) -> String {
    format!("{}::from_nullish(&{task}.nullish())", ty.of.nullable())
}

/// The elements of a `Promise.all([…])`.
#[derive(Default)]
struct Parts {
    /// What makes the tasks.
    code: String,
    /// Their variables.
    tasks: Vec<String>,
    /// The types of what they are for.
    types: Vec<Type>,
    /// Those that others may use too.
    held: Vec<String>,
    /// Those of promises that are values, which others may use as well, whether each
    /// can be nullish instead, and what it is for.
    shared: Vec<(String, bool, Type)>,
}

/// How a function that starts another passes on its arguments.
#[derive(Default)]
struct Passing {
    signature: String,
    /// What keeps those that are references.
    kept: String,
    passed: String,
    /// The variables with what is kept.
    owned: Vec<String>,
}

impl Passing {
    /// For parameters of these types.
    fn of(types: &[String]) -> Self {
        let mut all = Self::default();
        for (index, ty) in types.iter().enumerate() {
            let name = format!("argument_{index}");
            let _ = write!(all.signature, "{name}: {ty}, ");
            if ty.starts_with('&') {
                let _ = write!(all.kept, "let {name} = {name}.clone(); ");
                let _ = write!(all.passed, ", &{name}");
                all.owned.push(name);
            } else {
                let _ = write!(all.passed, ", {name}");
            }
        }
        all
    }
}

/// Code for a future with the variables that the collector sees while something awaits it.
fn keeping(future: &str, names: &[String]) -> String {
    let names = names.join(", ");
    format!("js::keeping(&coroutine, {future}, js::variables![{names}])")
}

/// The call of a function without an object that an expression is, and the function's kind.
pub(super) fn called_kind<'e, 'a>(
    analysis: &Analysis,
    it: &'e Expression<'a>,
) -> Option<(&'e CallExpression<'a>, StructId)> {
    let Expression::CallExpression(call) = it.get_inner_expression() else {
        return None;
    };
    let (kind, _) = analysis.called_value(call)?;
    (!call.optional).then_some((call, kind.of))
}

/// The kinds of functions without objects whose calls can be awaited without a promise, though not
/// all return one: some of their functions are async, or only return what such a call gives, as
/// `() => next()` does.
pub(super) fn async_kinds(graph: &Graph<'_>) -> FxHashSet<StructId> {
    let mut kinds = FxHashSet::default();
    let mut passing = Vec::new();
    let mut on_stack = FxHashSet::default();
    for module in &graph.0 {
        let analysis = &module.analysis;
        for (id, function) in analysis.direct.iter().filter(|(_, it)| it.is_value()) {
            let Some(ty) = analysis.structs.types.get(id) else {
                continue;
            };
            if analysis.structs.all[ty.of.0].settles {
                continue;
            }
            if function.is_async() {
                kinds.insert(ty.of);
            } else if let Some(called) = passed_on(module, *id) {
                passing.push((ty.of, called));
            }
        }
        // Those on the stack are closures, which return what they return.
        let parameters = analysis.on_stack.parameters.iter();
        on_stack.extend(parameters.filter_map(|it| analysis.variables[it].ty.structure()));
    }
    while let Some(at) = passing.iter().position(|(_, it)| kinds.contains(it)) {
        kinds.insert(passing.swap_remove(at).0);
    }
    kinds.retain(|it| !on_stack.contains(it));
    kinds
}

/// The kind of the function whose call is all that an arrow function returns.
pub(super) fn passed_on(module: &Module<'_>, function: NodeId) -> Option<StructId> {
    let AstKind::ArrowFunctionExpression(it) = module.nodes.kind(function) else {
        return None;
    };
    let value = it.body.as_expression().filter(|_| !it.r#async)?;
    Some(called_kind(&module.analysis, value)?.1)
}

/// The async functions whose promises only an `await Promise.all([…])` sees somewhere.
pub(super) fn joined(graph: &Graph<'_>) -> FxHashSet<FunctionPlace> {
    let mut found = FxHashSet::default();
    for (place, module) in graph.0.iter().enumerate() {
        let analysis = &module.analysis;
        let calls = analysis.together.iter();
        let calls = calls
            .chain(analysis.structs.promises.keys())
            .filter(|it| analysis.is_joined(**it));
        found.extend(calls.filter_map(|it| analysis.called(place, *it)));
    }
    found
}

/// The generators that a loop goes through.
pub(super) fn looped(graph: &Graph<'_>) -> FxHashSet<FunctionPlace> {
    let mut found = FxHashSet::default();
    for (place, module) in graph.0.iter().enumerate() {
        let analysis = &module.analysis;
        let calls = analysis.generating.keys();
        found.extend(calls.filter_map(|it| analysis.called(place, *it)));
    }
    found
}

/// The functions of the program that can await a call of themselves or go through what one yields,
/// directly or through others.
pub(super) fn recursive(graph: &Graph<'_>) -> FxHashSet<FunctionPlace> {
    let mut awaits: FxHashMap<FunctionPlace, Vec<FunctionPlace>> = FxHashMap::default();
    for (place, module) in graph.0.iter().enumerate() {
        let analysis = &module.analysis;
        let functions = analysis.frame_of.iter();
        let functions: FxHashMap<_, _> = functions.map(|(node, frame)| (*frame, *node)).collect();
        let is_generator = |(call, _): &(&NodeId, &FrameId)| {
            let called = analysis.called(place, **call);
            called.is_some_and(|it| graph.0[it.0].analysis.direct[&it.1].is_generator())
        };
        let generating = analysis.generating.iter().filter(is_generator);
        for (call, frame) in analysis.awaited.iter().chain(generating) {
            let Some(&function) = functions.get(&home(&analysis.frames, *frame)) else {
                continue;
            };
            let called = awaits.entry((place, function)).or_default();
            called.extend(analysis.called(place, *call));
            let targets = analysis.dispatches.get(call).into_iter().flatten();
            called.extend(targets.map(|(_, it)| (it.module, it.function)));
        }
    }
    let is_recursive = |function: &&FunctionPlace| {
        let mut seen = FxHashSet::default();
        let mut open = vec![**function];
        while let Some(next) = open.pop() {
            for called in awaits.get(&next).into_iter().flatten() {
                if called == *function {
                    return true;
                }
                if seen.insert(*called) {
                    open.push(*called);
                }
            }
        }
        false
    };
    awaits.keys().filter(is_recursive).copied().collect()
}

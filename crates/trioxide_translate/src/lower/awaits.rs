//! Calls of async functions, and `await` (ECMA-262 §15.8).
//!
//! An async function that is called directly is a Rust `async fn`. If its caller awaits the call,
//! nothing else sees its promise, so it needs none: its code runs as part of the caller's. Other
//! callers start it with a promise.

use std::fmt::Write as _;

use oxc_ast::{
    AstKind,
    ast::{AwaitExpression, CallExpression, Expression},
};
use oxc_syntax::node::NodeId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Ex, Lowerer, expression::returned};
use crate::{
    analysis::{Analysis, Direct, FunctionPlace, Type, home},
    module::{Graph, Module},
    structs::StructId,
};

impl<'a> Lowerer<'_, 'a> {
    pub(super) fn await_expression(&mut self, it: &AwaitExpression<'a>) -> Ex {
        if let Some(call) = self.module.analysis.awaited_call(it) {
            self.awaited.insert(call.node_id.get());
            return self.call(call);
        }
        if let Some((call, kind)) = called_kind(&self.module.analysis, &it.argument)
            && self.names.async_kinds.contains(&kind)
            && let Some(called) = self.call_of_kind(call, "Some(coroutine.handle())")
        {
            return Ex::value(format!("coroutine.call_value({called}).await?"));
        }
        let value = self.expression(&it.argument);
        match value.ty {
            Type::Any | Type::Unknown | Type::Undefined | Type::Instance(_) => {
                Ex::value(format!("coroutine.await_value({}).await?", value.owned()))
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
        if !function.is_coroutine() {
            return returned(function.result(), format!("{path}({arguments})?"));
        }
        if function.is_generator() || !self.awaited.contains(&call) {
            return Ex::value(format!("{path}_start({arguments})?"));
        }
        let mut body = format!("{path}(&coroutine, {arguments})");
        if self.names.recursive.contains(&place) {
            body = format!("::std::boxed::Box::pin({body})");
        }
        let method = match function.returns {
            Type::Any => "call_any",
            _ => "call",
        };
        returned(
            function.result(),
            format!("coroutine.{method}({body}).await?"),
        )
    }

    /// The function that starts an async one with a promise, or makes a generator for the code of
    /// one, given the types of its parameters and whether it has an `await`.
    pub(super) fn starting_function(
        &mut self,
        name: &str,
        public: &str,
        types: &[String],
        function: &Direct,
        suspends: bool,
    ) {
        let returns = function.result();
        // Otherwise a promise can't be for an instance.
        let is_opened = |of: StructId| self.module.analysis.structs.all[of.0].is_opened;
        if returns.structure().is_some_and(|of| !is_opened(of)) {
            return;
        }
        let (mut signature, mut kept, mut passed) = (String::new(), String::new(), String::new());
        for (index, ty) in types.iter().enumerate() {
            let _ = write!(signature, "argument_{index}: {ty}, ");
            if ty.starts_with('&') {
                let _ = write!(kept, "let argument_{index} = argument_{index}.clone(); ");
                let _ = write!(passed, ", &argument_{index}");
            } else {
                let _ = write!(passed, ", argument_{index}");
            }
        }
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
        let result = returned(returns, format!("self::{name}(&coroutine{passed}).await?"));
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
    }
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

/// The kinds of functions without objects whose calls can be awaited without a promise: some of
/// their functions are async, or only return what such a call gives, as `() => next()` does.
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

/// The async functions of the program that can await a call of themselves, directly or through
/// others.
pub(super) fn recursive(graph: &Graph<'_>) -> FxHashSet<FunctionPlace> {
    let mut awaits: FxHashMap<FunctionPlace, Vec<FunctionPlace>> = FxHashMap::default();
    for (place, module) in graph.0.iter().enumerate() {
        let analysis = &module.analysis;
        let functions = analysis.frame_of.iter();
        let functions: FxHashMap<_, _> = functions.map(|(node, frame)| (*frame, *node)).collect();
        for (call, frame) in &analysis.awaited {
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

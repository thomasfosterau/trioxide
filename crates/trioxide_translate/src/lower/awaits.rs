//! Calls of async functions, and `await` (ECMA-262 §15.8).
//!
//! An async function that is called directly is a Rust `async fn`. If its caller awaits the call,
//! nothing else sees its promise, so it needs none: its code runs as part of the caller's. Other
//! callers start it with a promise.

use std::fmt::Write as _;

use oxc_ast::ast::AwaitExpression;
use oxc_syntax::node::NodeId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Ex, Lowerer, expression::returned};
use crate::{
    analysis::{Direct, FunctionPlace, Type, home},
    module::Graph,
    structs::StructId,
};

impl<'a> Lowerer<'_, 'a> {
    pub(super) fn await_expression(&mut self, it: &AwaitExpression<'a>) -> Ex {
        if let Some(call) = self.module.analysis.awaited_call(it) {
            self.awaited.insert(call.node_id.get());
            return self.call(call);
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
        // The caller's state has it once. Passed by value, each function on the way to the one that
        // polls it would have room for it too.
        let body = format!("{path}(&coroutine, {arguments})");
        let body = if self.names.recursive.contains(&place) {
            format!("::std::boxed::Box::pin({body}).as_mut()")
        } else {
            format!("::std::pin::pin!({body})")
        };
        let method = match function.returns {
            Type::Any => "call_any",
            _ => "call",
        };
        returned(
            function.result(),
            // The block ends what the body borrows, which the result may replace.
            format!("{{ coroutine.{method}({body}).await? }}"),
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

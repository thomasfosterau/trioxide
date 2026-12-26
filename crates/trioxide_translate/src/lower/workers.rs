//! How `workers-rs` starts and calls a program that is compiled for Cloudflare Workers.

use std::fmt::Write as _;

use crate::module::Graph;

/// The handlers that a Worker can have.
const HANDLERS: &[&str] = &["email", "fetch", "queue", "scheduled"];

/// The start of the function that evaluates the program's modules, up to its body.
pub fn start() -> &'static str {
    "
    use worker::{
        Env, event, js_sys, wasm_bindgen::{self, JsValue}, wasm_bindgen_futures,
    };

    /// Evaluates the program's modules, once for each isolate.
    #[event(start)]
    fn start() {
        trioxide_host::workers::start(|coroutine| async move {
    "
}

/// The functions that the engine calls. The program may have any handler that it names, as what it
/// exports by default can be the result of a call.
pub fn handlers(graph: &Graph<'_>) -> String {
    let mut functions = String::new();
    for name in HANDLERS {
        let mut modules = graph.0.iter().filter(|module| !module.is_library);
        if modules.any(|module| module.source.contains(name)) {
            let _ = write!(
                functions,
                "
                /// Handles an event, as `#[event({name})]` does. That would lose parts of the event
                /// and the answer.
                #[wasm_bindgen::prelude::wasm_bindgen]
                pub async fn {name}(event: JsValue, env: Env, context: JsValue)
                    -> Result<JsValue, JsValue> {{
                    trioxide_host::workers::handle({name:?}, event, env, context).await
                }}
                "
            );
        }
    }
    functions
}

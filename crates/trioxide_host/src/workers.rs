//! The JavaScript around a program that runs as a Cloudflare Worker, and how `workers-rs` calls the
//! program.
//!
//! A program has objects of its own, which the JavaScript engine that runs its module knows
//! nothing of, and the other way round. [`to_program`] and [`to_engine`] turn either side's values
//! into the other's, and [`modules`] has what the program finds of the engine: its globals and
//! `cloudflare:workers`. An object of the engine's is a [`JsValue`] here.

mod classes;
mod engine;
mod modules;
mod proxy;
mod streams;
mod to_engine;
mod to_program;

use std::{cell::RefCell, collections::HashMap, future::Future, rc::Rc};

pub use modules::{crypto, entry, fetch, globals, module, process};
use trioxide_ecma::{self as js, Coroutine, StatementCompletion, Value};
use worker::{
    js_sys::{self, Array, Promise},
    wasm_bindgen::{JsValue, closure::Closure},
    wasm_bindgen_futures::JsFuture,
};

use self::{engine::call_global, to_engine::from_promise};

thread_local! {
    /// The exports of the program's entry.
    static WORKER: RefCell<Value> = const { RefCell::new(Value::Undefined) };
    /// The promise for the end of the program's own evaluation, until something waits for that.
    static STARTED: RefCell<Option<JsValue>> = const { RefCell::new(None) };
    static TIMERS: RefCell<HashMap<u64, JsValue>> = RefCell::default();
}

/// Runs `program`, which lasts as long as the module's instance.
pub fn start<F>(program: impl FnOnce(Coroutine) -> F + 'static)
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    // Otherwise the engine only says that something unreachable was reached.
    std::panic::set_hook(Box::new(|panic| worker::console_error!("{panic}")));
    let started = js::embed(Rc::new(Engine), program);
    let started = js::enter(|| started.and_then(|promise| from_promise(&promise)));
    let started = started
        .unwrap_or_else(|throw| Promise::reject(&JsValue::from(js::inspect(throw.value()))).into());
    STARTED.set(Some(started));
}

/// What the program's entry exports, for the engine: an object with a class or handlers for each
/// name.
pub async fn exports() -> Result<JsValue, JsValue> {
    if let Some(started) = STARTED.take() {
        JsFuture::from(Promise::from(started)).await?;
    }
    js::enter(modules::exported).map_err(engine::to_engine_error)
}

/// The engine as what runs the program.
struct Engine;

impl js::Embedder for Engine {
    fn write(&self, is_error: bool, text: &[u8]) {
        let text = String::from_utf8_lossy(text);
        let text = text.strip_suffix('\n').unwrap_or(&text);
        if is_error {
            worker::console_error!("{text}");
        } else {
            worker::console_log!("{text}");
        }
    }

    fn report(&self, error: &Value) {
        worker::console_error!("Uncaught {}", js::inspect(error));
    }

    fn set_timer(&self, id: u64, delay: u64) {
        let run = Closure::once_into_js(move || {
            TIMERS.with_borrow_mut(|timers| timers.remove(&id));
            js::run_timer(id);
        });
        #[expect(clippy::cast_precision_loss, reason = "delays are 32-bit integers")]
        let arguments = Array::of2(&run, &JsValue::from(delay as f64));
        if let Ok(timer) = call_global("setTimeout", &arguments) {
            TIMERS.with_borrow_mut(|timers| timers.insert(id, timer));
        }
    }

    fn clear_timer(&self, id: u64) {
        if let Some(timer) = TIMERS.with_borrow_mut(|timers| timers.remove(&id)) {
            let _ = call_global("clearTimeout", &Array::of1(&timer));
        }
    }

    fn random(&self) -> f64 {
        js_sys::Math::random()
    }
}

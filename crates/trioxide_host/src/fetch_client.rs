//! The global `fetch` (Fetch Standard §4 and §5.6), without what only browsers have: a page's
//! origin and so CORS, cookies, the cache and service workers.

mod connection;
mod decode;
mod digest;
mod errors;
mod exchange;
mod opening;
mod referrer;
mod run;
mod schemes;
mod timing;

use std::rc::Rc;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Deferred, Object, Value};

use self::run::Run;
use crate::{
    fetch::{request, response},
    web_streams::readable,
};

/// `internal/fetch/fetch`: makes `fetch` global.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let fetch = js::native_method("fetch", 1, fetch);
        js::define_library_global("fetch", &fetch, Attributes::ALL);
        Object::new()
    });
    Ok(exports.into())
}

fn fetch(call: &Call<'_>) -> Completion {
    let promise = Deferred::new();
    let outcome = promise.promise();
    if let Err(throw) = start(call, &promise) {
        promise.reject(throw.into_value());
    }
    // As many jobs as undici takes, which has another promise around it.
    js::async_function_start(|coroutine| async move { Ok(coroutine.await_value(outcome).await?) })
}

fn start(call: &Call<'_>, promise: &Deferred) -> Completion<()> {
    let request = request::create_from(call)?;
    let body = request.body.get();
    let stream = body.as_ref().map(|it| it.stream.clone());
    let signal = request.own_signal();
    let run = Run::new(request.settings.clone(), body);
    // Without another signal nothing can abort it.
    if !signal.is_undefined() {
        let promise = Deferred::of(&promise.promise());
        let shown = run.shown();
        let stop = {
            let run = Rc::clone(&run);
            move |reason: Value| {
                run.abort(&reason, &shown);
                promise.reject(reason.clone());
                if let Some(stream) = stream.as_ref().filter(|it| it.is_readable())
                    && !stream.is_locked()
                {
                    let _canceled = readable::cancel(stream, reason);
                }
            }
        };
        if let Some(reason) = js::abort_reason(&signal) {
            stop(reason);
            return Ok(());
        }
        let listener = js::native_closure("", move |call| {
            stop(js::abort_reason(call.this).unwrap_or_default());
            Ok(Value::Undefined)
        });
        js::events::add_value_listener(&signal, js::text!("abort"), listener, true)?;
    }
    let promise = Deferred::of(&promise.promise());
    let done = js::async_function_start(|coroutine| async move {
        match run.run(&coroutine).await {
            Ok((reply, body)) => {
                let response = response::create(reply, true, body);
                promise.resolve(js::face(&response).into());
            }
            Err(reason) => promise.reject(reason),
        }
        Ok(Value::Undefined)
    });
    done.map(drop)
}

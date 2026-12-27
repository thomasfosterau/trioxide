//! The methods that readable streams have in common with iterators: `map`, `filter`, `reduce`…

use std::{cell::RefCell, collections::VecDeque};

use trioxide_ecma::{
    self as js, Abrupt, Call, Completion, Coroutine, Links, StatementCompletion, Value,
};

use super::{
    failures, is_function, is_nullish,
    iterate::{each, from},
};

/// The options that all of them take.
#[derive(Clone)]
struct Options {
    signal: Value,
    /// How many calls of the callback there are at once.
    concurrency: usize,
}

fn options_of(options: &Value) -> Completion<Options> {
    if is_nullish(options) {
        return Ok(Options {
            signal: Value::Undefined,
            concurrency: 1,
        });
    }
    if options.as_object().is_none_or(js::Object::is_callable) {
        return Err(failures::wrong_options(options));
    }
    let signal = js::get_v_at(options, js::site!("signal"))?;
    let given = js::get_v_at(options, js::site!("concurrency"))?;
    if given.is_undefined() {
        return Ok(Options {
            signal,
            concurrency: 1,
        });
    }
    let count = js::to_number(&given)?.floor();
    if count.is_nan() || count < 1.0 {
        return Err(failures::wrong_concurrency(&given));
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is at least 1, and as many as there can be are enough"
    )]
    let concurrency = count as usize;
    Ok(Options {
        signal,
        concurrency,
    })
}

fn count_of(value: &Value) -> Completion<f64> {
    let number = js::to_number(value)?;
    if number.is_nan() {
        return Ok(0.0);
    }
    if number < 0.0 {
        return Err(failures::wrong_count(&number.into()));
    }
    Ok(number.floor())
}

fn check_function(value: &Value, name: &'static str) -> Completion<()> {
    if is_function(value) {
        return Ok(());
    }
    Err(crate::errors::invalid_type(name, "of type function", value))
}

/// Throws if `signal` was aborted. As in Node, only what returns a promise says why.
fn check_signal(signal: &Value, says_why: bool) -> Completion<()> {
    if !is_nullish(signal) && js::to_boolean(&js::get_v_at(signal, js::site!("aborted"))?) {
        let cause = if says_why {
            signal.clone()
        } else {
            Value::Undefined
        };
        return Err(failures::aborted(&cause));
    }
    Ok(())
}

/// Runs `body` for each chunk until `signal` aborts.
async fn each_chunk(
    coroutine: &Coroutine,
    stream: &Value,
    signal: &Value,
    says_why: bool,
    mut body: impl AsyncFnMut(Value) -> StatementCompletion,
) -> StatementCompletion {
    check_signal(signal, says_why)?;
    let chunks = each(coroutine, stream, async |chunk| {
        check_signal(signal, says_why)?;
        body(chunk).await
    });
    js::keeping(coroutine, chunks, js::variables![stream, signal]).await
}

/// What to do with what a callback returned for a chunk.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Keep {
    /// The result is the next chunk.
    Result,
    /// It has the next chunks.
    Results,
    /// The chunk stays if the result is true.
    ChunkIf(bool),
}

/// The calls of a callback that aren't awaited yet, each with its chunk.
#[derive(Default)]
struct Running(RefCell<VecDeque<(Value, Value)>>);

impl Running {
    fn report(&self, links: &mut Links<'_, '_>) {
        for (chunk, result) in &*self.0.borrow() {
            links.any(chunk);
            links.any(result);
        }
    }

    fn take(&self) -> Option<(Value, Value)> {
        self.0.borrow_mut().pop_front()
    }
}

/// `new AbortController()`, or `undefined` in programs without such controllers.
fn abort_controller() -> Completion {
    match js::host_global_at(js::site!("AbortController")) {
        Ok(class) if is_function(&class) => js::evaluate_new(&class, &[], "AbortController"),
        _ => Ok(Value::Undefined),
    }
}

/// Gives `body` what `callback` makes of the chunks, in their order.
async fn each_result(
    coroutine: &Coroutine,
    (stream, callback, options): &(Value, Value, Options),
    keep: Keep,
    mut body: impl AsyncFnMut(Value) -> StatementCompletion,
) -> StatementCompletion {
    let controller = abort_controller()?;
    let signal = if controller.is_undefined() {
        options.signal.clone()
    } else {
        js::get_v_at(&controller, js::site!("signal"))?
    };
    let own: Value = js::object_literal(js::literal![js::key!("signal")], [signal]).into();
    let running = Running::default();
    let mut end_one = async || {
        let Some((chunk, result)) = running.take() else {
            return Ok(());
        };
        let result = coroutine.await_value(result);
        let result = js::keeping(coroutine, result, js::variables![chunk]).await?;
        match keep {
            Keep::Result | Keep::Results => body(result).await,
            Keep::ChunkIf(wanted) if js::to_boolean(&result) == wanted => body(chunk).await,
            Keep::ChunkIf(_) => Ok(()),
        }
    };
    let all = async {
        each_chunk(coroutine, stream, &options.signal, false, async |chunk| {
            let call = || js::call(callback, &Value::Undefined, &[chunk.clone(), own.clone()]);
            let result = js::async_function_run(async { call() })?;
            js::set_handled(&result);
            let count = {
                let mut running = running.0.borrow_mut();
                running.push_back((chunk, result));
                running.len()
            };
            if count >= options.concurrency {
                end_one().await?;
            }
            Ok(())
        })
        .await?;
        while !running.0.borrow().is_empty() {
            end_one().await?;
        }
        Ok(())
    };
    let kept = |links: &mut Links<'_, '_>| {
        running.report(links);
    };
    let all = js::keeping(coroutine, all, kept);
    let kept = js::variables![stream, callback, own, controller];
    let completion = js::keeping(coroutine, all, kept).await;
    if !controller.is_undefined() {
        js::Method::member(&controller, js::site!("abort"))?.call(&[], "controller.abort")?;
    }
    completion
}

/// A stream of what `callback` makes of the chunks of another.
fn mapped(call: &Call<'_>, keep: Keep) -> Completion {
    check_function(call.borrowed(0), "fn")?;
    let options = options_of(call.borrowed(1))?;
    let given = (call.this.clone(), call.argument(0), options);
    let results = js::async_generator(move |coroutine| async move {
        each_result(&coroutine, &given, keep, async |result| {
            if keep == Keep::Results {
                coroutine.async_yield_delegate(result).await?;
            } else {
                coroutine.async_yield_value(result).await?;
            }
            Ok(())
        })
        .await?;
        Ok(Value::Undefined)
    })?;
    from(&results, &Value::Undefined)
}

/// `readable.map(callback, options)`.
pub(super) fn map(call: &Call<'_>) -> Completion {
    mapped(call, Keep::Result)
}

/// `readable.filter(callback, options)`.
pub(super) fn filter(call: &Call<'_>) -> Completion {
    mapped(call, Keep::ChunkIf(true))
}

/// `readable.flatMap(callback, options)`.
pub(super) fn flat_map(call: &Call<'_>) -> Completion {
    mapped(call, Keep::Results)
}

/// `readable.drop(count, options)`.
pub(super) fn drop_chunks(call: &Call<'_>) -> Completion {
    let Options { signal, .. } = options_of(call.borrowed(1))?;
    let mut left = count_of(call.borrowed(0))?;
    let stream = call.this.clone();
    let chunks = js::async_generator(move |coroutine| async move {
        each_chunk(&coroutine, &stream, &signal, false, async |chunk| {
            if left > 0.0 {
                left -= 1.0;
            } else {
                coroutine.async_yield_value(chunk).await?;
            }
            Ok(())
        })
        .await?;
        Ok(Value::Undefined)
    })?;
    from(&chunks, &Value::Undefined)
}

/// `readable.take(count, options)`.
pub(super) fn take(call: &Call<'_>) -> Completion {
    let Options { signal, .. } = options_of(call.borrowed(1))?;
    let mut left = count_of(call.borrowed(0))?;
    let stream = call.this.clone();
    let chunks = js::async_generator(move |coroutine| async move {
        if left <= 0.0 {
            return Ok(Value::Undefined);
        }
        each_chunk(&coroutine, &stream, &signal, false, async |chunk| {
            coroutine.async_yield_value(chunk).await?;
            left -= 1.0;
            if left <= 0.0 {
                return Err(Abrupt::Return(Value::Undefined));
            }
            Ok(())
        })
        .await?;
        Ok(Value::Undefined)
    })?;
    from(&chunks, &Value::Undefined)
}

/// Goes through what `callback` makes of the chunks. The promise gets what `body` returns with,
/// or else `otherwise`.
fn consumed(
    call: &Call<'_>,
    keep: Keep,
    otherwise: Value,
    body: fn(Value) -> StatementCompletion,
) -> Completion {
    let (stream, callback) = (call.this.clone(), call.argument(0));
    let options = call.argument(1);
    js::async_function_start(move |coroutine| async move {
        check_function(&callback, "fn")?;
        let given = (stream, callback, options_of(&options)?);
        each_result(&coroutine, &given, keep, async |result| body(result)).await?;
        Ok(otherwise)
    })
}

/// `readable.forEach(callback, options)`.
pub(super) fn for_each(call: &Call<'_>) -> Completion {
    consumed(call, Keep::Result, Value::Undefined, |_| Ok(()))
}

/// `readable.some(callback, options)`.
pub(super) fn some(call: &Call<'_>) -> Completion {
    consumed(call, Keep::ChunkIf(true), false.into(), |_| {
        Err(Abrupt::Return(true.into()))
    })
}

/// `readable.every(callback, options)`.
pub(super) fn every(call: &Call<'_>) -> Completion {
    consumed(call, Keep::ChunkIf(false), true.into(), |_| {
        Err(Abrupt::Return(false.into()))
    })
}

/// `readable.find(callback, options)`.
pub(super) fn find(call: &Call<'_>) -> Completion {
    consumed(call, Keep::ChunkIf(true), Value::Undefined, |chunk| {
        Err(Abrupt::Return(chunk))
    })
}

/// `readable.toArray(options)`.
pub(super) fn to_array(call: &Call<'_>) -> Completion {
    let (stream, options) = (call.this.clone(), call.argument(0));
    js::async_function_start(move |coroutine| async move {
        let Options { signal, .. } = options_of(&options)?;
        let all = RefCell::new(Vec::new());
        let chunks = each_chunk(&coroutine, &stream, &signal, true, async |chunk| {
            all.borrow_mut().push(chunk);
            Ok(())
        });
        let kept = |links: &mut Links<'_, '_>| all.borrow().iter().for_each(|it| links.any(it));
        js::keeping(&coroutine, chunks, kept).await?;
        Ok(js::create_array_from_list(all.take()).into())
    })
}

/// `readable.reduce(callback, initial, options)`.
pub(super) fn reduce(call: &Call<'_>) -> Completion {
    let (stream, callback) = (call.this.clone(), call.argument(0));
    let first = call.arguments.get(1).cloned();
    let options = call.argument(2);
    js::async_function_start(move |coroutine| async move {
        check_function(&callback, "reducer")?;
        let Options { signal, .. } = options_of(&options)?;
        let value = RefCell::new(first);
        let chunks = each_chunk(&coroutine, &stream, &signal, true, async |chunk| {
            let before = value.borrow().clone();
            let next = if let Some(before) = before {
                let own = js::object_literal(js::literal![js::key!("signal")], [signal.clone()]);
                let arguments = [before, chunk, own.into()];
                let result = js::call(&callback, &Value::Undefined, &arguments)?;
                coroutine.await_value(result).await?
            } else {
                chunk
            };
            let _old = value.replace(Some(next));
            Ok(())
        });
        let kept = |links: &mut Links<'_, '_>| {
            links.any(&callback);
            if let Some(value) = &*value.borrow() {
                links.any(value);
            }
        };
        js::keeping(&coroutine, chunks, kept).await?;
        match value.take() {
            Some(value) => Ok(value),
            None => Err(failures::nothing_to_reduce().into()),
        }
    })
}

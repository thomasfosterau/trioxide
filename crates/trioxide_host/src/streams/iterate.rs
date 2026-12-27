//! Streams as async iterators, and iterators as streams.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{
    self as js, Abrupt, Call, Completion, Coroutine, Cyclic, Deferred, Header, Instance, Links,
    StatementCompletion, Value, ValueLink,
};

use super::{
    failure,
    finished::{Wanted, finished},
    function_of, is_function, is_nullish, listen, shared,
};

/// What wakes a loop that waits for a stream.
#[derive(Default)]
pub(super) struct Wait {
    header: Header,
    waiting: RefCell<Option<Deferred>>,
    /// Whether the stream ended, finished or failed.
    pub(super) is_over: Cell<bool>,
    /// With what, or `undefined`.
    pub(super) error: ValueLink,
}

impl Cyclic for Wait {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        if links.is_visiting() {
            if let Some(waiting) = &*self.waiting.borrow() {
                links.any(&waiting.promise());
            }
        } else {
            let _old = self.waiting.take();
        }
        links.value(&self.error);
    }
}

impl Wait {
    pub(super) fn wake(&self) {
        let waiting = self.waiting.take();
        if let Some(waiting) = waiting {
            waiting.resolve(Value::Undefined);
        }
    }

    /// The promise that [`wake`](Self::wake) resolves next.
    pub(super) fn next(this: &Instance<Self>) -> Value {
        let waiting = Deferred::default();
        let promise = waiting.promise();
        let _old = this.waiting.replace(Some(waiting));
        this.note(&promise);
        promise
    }

    /// A listener that wakes the loop.
    pub(super) fn listener(this: &Instance<Self>) -> Value {
        function_of(&js::key!("wake"), 0, this, |call| {
            let [wait] = call.instances();
            wait.instance::<Self>().wake();
            Ok(Value::Undefined)
        })
    }

    /// Wakes the loop when the stream is over, and says so. Returns what undoes it.
    pub(super) fn until_over(
        this: &Instance<Self>,
        stream: &Value,
        wanted: &Wanted<'_>,
    ) -> Completion {
        let callback = function_of(&js::key!("wake"), 1, this, |call| {
            let [wait] = call.instances();
            let wait: &Instance<Self> = wait.instance();
            wait.is_over.set(true);
            wait.link_value(|it| &it.error, call.argument(0));
            wait.wake();
            Ok(Value::Undefined)
        });
        finished(stream, wanted, callback)
    }
}

/// Runs `body` for each value of an iterable, as `for await` does.
pub(super) async fn each(
    coroutine: &Coroutine,
    iterable: &Value,
    mut body: impl AsyncFnMut(Value) -> StatementCompletion,
) -> StatementCompletion {
    let mut iterator = js::get_async_iterator(iterable, "")?;
    loop {
        let next = coroutine.await_value(iterator.start_next()?);
        let result = js::keeping(coroutine, next, js::variables![iterator, iterable]).await?;
        let Some(value) = iterator.complete_next(&result)? else {
            return Ok(());
        };
        let completion = js::keeping(coroutine, body(value), js::variables![iterator]).await;
        iterator.close_after_async(coroutine, completion).await?;
    }
}

/// The chunks of a stream, which it destroys when the loop over them ends early.
pub(super) fn iterate(stream: Value, destroys_on_return: bool) -> Completion {
    js::async_generator(move |coroutine| async move {
        let wait = Instance::new(Wait::default());
        let on_readable = Wait::listener(&wait);
        listen!(&stream, "on", "readable", &on_readable);
        let wanted = Wanted {
            writable: Some(false),
            ..Wanted::default()
        };
        let forget = Wait::until_over(&wait, &stream, &wanted)?;
        let chunks = async {
            loop {
                let is_destroyed = js::get_v_at(&stream, js::site!("destroyed"))?;
                let chunk = if js::to_boolean(&is_destroyed) {
                    Value::Null
                } else {
                    js::Method::member(&stream, js::site!("read"))?.call(&[], "stream.read")?
                };
                if !chunk.is_null() {
                    coroutine.async_yield_value(chunk).await?;
                } else if js::to_boolean(wait.error.peek()) {
                    return Err(Abrupt::Throw(wait.error.get()));
                } else if wait.is_over.get() {
                    return Ok(());
                } else {
                    coroutine.await_value(Wait::next(&wait)).await?;
                }
            }
        };
        let kept = js::variables![stream, wait, on_readable, forget];
        let completion: StatementCompletion = js::keeping(&coroutine, chunks, kept).await;
        let (is_failed, is_over) = match &completion {
            Err(Abrupt::Throw(error)) => (js::to_boolean(error), true),
            _ => (js::to_boolean(wait.error.peek()), wait.is_over.get()),
        };
        let mut destroys = is_failed || destroys_on_return;
        if destroys && is_over {
            let state = js::get_v_at(&stream, js::site!("_readableState"))?;
            destroys = js::to_boolean(&js::get_v_at(&state, js::site!("autoDestroy"))?);
        }
        if destroys {
            js::Method::member(&stream, js::site!("destroy"))?
                .call(&[Value::Null], "stream.destroy")?;
        } else {
            listen!(&stream, "off", "readable", &on_readable);
            js::call(&forget, &Value::Undefined, &[])?;
        }
        completion?;
        Ok(Value::Undefined)
    })
}

/// `readable.iterator(options)`.
pub fn iterator(call: &Call<'_>) -> Completion {
    let options = call.borrowed(0);
    let destroys = is_nullish(options)
        || !js::is_strictly_equal(&js::get_v_at(options, js::site!("destroyOnReturn"))?, false);
    iterate(call.this.clone(), destroys)
}

/// `readable[Symbol.asyncIterator]()`.
pub fn async_iterator(call: &Call<'_>) -> Completion {
    iterate(call.this.clone(), true)
}

/// An iterator that a stream reads from.
struct Source {
    header: Header,
    iterator: ValueLink,
    readable: ValueLink,
    is_async: bool,
    is_reading: Cell<bool>,
}

impl Cyclic for Source {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.value(&self.iterator);
        links.value(&self.readable);
    }
}

impl Source {
    /// Pushes what the iterator has until the stream is full.
    async fn read(this: &Instance<Self>, coroutine: &Coroutine) -> Completion<()> {
        let (iterator, readable) = (this.iterator.get(), this.readable.get());
        loop {
            let mut result =
                js::Method::member(&iterator, js::site!("next"))?.call(&[], "iterator.next")?;
            if this.is_async {
                result = coroutine.await_value(result).await?;
            }
            let mut chunk = js::get_v_at(&result, js::site!("value"))?;
            let is_done = js::to_boolean(&js::get_v_at(&result, js::site!("done"))?);
            let push = |chunk| {
                js::Method::member(&readable, js::site!("push"))?.call(&[chunk], "readable.push")
            };
            if is_done {
                push(Value::Null)?;
                return Ok(());
            }
            if !is_nullish(&chunk) && is_function(&js::get_v_at(&chunk, js::site!("then"))?) {
                chunk = coroutine.await_value(chunk).await?;
            }
            if chunk.is_null() {
                this.is_reading.set(false);
                return Err(failure!("nullChunk")?);
            }
            if !js::to_boolean(&push(chunk)?) {
                this.is_reading.set(false);
                return Ok(());
            }
        }
    }

    /// Lets the iterator know that nothing will be read any more.
    async fn close(this: &Instance<Self>, coroutine: &Coroutine, error: &Value) -> Completion<()> {
        let iterator = this.iterator.get();
        if js::to_boolean(error) && is_function(&js::get_v_at(&iterator, js::site!("throw"))?) {
            let result = js::Method::member(&iterator, js::site!("throw"))?
                .call(std::slice::from_ref(error), "iterator.throw")?;
            let result = coroutine.await_value(result).await?;
            let is_done = js::to_boolean(&js::get_v_at(&result, js::site!("done"))?);
            coroutine
                .await_value(js::get_v_at(&result, js::site!("value"))?)
                .await?;
            if is_done {
                return Ok(());
            }
        }
        if is_function(&js::get_v_at(&iterator, js::site!("return"))?) {
            let result =
                js::Method::member(&iterator, js::site!("return"))?.call(&[], "iterator.return")?;
            let result = coroutine.await_value(result).await?;
            coroutine
                .await_value(js::get_v_at(&result, js::site!("value"))?)
                .await?;
        }
        Ok(())
    }
}

/// Runs an async part of a stream whose promise nothing gets.
pub(super) fn run<F>(body: impl FnOnce(Coroutine) -> F) -> Completion<()>
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    js::async_function_start(body).map(drop)
}

/// `{ objectMode: true, …options }`.
fn with_object_mode(options: &Value) -> Completion<js::Object> {
    let own = js::object_literal(js::literal![js::key!("objectMode")], [true.into()]);
    js::copy_data_properties(&own, options, &[])?;
    Ok(own)
}

fn new_readable(options: js::Object) -> Completion {
    js::evaluate_new(&shared().readable, &[options.into()], "Readable")
}

/// A stream of what `iterable` has.
pub(super) fn from(iterable: &Value, options: &Value) -> Completion {
    if matches!(iterable, Value::String(_)) || is_buffer(iterable)? {
        let own = with_object_mode(options)?;
        let read = js::function_create(
            js::FunctionKind::Method,
            &js::key!("read"),
            0,
            js::captured([], [iterable], []),
            |call| {
                let [chunk] = call.values();
                for chunk in [chunk, &Value::Null] {
                    js::Method::member(call.this, js::site!("push"))?
                        .call(std::slice::from_ref(chunk), "this.push")?;
                }
                Ok(Value::Undefined)
            },
        );
        js::put_value(&own.clone().into(), &js::key!("read"), read.into())?;
        return new_readable(own);
    }
    let method = |key: &js::PropertyKey| {
        if is_nullish(iterable) {
            Ok(Value::Undefined)
        } else {
            js::get_v(iterable, key)
        }
    };
    let mut method_of_it = method(&js::Symbol::async_iterator().into())?;
    let is_async = js::to_boolean(&method_of_it);
    if !is_async {
        method_of_it = method(&js::Symbol::iterator().into())?;
        if !js::to_boolean(&method_of_it) {
            return Err(failure!("notIterable", iterable.clone())?);
        }
    }
    let iterator = js::call(&method_of_it, iterable, &[])?;
    let own = js::object_literal(
        js::literal![js::key!("objectMode"), js::key!("highWaterMark")],
        [true.into(), 1.0.into()],
    );
    js::copy_data_properties(&own, options, &[])?;
    let readable = new_readable(own)?;
    let source = Instance::new(Source {
        header: Header::new(),
        iterator: ValueLink::new(iterator),
        readable: ValueLink::new(readable.clone()),
        is_async,
        is_reading: Cell::new(false),
    });
    let read = function_of(&js::key!("read"), 0, &source, |call| {
        let [source] = call.instances();
        let source: Instance<Source> = source.instance::<Source>().clone();
        if source.is_reading.replace(true) {
            return Ok(Value::Undefined);
        }
        run(move |coroutine| async move {
            let read = Source::read(&source, &coroutine);
            let result = js::keeping(&coroutine, read, js::variables![source]).await;
            if let Err(error) = result {
                js::Method::member(&source.readable.get(), js::site!("destroy"))?
                    .call(&[error.into_value()], "readable.destroy")?;
            }
            Ok(Value::Undefined)
        })?;
        Ok(Value::Undefined)
    });
    let destroy = function_of(&js::key!("destroy"), 2, &source, |call| {
        let [source] = call.instances();
        let source: Instance<Source> = source.instance::<Source>().clone();
        let (error, callback) = (call.argument(0), call.argument(1));
        run(move |coroutine| async move {
            let close = Source::close(&source, &coroutine, &error);
            let kept = js::variables![source, error, callback];
            let result = js::keeping(&coroutine, close, kept).await;
            let reason = match result {
                Err(reason) if js::to_boolean(reason.value()) => reason.into_value(),
                _ => error,
            };
            js::next_tick(move || js::call(&callback, &Value::Undefined, &[reason]));
            Ok(Value::Undefined)
        })?;
        Ok(Value::Undefined)
    });
    js::put_value(&readable, &js::key!("_read"), read)?;
    js::put_value(&readable, &js::key!("_destroy"), destroy)?;
    Ok(readable)
}

/// Whether a value is a `Buffer`.
fn is_buffer(value: &Value) -> Completion<bool> {
    if value.as_object().is_none() {
        return Ok(false);
    }
    js::instanceof_operator(value, &shared().buffer)
}

/// `Readable.from(iterable, options)`.
pub fn readable_from(call: &Call<'_>) -> Completion {
    from(call.borrowed(0), call.borrowed(1))
}

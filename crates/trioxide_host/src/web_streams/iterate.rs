//! Reading a stream with `for await`, and `ReadableStream.from` (Streams Standard §4.2.5).

use std::cell::Cell;

use trioxide_ecma::{
    self as js, Attributes, Completion, Cyclic, Deferred, ErrorKind, Header, Instance, Link, Links,
    Nullable, Object, Value, ValueLink,
};

use super::{
    common::{Settled, ended, invalid_state, rejected, resolved},
    readable::{self, Readable, Request, Source, Stream},
    reader,
};
use crate::functions::function_of;

/// What the iterator of a stream keeps.
pub(crate) struct Loop {
    header: Header,
    stream: Link<Readable>,
    prevents_cancel: bool,
    is_released: Cell<bool>,
    is_done: Cell<bool>,
    is_started: Cell<bool>,
    /// What the last call returned, until the next needs not wait for it.
    current: ValueLink,
    /// What `return` was called with.
    returned: ValueLink,
}

impl Cyclic for Loop {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.link(&self.stream);
        links.value(&self.current);
        links.value(&self.returned);
    }
}

/// `ReadableStream.prototype.values`.
pub(super) fn values(stream: &Stream, prevents_cancel: bool) -> Completion {
    reader::lock(stream, false)?;
    let own = Instance::new(Loop {
        header: Header::new(),
        stream: Link::default(),
        prevents_cancel,
        is_released: Cell::default(),
        is_done: Cell::default(),
        is_started: Cell::default(),
        current: ValueLink::default(),
        returned: ValueLink::default(),
    });
    own.start_link(|it| &it.stream, Nullable::of(stream.clone()));
    let iterator = Object::create(Some(js::async_iterator_prototype()));
    let next = function_of(&js::key!("next"), 0, &own, |call| {
        let [own] = call.instances();
        Ok(next(own.instance()))
    });
    let finish = function_of(&js::key!("return"), 1, &own, |call| {
        let [own] = call.instances();
        Ok(finish(own.instance(), call.argument(0)))
    });
    iterator.define_value("next", next, Attributes::ALL);
    iterator.define_value("return", finish, Attributes::ALL);
    let symbol = js::Symbol::async_iterator();
    let itself = js::native_method(symbol.clone(), 0, |call| Ok(call.this.clone()));
    iterator.define_value(symbol, itself, Attributes::ALL);
    Ok(iterator.into())
}

/// Runs `steps` once the last call has settled. `later` is what resolves a promise with its result.
fn follow(
    own: &Instance<Loop>,
    steps: fn(&Instance<Loop>) -> Value,
    later: js::StepCode<Loop>,
) -> Value {
    let current = own.current.get();
    let result = if current.is_undefined() {
        steps(own)
    } else {
        let result = Deferred::new();
        js::when_settled(&current, own, result.promise(), later);
        result.promise()
    };
    own.link_value(|it| &it.current, result.clone());
    result
}

fn next(own: &Instance<Loop>) -> Value {
    // As in Node, the first read waits until the controller has started.
    if !own.is_started.replace(true) {
        own.link_value(|it| &it.current, resolved(Value::Undefined));
    }
    follow(own, next_steps, |own, result, _| {
        Deferred::of(&result).resolve(next_steps(own));
    })
}

fn finish(own: &Instance<Loop>, value: Value) -> Value {
    own.is_started.set(true);
    own.link_value(|it| &it.returned, value);
    follow(own, return_steps, |own, result, _| {
        Deferred::of(&result).resolve(return_steps(own));
    })
}

fn unbound() -> Value {
    rejected(invalid_state("The reader is not bound to a ReadableStream"))
}

fn next_steps(own: &Instance<Loop>) -> Value {
    if own.is_done.get() {
        return resolved(ended(Value::Undefined));
    }
    if own.is_released.get() {
        return unbound();
    }
    let promise = Deferred::new();
    let result = promise.promise();
    let stream = own.stream.get().known();
    readable::read(&stream, Request::Loop(own.clone(), promise));
    result
}

fn return_steps(own: &Instance<Loop>) -> Value {
    let value = own.returned.get();
    if own.is_done.replace(true) {
        return resolved(ended(value));
    }
    if own.is_released.get() {
        return unbound();
    }
    if own.prevents_cancel {
        own.release();
        return resolved(ended(value));
    }
    let canceled = readable::cancel(&own.stream.get().known(), value);
    own.release();
    let result = Deferred::new();
    js::when_settled(&canceled, own, result.promise(), |own, result, outcome| {
        Deferred::of(&result).settle(outcome.map(|_| ended(own.returned.get())));
    });
    result.promise()
}

pub(super) fn chunk(own: &Instance<Loop>, promise: &Deferred, value: Value) {
    own.link_value(|it| &it.current, Value::Undefined);
    promise.resolve(js::create_iter_result_object(value, false));
}

pub(super) fn close(own: &Instance<Loop>, promise: &Deferred) {
    own.link_value(|it| &it.current, Value::Undefined);
    own.is_done.set(true);
    own.release();
    promise.resolve(ended(Value::Undefined));
}

pub(super) fn error(own: &Instance<Loop>, promise: &Deferred, error: Value) {
    own.link_value(|it| &it.current, Value::Undefined);
    own.is_done.set(true);
    own.release();
    promise.reject(error);
}

impl Loop {
    fn release(&self) {
        if !self.is_released.replace(true) {
            reader::release(&self.stream.get().known());
        }
    }
}

/// The iterator that a stream of `ReadableStream.from` reads.
pub(crate) struct Items {
    header: Header,
    iterator: ValueLink,
    next: ValueLink,
}

impl Cyclic for Items {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.value(&self.iterator);
        links.value(&self.next);
    }
}

/// What reads an iterator that isn't asynchronous.
fn delegate_to(inner: Value) -> Completion {
    js::async_generator(|own| async move {
        let iterable = Object::new();
        let code = js::function_create(
            js::FunctionKind::Method,
            &js::key!("[Symbol.iterator]"),
            0,
            js::captured([], [&inner], []),
            |call| {
                let [inner] = call.values();
                Ok(inner.clone())
            },
        );
        let symbol = js::Symbol::iterator();
        iterable.define_value(symbol, code, Attributes::ALL);
        own.async_yield_delegate(iterable.into()).await?;
        Ok(Value::Undefined)
    })
}

/// `ReadableStreamFromIterable`.
pub(super) fn from(iterable: &Value) -> Completion<Stream> {
    let asynchronous = js::get_v(iterable, &js::Symbol::async_iterator().into())?;
    let iterator = if asynchronous.is_nullish() {
        let method = js::get_v(iterable, &js::Symbol::iterator().into())?;
        if method.is_undefined() {
            let message = format!("{} must be iterable", js::inspect(iterable));
            return Err(js::coded_error(
                ErrorKind::Type,
                "ERR_ARG_NOT_ITERABLE",
                &message,
            ));
        }
        match js::call(&method, iterable, &[])? {
            inner @ Value::Object(_) => delegate_to(inner)?,
            other => other,
        }
    } else {
        js::call(&asynchronous, iterable, &[])?
    };
    if !matches!(&iterator, Value::Object(_)) {
        return Err(invalid_state("The iterator method must return an object"));
    }
    let next = js::get_v_at(&iterator, js::site!("next"))?;
    let items = Instance::new(Items {
        header: Header::new(),
        iterator: ValueLink::default(),
        next: ValueLink::default(),
    });
    items.start_link_value(|it| &it.iterator, iterator);
    items.start_link_value(|it| &it.next, next);
    let source = Source::Items(items);
    Ok(readable::create(source, 0.0, Value::Undefined, false))
}

/// What an iterator's promise gave.
fn check_result(outcome: Completion, method: &str) -> Completion {
    let result = outcome?;
    if matches!(&result, Value::Object(_)) {
        return Ok(result);
    }
    let message = format!(
        "The promise returned by the iterator.{method}() method must fulfill with an object"
    );
    Err(invalid_state(&message))
}

pub(super) fn pull(items: &Items, stream: &Stream) -> Settled {
    let start = || {
        let result = js::call(&items.next.get(), &items.iterator.get(), &[])?;
        if !matches!(&result, Value::Object(_)) {
            return Err(invalid_state(
                "The iterator.next() method must return an object",
            ));
        }
        js::promise_of(&result)
    };
    let promise = match start() {
        Ok(promise) => promise,
        Err(throw) => return Settled::Done(Err(throw)),
    };
    let pulled = Deferred::new();
    js::when_settled(
        &promise,
        stream,
        pulled.promise(),
        |stream, pulled, outcome| {
            let took = check_result(outcome, "next").and_then(|result| {
                if js::to_boolean(&js::get_v_at(&result, js::site!("done"))?) {
                    readable::close(stream)
                } else {
                    let value = js::get_v_at(&result, js::site!("value"))?;
                    readable::enqueue(stream, value)
                }
            });
            Deferred::of(&pulled).settle(took.map(|()| Value::Undefined));
        },
    );
    Settled::of(Ok(pulled.promise()))
}

pub(super) fn cancel(items: &Instance<Items>, reason: Value) -> Settled {
    let start = || {
        let iterator = items.iterator.get();
        let finish = js::get_v_at(&iterator, js::site!("return"))?;
        if finish.is_undefined() {
            return Ok(None);
        }
        let result = js::call(&finish, &iterator, &[reason])?;
        js::promise_of(&result).map(Some)
    };
    let promise = match start() {
        Ok(Some(promise)) => promise,
        Ok(None) => return Settled::nothing(),
        Err(throw) => return Settled::Done(Err(throw)),
    };
    let canceled = Deferred::new();
    js::when_settled(
        &promise,
        items,
        canceled.promise(),
        |_, canceled, outcome| {
            let checked = check_result(outcome, "return");
            Deferred::of(&canceled).settle(checked.map(|_| Value::Undefined));
        },
    );
    Settled::of(Ok(canceled.promise()))
}

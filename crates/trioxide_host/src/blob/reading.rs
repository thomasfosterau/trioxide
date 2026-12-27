//! Reading the bytes of blobs. Node reads each part in a job of its own, and has another for what is
//! between two of them.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};

use trioxide_ecma::{
    self as js, Call, Completion, Cyclic, Deferred, Header, Instance, Links, Value,
};

use super::parts::{self, Part, Read};
use crate::{
    functions::function_of,
    web_streams::readable::{self, Source, Stream},
};

/// Makes the result of a method of the bytes.
pub(super) type Finish = fn(Vec<u8>) -> Value;

/// What a blob, or a stream of one, has yet to read.
pub(super) struct Reading {
    header: Header,
    steps: RefCell<VecDeque<Option<Part>>>,
    /// Who waits for the next bytes, or for all.
    waiting: RefCell<Option<Deferred>>,
    bytes: RefCell<Vec<u8>>,
    finish: Cell<Option<Finish>>,
}

impl Cyclic for Reading {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        if let Some(waiting) = &*self.waiting.borrow() {
            links.any(&waiting.promise());
        }
    }
}

impl Reading {
    fn new(parts: &[Part]) -> Instance<Self> {
        let mut steps = VecDeque::new();
        for part in parts {
            if !steps.is_empty() {
                steps.push_back(None);
            }
            steps.push_back(Some(part.clone()));
        }
        Instance::new(Self {
            header: Header::new(),
            steps: RefCell::new(steps),
            waiting: RefCell::default(),
            bytes: RefCell::default(),
            finish: Cell::default(),
        })
    }

    fn wait(&self) -> Value {
        let waiting = Deferred::new();
        let promise = waiting.promise();
        *self.waiting.borrow_mut() = Some(waiting);
        promise
    }

    fn take_waiting(&self) -> Option<Deferred> {
        self.waiting.borrow_mut().take()
    }

    fn settle(&self, outcome: Completion) {
        if let Some(waiting) = self.take_waiting() {
            waiting.settle(outcome);
        }
    }

    /// `blob.stream()`.
    pub fn stream(parts: &[Part]) -> Value {
        let own = Self::new(parts);
        let source = Source::Own {
            pull: function_of(&"pull".into(), 1, &own, pull),
            cancel: function_of(&"cancel".into(), 1, &own, |call| {
                let own = reading_of(call);
                if let Some(waiting) = own.take_waiting() {
                    waiting.reject(call.argument(0));
                }
                Ok(Value::Undefined)
            }),
        };
        js::face(&readable::create(source, 0.0, Value::Undefined, true)).into()
    }
}

/// The reading that a function of [`Reading::stream`] is of.
fn reading_of(call: &Call<'_>) -> Instance<Reading> {
    let [own] = call.instances();
    own.instance::<Reading>().clone()
}

#[expect(clippy::unnecessary_wraps, reason = "as all functions")]
fn pull(call: &Call<'_>) -> Completion {
    let own = reading_of(call);
    let promise = own.wait();
    give_next(&own, call.argument(0), Ok(Value::Undefined));
    Ok(promise)
}

/// Gives a stream the next bytes, until it has enough.
fn give_next(own: &Instance<Reading>, controller: Value, _: Completion) {
    if own.waiting.borrow().is_none() {
        return;
    }
    let stream = readable::controlled_by(&controller).expect("the stream itself calls this");
    let step = own.steps.borrow_mut().pop_front();
    let Some(step) = step else {
        let closed = readable::close(&stream).and_then(|()| readable::respond_to_close(&stream));
        own.settle(closed.map(|()| Value::Undefined));
        return;
    };
    match step.map(|it| it.read()) {
        None => give_more(own, controller),
        Some(Ok(Read::Bytes(bytes))) => given(own, controller, &stream, parts::uint8_array(bytes)),
        Some(Ok(Read::Later(promise))) => {
            js::when_settled(&promise, own, controller, |own, controller, outcome| {
                let stream = readable::controlled_by(&controller).expect("as before");
                match outcome {
                    Ok(bytes) => given(own, controller, &stream, bytes),
                    Err(throw) => own.settle(Err(throw)),
                }
            });
        }
        Some(Err(throw)) => own.settle(Err(throw)),
    }
}

fn given(own: &Instance<Reading>, controller: Value, stream: &Stream, bytes: Value) {
    match readable::enqueue(stream, bytes) {
        Ok(()) => give_more(own, controller),
        Err(throw) => own.settle(Err(throw)),
    }
}

fn give_more(own: &Instance<Reading>, controller: Value) {
    js::when_done(
        Ok(Value::Undefined),
        own,
        controller,
        |own, controller, outcome| {
            let stream = readable::controlled_by(&controller).expect("as before");
            if stream.has_unread() {
                own.settle(outcome);
            } else {
                give_next(own, controller, outcome);
            }
        },
    );
}

/// All bytes of a blob, as a promise of an `ArrayBuffer`, or of what `finish` makes of them.
pub(super) fn read_all(parts: &[Part], size: usize, finish: Option<Finish>) -> Value {
    let own = Reading::new(parts);
    own.bytes.borrow_mut().reserve_exact(size);
    own.finish.set(finish);
    let promise = own.wait();
    read_next(&own, Value::Undefined, Ok(Value::Undefined));
    promise
}

fn read_next(own: &Instance<Reading>, _: Value, _: Completion) {
    let step = own.steps.borrow_mut().pop_front();
    let Some(step) = step else {
        if own.finish.get().is_none() {
            own.settle(Ok(js::array_buffer(own.bytes.take())));
            return;
        }
        // As if this was with `then` on the promise of the bytes.
        js::when_done(
            Ok(Value::Undefined),
            own,
            Value::Undefined,
            |own, _, outcome| {
                let finish = own.finish.get().expect("only runs where there is one");
                own.settle(outcome.map(|_| finish(own.bytes.take())));
            },
        );
        return;
    };
    match step.map(|it| it.read()) {
        None => {}
        Some(Ok(Read::Bytes(bytes))) => own.bytes.borrow_mut().extend(bytes),
        Some(Ok(Read::Later(promise))) => {
            js::when_settled(
                &promise,
                own,
                Value::Undefined,
                |own, _, outcome| match outcome {
                    Ok(bytes) => {
                        js::with_bytes(&bytes, |it| own.bytes.borrow_mut().extend_from_slice(it));
                        read_next(own, Value::Undefined, Ok(Value::Undefined));
                    }
                    Err(throw) => own.settle(Err(throw)),
                },
            );
            return;
        }
        Some(Err(throw)) => {
            own.settle(Err(throw));
            return;
        }
    }
    js::when_done(Ok(Value::Undefined), own, Value::Undefined, read_next);
}

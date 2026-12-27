//! `ReadableStreamPipeTo`.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{
    self as js, Completion, Cyclic, Deferred, Header, Instance, Link, Links, Nullable, Object,
    Throw, Value, ValueLink,
};

use super::{
    common::{invalid_state, resolved},
    readable::{self, Readable, Request, State, Stream},
    reader,
    writable::{self, Writable},
};
use crate::{
    access::{call, get, is},
    functions::function_of,
};

/// What the options of a pipe leave out.
#[derive(Clone, Copy, Default)]
pub(crate) struct Prevented {
    pub(crate) abort: bool,
    pub(crate) cancel: bool,
    pub(crate) close: bool,
}

/// What a pipe does before it ends.
#[derive(Clone, Copy)]
enum Action {
    Nothing,
    AbortDestination,
    CancelSource,
    Close,
    /// What the signal asks for.
    Abort,
}

pub(crate) struct Pipe {
    header: Header,
    source: Link<Readable>,
    destination: Link<Writable>,
    prevented: Prevented,
    signal: ValueLink,
    /// What listens to the signal.
    listener: ValueLink,
    promise: Deferred,
    is_shutting_down: Cell<bool>,
    is_released: Cell<bool>,
    /// What the last write returned, until it has settled.
    write: ValueLink,
    /// How the pipe ends, and what it does before.
    ending: RefCell<(Completion<()>, Action)>,
    /// How many jobs or actions it still waits for.
    left: Cell<usize>,
    /// Whether the last read has finished: whether the source had ended.
    read: Cell<Option<bool>>,
    waits: Cell<bool>,
}

impl Cyclic for Pipe {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.link(&self.source);
        links.link(&self.destination);
        links.value(&self.signal);
        links.value(&self.listener);
        links.any(&self.promise.promise());
        links.value(&self.write);
        if let (Err(throw), _) = &*self.ending.borrow() {
            links.any(throw.value());
        }
    }
}

type Own = Instance<Pipe>;

/// The promise of a pipe between two streams that aren't locked. `signal` can be `undefined`.
pub(crate) fn pipe(
    source: &Stream,
    destination: &writable::Stream,
    prevented: Prevented,
    signal: &Value,
) -> Completion {
    reader::lock(source, false)?;
    writable::lock(destination)?;
    source.is_disturbed.set(true);
    let promise = Deferred::new();
    let result = promise.promise();
    let pipe = Instance::new(Pipe {
        header: Header::new(),
        source: Link::default(),
        destination: Link::default(),
        prevented,
        signal: ValueLink::default(),
        listener: ValueLink::default(),
        promise,
        is_shutting_down: Cell::default(),
        is_released: Cell::default(),
        write: ValueLink::default(),
        ending: RefCell::new((Ok(()), Action::Nothing)),
        left: Cell::default(),
        read: Cell::default(),
        waits: Cell::default(),
    });
    pipe.start_link(|it| &it.source, Nullable::of(source.clone()));
    pipe.start_link(|it| &it.destination, Nullable::of(destination.clone()));
    pipe.start_link_value(|it| &it.signal, signal.clone());
    if !signal.is_undefined() {
        if is!(signal, "aborted") {
            abort(&pipe)?;
            return Ok(result);
        }
        let listener = function_of(&js::key!("abort"), 0, &pipe, |call| {
            let [pipe] = call.instances();
            abort(pipe.instance())?;
            Ok(Value::Undefined)
        });
        pipe.link_value(|it| &it.listener, listener.clone());
        let options = Object::new();
        options.define_value("once", true, js::Attributes::ALL);
        call!(
            signal,
            "addEventListener",
            js::text!("abort"),
            listener,
            options
        );
    }
    step(&pipe);
    watch_source(&pipe, source);
    watch_destination(&pipe, destination);
    if destination.is_closing() || destination.is_closed() {
        let error = invalid_state("Destination WritableStream is closed");
        let action = unless(prevented.cancel, Action::CancelSource);
        shut_down(&pipe, Err(error), action);
    }
    Ok(result)
}

/// Shuts down when the source fails or closes.
fn watch_source(pipe: &Own, source: &Stream) {
    let on_closed: js::StepCode<Pipe> = |pipe, _, outcome| match outcome {
        Ok(_) => {
            let action = unless(pipe.prevented.close, Action::Close);
            shut_down(pipe, Ok(()), action);
        }
        Err(throw) => {
            let action = unless(pipe.prevented.abort, Action::AbortDestination);
            shut_down(pipe, Err(throw), action);
        }
    };
    match source.state.get() {
        State::Readable => {
            if let Some(lock) = &*source.lock.borrow() {
                lock.closed.then(pipe, Value::Undefined, on_closed);
            }
        }
        State::Closed => on_closed(pipe, Value::Undefined, Ok(Value::Undefined)),
        State::Errored => {
            on_closed(pipe, Value::Undefined, Err(Throw::new(source.error.get())));
        }
    }
}

/// Shuts down when the destination fails.
fn watch_destination(pipe: &Own, destination: &writable::Stream) {
    let on_closed: js::StepCode<Pipe> = |pipe, _, outcome| {
        if let Err(throw) = outcome {
            let action = unless(pipe.prevented.cancel, Action::CancelSource);
            shut_down(pipe, Err(throw), action);
        }
    };
    if let Some(error) = destination.stored_error() {
        on_closed(pipe, Value::Undefined, Err(Throw::new(error)));
    } else {
        writable::when_released_or_closed(destination, pipe, on_closed);
    }
}

fn unless(is_prevented: bool, action: Action) -> Action {
    if is_prevented {
        Action::Nothing
    } else {
        action
    }
}

fn abort(pipe: &Own) -> Completion<()> {
    let reason = get!(&pipe.signal.get(), "reason");
    shut_down(pipe, Err(Throw::new(reason)), Action::Abort);
    Ok(())
}

/// One round of the pipe: waits until there is room, reads, and writes what it read.
fn step(pipe: &Own) {
    if pipe.is_shutting_down.get() {
        return;
    }
    let destination = pipe.destination.get().known();
    writable::when_ready(&destination, pipe, |pipe, _, outcome| {
        if outcome.is_err() || pipe.is_released.get() {
            return;
        }
        pipe.read.set(None);
        pipe.waits.set(false);
        readable::read(&pipe.source.get().known(), Request::Pipe(pipe.clone()));
        // The function of the loop returns the promise of the read, which takes one job to follow.
        js::when_done(
            Ok(Value::Undefined),
            pipe,
            Value::Undefined,
            |pipe, _, _| {
                if pipe.read.get().is_some() {
                    go_on(pipe);
                } else {
                    pipe.waits.set(true);
                }
            },
        );
    });
}

/// Starts the next round, two jobs after what was read is there.
fn go_on(pipe: &Own) {
    js::when_done(
        Ok(Value::Undefined),
        pipe,
        Value::Undefined,
        |pipe, _, _| {
            js::when_done(
                Ok(Value::Undefined),
                pipe,
                Value::Undefined,
                |pipe, _, _| {
                    if pipe.read.get() == Some(false) {
                        step(pipe);
                    }
                },
            );
        },
    );
}

pub(super) fn chunk(pipe: &Own, value: Value) {
    let write = writable::write(&pipe.destination.get().known(), value, || {
        !pipe.is_released.get()
    });
    js::set_handled(&write);
    pipe.link_value(|it| &it.write, write);
    was_read(pipe, false);
}

pub(super) fn close(pipe: &Own) {
    was_read(pipe, true);
}

fn was_read(pipe: &Own, has_ended: bool) {
    pipe.read.set(Some(has_ended));
    if pipe.waits.replace(false) {
        go_on(pipe);
    }
}

fn shut_down(pipe: &Own, outcome: Completion<()>, action: Action) {
    if pipe.is_shutting_down.replace(true) {
        return;
    }
    if let Err(throw) = &outcome {
        pipe.note(throw.value());
    }
    *pipe.ending.borrow_mut() = (outcome, action);
    let destination = pipe.destination.get().known();
    if destination.is_writable() && !destination.is_closing() {
        wait_for_writes(pipe);
    } else {
        complete(pipe);
    }
}

/// Waits until nothing is being written, then goes on after one more job for each time that
/// something else was written meanwhile.
fn wait_for_writes(pipe: &Own) {
    let write = match pipe.write.get() {
        Value::Undefined => resolved(Value::Undefined),
        write => write,
    };
    js::when_settled(&write, pipe, write.clone(), |pipe, write, outcome| {
        pipe.left.set(pipe.left.get() + 1);
        let last = pipe.write.get();
        let is_last = last.is_undefined() || js::is_strictly_equal(&last, &write);
        if outcome.is_ok() && !is_last {
            wait_for_writes(pipe);
        } else {
            finish_waiting(pipe, outcome);
        }
    });
}

fn finish_waiting(pipe: &Own, outcome: Completion) {
    js::when_done(outcome, pipe, Value::Undefined, |pipe, _, outcome| {
        pipe.left.set(pipe.left.get() - 1);
        match outcome {
            outcome if pipe.left.get() > 0 => finish_waiting(pipe, outcome),
            Ok(_) => complete(pipe),
            Err(throw) => finalize(pipe, Err(throw)),
        }
    });
}

fn end(pipe: &Own) {
    let outcome = std::mem::replace(&mut pipe.ending.borrow_mut().0, Ok(()));
    finalize(pipe, outcome);
}

/// Does what the pipe has to do before it ends, then ends it.
fn complete(pipe: &Own) {
    let source = pipe.source.get().known();
    let destination = pipe.destination.get().known();
    let (reason, action) = {
        let ending = pipe.ending.borrow();
        let reason = ending.0.as_ref().err().map(|throw| throw.value().clone());
        (reason.unwrap_or_default(), ending.1)
    };
    let done = match action {
        Action::Nothing => {
            end(pipe);
            return;
        }
        Action::AbortDestination => writable::abort(&destination, reason),
        Action::CancelSource => readable::cancel(&source, reason),
        Action::Close => writable::close_unless_closed(&destination),
        Action::Abort => {
            let mut actions = Vec::with_capacity(2);
            if !pipe.prevented.abort {
                actions.push(if destination.is_writable() {
                    writable::abort(&destination, reason.clone())
                } else {
                    resolved(Value::Undefined)
                });
            }
            if !pipe.prevented.cancel {
                actions.push(if source.is_readable() {
                    readable::cancel(&source, reason)
                } else {
                    resolved(Value::Undefined)
                });
            }
            wait_for_all(pipe, &actions)
        }
    };
    js::when_settled(
        &done,
        pipe,
        Value::Undefined,
        |pipe, _, outcome| match outcome {
            Ok(_) => end(pipe),
            Err(throw) => finalize(pipe, Err(throw)),
        },
    );
}

/// `Promise.all(promises)`.
fn wait_for_all(pipe: &Own, promises: &[Value]) -> Value {
    let all = Deferred::new();
    if promises.is_empty() {
        all.resolve(Value::Undefined);
    }
    pipe.left.set(promises.len());
    for promise in promises {
        js::when_settled(promise, pipe, all.promise(), |pipe, all, outcome| {
            pipe.left.set(pipe.left.get() - 1);
            match outcome {
                Ok(_) if pipe.left.get() > 0 => {}
                outcome => Deferred::of(&all).settle(outcome),
            }
        });
    }
    all.promise()
}

fn finalize(pipe: &Own, outcome: Completion<()>) {
    if pipe.is_released.replace(true) {
        return;
    }
    writable::release(&pipe.destination.get().known());
    reader::release(&pipe.source.get().known());
    let listener = pipe.listener.get();
    let forget = || -> Completion<()> {
        if !listener.is_undefined() {
            let signal = pipe.signal.get();
            call!(&signal, "removeEventListener", js::text!("abort"), listener);
        }
        Ok(())
    };
    let outcome = forget().and(outcome);
    pipe.promise.settle(outcome.map(|()| Value::Undefined));
}

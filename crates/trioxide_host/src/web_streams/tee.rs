//! `ReadableStreamTee`. A stream of bytes is read with a default reader, whatever its branches are read
//! with.

use std::cell::Cell;

use trioxide_ecma::{
    self as js, Completion, Cyclic, Deferred, Header, Instance, Link, Links, Nullable, Value,
    ValueLink,
};

use super::{
    bytes,
    common::Settled,
    readable::{self, Readable, Request, Source, Stream},
    reader,
};

pub(crate) struct Tee {
    header: Header,
    stream: Link<Readable>,
    is_of_bytes: bool,
    branches: [Link<Readable>; 2],
    is_canceled: [Cell<bool>; 2],
    reasons: [ValueLink; 2],
    /// Settles once both are canceled, or the stream ends.
    canceled: Deferred,
    is_reading: Cell<bool>,
    reads_again: Cell<bool>,
}

impl Cyclic for Tee {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.link(&self.stream);
        self.branches.iter().for_each(|it| links.link(it));
        self.reasons.iter().for_each(|it| links.value(it));
        links.any(&self.canceled.promise());
    }
}

/// The two branches of a stream.
pub(crate) fn tee(stream: &Stream) -> Completion<[Stream; 2]> {
    reader::lock(stream, false)?;
    let is_of_bytes = stream.bytes.is_some();
    let own = Instance::new(Tee {
        header: Header::new(),
        stream: Link::default(),
        is_of_bytes,
        branches: Default::default(),
        is_canceled: Default::default(),
        reasons: Default::default(),
        canceled: Deferred::new(),
        is_reading: Cell::default(),
        reads_again: Cell::default(),
    });
    own.start_link(|it| &it.stream, Nullable::of(stream.clone()));
    let mark = if is_of_bytes { 0.0 } else { 1.0 };
    let branches = [0, 1].map(|index| {
        let source = Source::Branch(own.clone(), index);
        let branch = readable::create(source, mark, Value::Undefined, is_of_bytes);
        own.link(|it| &it.branches[index], Nullable::of(branch.clone()));
        branch
    });
    if let Some(lock) = &*stream.lock.borrow() {
        lock.closed.then(&own, Value::Undefined, |own, _, outcome| {
            let Err(throw) = outcome else {
                return;
            };
            for branch in &own.branches {
                readable::fail(&branch.get().known(), throw.value().clone());
            }
            own.settle();
        });
    }
    Ok(branches)
}

impl Tee {
    fn settle(&self) {
        if self.is_canceled.iter().any(|it| !it.get()) {
            self.canceled.resolve(Value::Undefined);
        }
    }

    /// The branches that aren't canceled.
    fn open(&self) -> impl Iterator<Item = (usize, Stream)> {
        [0, 1]
            .into_iter()
            .filter(|&index| !self.is_canceled[index].get())
            .map(|index| (index, self.branches[index].get().known()))
    }
}

pub(super) fn pull(own: &Instance<Tee>) {
    if own.is_reading.replace(true) {
        own.reads_again.set(own.is_of_bytes);
        return;
    }
    readable::read(&own.stream.get().known(), Request::Tee(own.clone()));
}

pub(super) fn cancel(own: &Instance<Tee>, index: usize, reason: Value) -> Settled {
    own.is_canceled[index].set(true);
    own.link_value(|it| &it.reasons[index], reason);
    if own.is_canceled[1 - index].get() {
        let reasons = js::create_array_from_list([own.reasons[0].get(), own.reasons[1].get()]);
        let canceled = readable::cancel(&own.stream.get().known(), reasons.into());
        own.canceled.resolve(canceled);
    }
    Settled::Promise(own.canceled.promise())
}

pub(super) fn chunk(own: &Instance<Tee>, value: Value) {
    js::when_done(Ok(Value::Undefined), own, value, |own, value, _| {
        own.reads_again.set(false);
        if !own.is_of_bytes {
            own.is_reading.set(false);
        }
        // Each reader of bytes may change them.
        let copy = own
            .is_of_bytes
            .then(|| js::with_bytes(&value, |bytes| js::create_uint8_array(bytes.to_vec())))
            .flatten();
        let second = copy.map_or_else(|| value.clone(), Value::from);
        for (index, branch) in own.open() {
            let chunk = if index == 0 { &value } else { &second };
            // It can only fail with a function for the size, which a branch doesn't have.
            let _enqueued = readable::enqueue(&branch, chunk.clone());
        }
        own.is_reading.set(false);
        if own.reads_again.get() {
            pull(own);
        }
    });
}

pub(super) fn close(own: &Instance<Tee>) {
    // Node waits here with streams of values.
    if own.is_of_bytes {
        finish(own);
    } else {
        let own = own.clone();
        js::next_tick(move || {
            finish(&own);
            Ok(Value::Undefined)
        });
    }
}

fn finish(own: &Tee) {
    own.is_reading.set(false);
    for (_, branch) in own.open() {
        // A reader that got only a part of an element hears of it from the stream.
        let _closed = readable::close(&branch);
    }
    if own.is_of_bytes {
        for branch in &own.branches {
            let _closed = bytes::respond_to_close(&branch.get().known());
        }
    }
    own.settle();
}

pub(super) fn error(own: &Tee) {
    own.is_reading.set(false);
}

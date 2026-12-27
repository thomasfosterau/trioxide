//! The controller of a stream of bytes (Streams Standard §4.7 and §4.8). Its reader can bring its own
//! buffer (BYOB) for the source to fill.

use std::{cell::RefCell, collections::VecDeque};

use trioxide_ecma::{
    self as js, Call, Completion, ErrorKind, Face, Header, Instance, Link, Links, Nullable, Value,
    ValueLink,
};

use super::{
    common::{
        Class, Member, construct_nothing, faces, invalid_state, invalid_value, record, show_as,
        this,
    },
    readable::{
        Readable, Request, State, Stream, close_stream, controlled_bytes, controller_of,
        desired_size_value, fail, pull_if_needed,
    },
};
use crate::{access::call, errors::invalid_type};

pub(super) const VIEWS: &str = "an instance of Buffer, TypedArray, or DataView";

/// A part of a buffer in the queue.
struct Piece {
    buffer: Value,
    offset: usize,
    length: usize,
}

/// Who a buffer to fill is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    Nobody,
    Bytes,
    Into,
}

/// A buffer to fill: a "pull-into descriptor".
#[derive(Clone)]
struct Pending {
    buffer: Value,
    offset: usize,
    length: usize,
    filled: usize,
    /// How many bytes the reader needs at least.
    least: usize,
    element_size: usize,
    /// The class of what the reader gets.
    view: Value,
    reading: Reading,
}

/// What a stream of bytes has besides what all have.
pub(crate) struct Bytes {
    /// `autoAllocateChunkSize`.
    chunk_size: Value,
    request: RefCell<Option<Instance<ByobRequest>>>,
    /// The buffers to fill, in order.
    pending: RefCell<VecDeque<Pending>>,
    pieces: RefCell<VecDeque<Piece>>,
}

/// What stands behind a `ReadableStreamBYOBRequest`.
struct ByobRequest {
    header: Header,
    face: Face,
    /// The stream, until someone fills the buffer.
    stream: Link<Readable>,
    view: ValueLink,
}

record!(ByobRequest, |_own| &REQUEST_FACES, [view], |this, links| {
    links.link(&this.stream);
});

const REQUEST: &str = "ReadableStreamBYOBRequest";
const CONTROLLER: &str = "ReadableByteStreamController";

thread_local! {
    pub(super) static REQUESTS: Class = Class::new(
        REQUEST,
        0,
        construct_nothing,
        &[
            Member::Get("view", |call| Ok(this::<ByobRequest>(call, REQUEST)?.view.get())),
            Member::Method("respond", 1, |call| {
                let (stream, view) = requested(call)?;
                let (buffer, _, length) = js::viewed_part(&view).expect("the library made it");
                if length == 0 || js::buffer_length(&buffer.into()).unwrap_or(0) == 0 {
                    return Err(invalid_state("Viewed ArrayBuffer is detached"));
                }
                respond(&stream, call.borrowed(0))?;
                Ok(Value::Undefined)
            }),
            Member::Method("respondWithNewView", 1, |call| {
                let (stream, _) = requested(call)?;
                respond_with_new_view(&stream, call.borrowed(0))?;
                Ok(Value::Undefined)
            }),
        ],
        |call| {
            let request = this::<ByobRequest>(call, REQUEST)?;
            let stream = request.stream.get();
            let controller = stream.object().map(controller_of).unwrap_or_default();
            let properties = [("view", request.view.get()), ("controller", controller)];
            show_as(call, REQUEST, properties)
        },
    )
    .tagged(REQUEST);
    pub(super) static CONTROLLERS: Class = Class::new(
        CONTROLLER,
        0,
        construct_nothing,
        &[
            Member::Get("byobRequest", |call| Ok(byob_request(&this_stream(call)?))),
            Member::Get("desiredSize", |call| Ok(desired_size_value(&*this_stream(call)?))),
            Member::Method("close", 0, |call| {
                let stream = this_stream(call)?;
                check_open(&stream)?;
                close(&stream)?;
                Ok(Value::Undefined)
            }),
            Member::Method("enqueue", 1, |call| {
                let stream = this_stream(call)?;
                let chunk = call.borrowed(0);
                let Some((buffer, _, length)) = js::viewed_part(chunk) else {
                    return Err(invalid_type("buffer", VIEWS, chunk));
                };
                if length == 0 || js::buffer_length(&buffer.into()).unwrap_or(0) == 0 {
                    let message = "chunk ArrayBuffer is zero-length or detached";
                    return Err(invalid_state(message));
                }
                check_open(&stream)?;
                enqueue(&stream, chunk)?;
                Ok(Value::Undefined)
            }),
            Member::Method("error", 0, |call| {
                fail(&this_stream(call)?, call.argument(0));
                Ok(Value::Undefined)
            }),
        ],
        |call| {
            this_stream(call)?;
            show_as(call, CONTROLLER, [])
        },
    )
    .tagged(CONTROLLER);
}

faces! { REQUESTS = REQUEST_FACES }

fn this_stream(call: &Call<'_>) -> Completion<Stream> {
    controlled_bytes(call, CONTROLLER)
}

/// The stream that `this` is a request of, and the view it shows.
fn requested(call: &Call<'_>) -> Completion<(Stream, Value)> {
    let request = this::<ByobRequest>(call, REQUEST)?;
    let stream = request.stream.get();
    let stream = stream
        .object()
        .ok_or_else(|| invalid_state("This BYOB request has been invalidated"))?;
    Ok((stream.clone(), request.view.get()))
}

fn check_open(stream: &Stream) -> Completion<()> {
    if stream.is_closing.get() {
        return Err(invalid_state("Controller is already closed"));
    }
    if !stream.is_readable() {
        return Err(invalid_state("ReadableStream is already closed"));
    }
    Ok(())
}

/// A length as a Number.
#[expect(
    clippy::cast_precision_loss,
    reason = "buffers are smaller than 2 ** 53 bytes"
)]
pub(super) const fn number(length: usize) -> f64 {
    length as f64
}

impl Bytes {
    pub(super) fn new(chunk_size: Value) -> Self {
        Self {
            chunk_size,
            request: RefCell::default(),
            pending: RefCell::default(),
            pieces: RefCell::default(),
        }
    }

    pub(super) fn trace(&self, links: &mut Links<'_, '_>) {
        if links.is_visiting() {
            if let Some(request) = &*self.request.borrow() {
                links.instance(request.as_nullable());
            }
            for own in &*self.pending.borrow() {
                links.any(&own.buffer);
                links.any(&own.view);
            }
            self.pieces
                .borrow()
                .iter()
                .for_each(|it| links.any(&it.buffer));
        } else {
            let _old = (self.request.take(), self.pending.take(), self.pieces.take());
        }
    }

    /// Forgets all buffers.
    pub(super) fn clear(&self) {
        self.invalidate();
        let _old = (self.pending.take(), self.pieces.take());
    }

    /// Keeps no buffer for a reader that is gone.
    pub(super) fn release(&self) {
        let mut pending = self.pending.borrow_mut();
        if let Some(first) = pending.front_mut() {
            first.reading = Reading::Nobody;
            pending.truncate(1);
        }
    }

    fn invalidate(&self) {
        if let Some(request) = self.request.take() {
            request.link(|it| &it.stream, Nullable::default());
            request.link_value(|it| &it.view, Value::Null);
        }
    }

    fn first(&self) -> Option<Pending> {
        self.pending.borrow().front().cloned()
    }

    fn take_first(&self) -> Option<Pending> {
        self.pending.borrow_mut().pop_front()
    }

    /// Changes the first buffer to fill.
    fn set_buffer(&self, buffer: Value) {
        if let Some(first) = self.pending.borrow_mut().front_mut() {
            first.buffer = buffer;
        }
    }

    fn has_pending(&self) -> bool {
        !self.pending.borrow().is_empty()
    }
}

fn bytes_of(stream: &Readable) -> &Bytes {
    stream
        .bytes
        .as_ref()
        .expect("only called for streams of bytes")
}

fn byob_request(stream: &Stream) -> Value {
    let bytes = bytes_of(stream);
    if let Some(request) = &*bytes.request.borrow() {
        return js::face(request).into();
    }
    let Some(first) = bytes.first() else {
        return Value::Null;
    };
    let at = first.offset + first.filled;
    let view = js::uint8_part(&first.buffer, at, first.length - first.filled);
    let request = Instance::new(ByobRequest {
        header: Header::new(),
        face: Face::default(),
        stream: Link::default(),
        view: ValueLink::default(),
    });
    request.start_link(|it| &it.stream, Nullable::of(stream.clone()));
    request.start_link_value(|it| &it.view, view);
    let object = js::face(&request).into();
    *bytes.request.borrow_mut() = Some(request);
    stream.note(&object);
    object
}

/// `ReadableByteStreamControllerClose`.
pub(super) fn close(stream: &Stream) -> Completion<()> {
    if !stream.can_close_or_enqueue() {
        return Ok(());
    }
    if stream.total.get() > 0.0 {
        stream.is_closing.set(true);
        return Ok(());
    }
    let first = bytes_of(stream).first();
    if first.is_some_and(|it| !it.filled.is_multiple_of(it.element_size)) {
        let error = invalid_state("Partial read");
        fail(stream, error.value().clone());
        return Err(error);
    }
    stream.end();
    close_stream(stream);
    Ok(())
}

/// Tells a reader that waits with its own buffer that the stream has closed.
pub(super) fn respond_to_close(stream: &Stream) -> Completion<()> {
    if stream.bytes.as_ref().is_some_and(Bytes::has_pending) {
        respond(stream, &0.into())?;
    }
    Ok(())
}

fn add_piece(stream: &Readable, buffer: Value, offset: usize, length: usize) {
    bytes_of(stream).pieces.borrow_mut().push_back(Piece {
        buffer,
        offset,
        length,
    });
    stream.total.set(stream.total.get() + number(length));
}

/// A copy of a part of a buffer.
fn copy_part(buffer: &Value, start: usize, end: usize) -> Value {
    let part = js::with_bytes(buffer, |it| it.get(start..end).unwrap_or(&[]).to_vec());
    js::array_buffer(part.unwrap_or_default())
}

/// Moves what a buffer that nobody reads into has to the queue.
fn enqueue_detached(stream: &Readable) {
    if let Some(first) = bytes_of(stream).take_first()
        && first.filled > 0
    {
        let end = first.offset + first.filled;
        add_piece(
            stream,
            copy_part(&first.buffer, first.offset, end),
            0,
            first.filled,
        );
    }
}

/// `ReadableByteStreamControllerEnqueue`.
pub(super) fn enqueue(stream: &Stream, chunk: &Value) -> Completion<()> {
    if !stream.can_close_or_enqueue() {
        return Ok(());
    }
    let Some((buffer, offset, length)) = js::viewed_part(chunk) else {
        return Err(invalid_type("buffer", VIEWS, chunk));
    };
    let buffer = js::transfer_buffer(&buffer.into())?;
    let bytes = bytes_of(stream);
    if let Some(first) = bytes.first() {
        if js::buffer_length(&first.buffer).is_none() {
            return Err(invalid_state("Destination ArrayBuffer is detached"));
        }
        bytes.invalidate();
        bytes.set_buffer(js::transfer_buffer(&first.buffer)?);
        if first.reading == Reading::Nobody {
            enqueue_detached(stream);
        }
    }
    if stream.is_read_into() {
        add_piece(stream, buffer, offset, length);
        for filled in fill_from_queue(stream) {
            commit(stream, &filled)?;
        }
    } else if stream.is_locked() {
        while stream.has_requests() && stream.total.get() > 0.0 {
            if let Some(request) = stream.take_request() {
                request.chunk(dequeue(stream));
            }
        }
        match stream.take_request() {
            Some(request) => {
                let _filled = bytes.take_first();
                request.chunk(js::uint8_part(&buffer, offset, length));
            }
            None => add_piece(stream, buffer, offset, length),
        }
    } else {
        add_piece(stream, buffer, offset, length);
    }
    pull_if_needed(stream);
    Ok(())
}

/// Takes the first piece of the queue, as bytes.
fn dequeue(stream: &Stream) -> Value {
    let piece = bytes_of(stream).pieces.borrow_mut().pop_front();
    let Piece {
        buffer,
        offset,
        length,
    } = piece.expect("the caller has checked that there is one");
    take_from_total(stream, length);
    handle_drain(stream);
    js::uint8_part(&buffer, offset, length)
}

fn take_from_total(stream: &Readable, length: usize) {
    stream
        .total
        .set((stream.total.get() - number(length)).max(0.0));
}

fn handle_drain(stream: &Stream) {
    if stream.total.get() == 0.0 && stream.is_closing.get() {
        stream.end();
        close_stream(stream);
    } else {
        pull_if_needed(stream);
    }
}

/// Gives the first bytes to `request`, or lets it wait.
pub(super) fn pull(stream: &Stream, request: Request) {
    if stream.total.get() > 0.0 {
        request.chunk(dequeue(stream));
        return;
    }
    let bytes = bytes_of(stream);
    if !bytes.chunk_size.is_undefined() {
        let class = js::host_global_at(js::site!("ArrayBuffer"));
        let size = bytes.chunk_size.clone();
        let made = class.and_then(|class| js::evaluate_new(&class, &[size], "ArrayBuffer"));
        let buffer = match made {
            Ok(buffer) => buffer,
            Err(throw) => {
                request.error(throw.into_value());
                return;
            }
        };
        bytes.pending.borrow_mut().push_back(Pending {
            offset: 0,
            length: js::buffer_length(&buffer).unwrap_or(0),
            buffer,
            filled: 0,
            least: 1,
            element_size: 1,
            view: js::uint8_array_constructor().into(),
            reading: Reading::Bytes,
        });
    }
    stream.add_request(request);
    pull_if_needed(stream);
}

/// `ReadableByteStreamControllerPullInto`. `least` counts elements.
pub(super) fn pull_into(
    stream: &Stream,
    view: &Value,
    least: f64,
    request: Request,
) -> Completion<()> {
    let (buffer, offset, length) = js::viewed_part(view).expect("the caller has checked it");
    let element_size = js::get_v_at(view, js::site!("BYTES_PER_ELEMENT"))?;
    let element_size = js::to_index(&element_size)?.max(1);
    let class = js::get_v_at(view, js::site!("constructor"))?;
    let buffer = match js::transfer_buffer(&buffer.into()) {
        Ok(buffer) => buffer,
        Err(throw) => {
            request.error(throw.into_value());
            return Ok(());
        }
    };
    let mut own = Pending {
        buffer,
        offset,
        length,
        filled: 0,
        least: js::to_index(&least.into())? * element_size,
        element_size,
        view: class,
        reading: Reading::Into,
    };
    let bytes = bytes_of(stream);
    if !bytes.has_pending() {
        if stream.state.get() == State::Closed {
            request.close(view_of(&own, 0)?);
            return Ok(());
        }
        if stream.total.get() > 0.0 {
            if fill(stream, &mut own) {
                let filled = to_view(&own)?;
                handle_drain(stream);
                request.chunk(filled);
                return Ok(());
            }
            if stream.is_closing.get() {
                let error = invalid_state("ReadableStream closed").into_value();
                fail(stream, error.clone());
                request.error(error);
                return Ok(());
            }
        }
    }
    let is_first = !bytes.has_pending();
    bytes.pending.borrow_mut().push_back(own);
    stream.add_request(request);
    if is_first {
        pull_if_needed(stream);
    }
    Ok(())
}

/// What the reader gets of a buffer, of the class that its own view had.
fn view_of(own: &Pending, length: usize) -> Completion {
    if let Value::Object(class) = &own.view {
        if *class == js::uint8_array_constructor() {
            return Ok(js::uint8_part(&own.buffer, own.offset, length));
        }
        // `new Buffer` is deprecated.
        if js::get_v(&js::host_global(), &"Buffer".into())?.as_object() == Some(class) {
            return Ok(call!(
                &own.view,
                "from",
                own.buffer.clone(),
                number(own.offset),
                number(length)
            ));
        }
    }
    let count = number(length / own.element_size);
    let arguments = [own.buffer.clone(), number(own.offset).into(), count.into()];
    js::evaluate_new(&own.view, &arguments, "view.constructor")
}

fn to_view(own: &Pending) -> Completion {
    let own = Pending {
        buffer: js::transfer_buffer(&own.buffer)?,
        ..own.clone()
    };
    view_of(&own, own.filled)
}

/// Fills a reader's buffer from the queue. The result is whether it has enough.
fn fill(stream: &Readable, own: &mut Pending) -> bool {
    let mut pieces = bytes_of(stream).pieces.borrow_mut();
    let queued: usize = pieces.iter().map(|it| it.length).sum();
    let most = queued.min(own.length - own.filled);
    let end = own.filled + most;
    let aligned = end - end % own.element_size;
    let is_ready = aligned >= own.least;
    let mut left = if is_ready { aligned - own.filled } else { most };
    while left > 0 {
        let Some(piece) = pieces.front_mut() else {
            break;
        };
        let count = left.min(piece.length);
        let at = own.offset + own.filled;
        js::with_bytes(&piece.buffer, |from| {
            js::with_bytes_mut(&own.buffer, |to| {
                if let (Some(to), Some(from)) = (
                    to.get_mut(at..at + count),
                    from.get(piece.offset..piece.offset + count),
                ) {
                    to.copy_from_slice(from);
                }
            })
        });
        piece.offset += count;
        piece.length -= count;
        if piece.length == 0 {
            pieces.pop_front();
        }
        take_from_total(stream, count);
        own.filled += count;
        left -= count;
    }
    is_ready
}

/// The buffers that the queue has enough for.
fn fill_from_queue(stream: &Readable) -> Vec<Pending> {
    let bytes = bytes_of(stream);
    let mut filled = Vec::new();
    while stream.total.get() > 0.0 {
        let Some(mut first) = bytes.take_first() else {
            break;
        };
        if !fill(stream, &mut first) {
            bytes.pending.borrow_mut().push_front(first);
            break;
        }
        filled.push(first);
    }
    filled
}

fn commit(stream: &Stream, own: &Pending) -> Completion<()> {
    let Some(request) = stream.take_request() else {
        return Ok(());
    };
    let view = to_view(own)?;
    if stream.state.get() != State::Closed {
        request.chunk(view);
    } else if own.reading == Reading::Bytes {
        request.close(Value::Undefined);
    } else {
        request.close(view);
    }
    Ok(())
}

fn respond(stream: &Stream, written: &Value) -> Completion<()> {
    let bytes = bytes_of(stream);
    let Some(first) = bytes.first() else {
        return Ok(());
    };
    let count = js::to_number(written)?;
    let invalid = |kind| {
        let what = "argument 'bytesWritten'";
        Err(invalid_value(kind, what, written, "is invalid"))
    };
    if count.is_nan() || count < 0.0 {
        return invalid(ErrorKind::Type);
    }
    let is_closed = stream.state.get() == State::Closed;
    if is_closed != (count == 0.0) {
        return invalid(ErrorKind::Type);
    }
    if !is_closed && number(first.filled) + count > number(first.length) {
        return invalid(ErrorKind::Range);
    }
    bytes.set_buffer(js::transfer_buffer(&first.buffer)?);
    respond_with(stream, js::to_index(&count.into())?)
}

fn respond_with_new_view(stream: &Stream, view: &Value) -> Completion<()> {
    let Some((buffer, offset, length)) = js::viewed_part(view) else {
        return Err(invalid_type("view", VIEWS, view));
    };
    let buffer = buffer.into();
    let Some(room) = js::buffer_length(&buffer) else {
        return Err(invalid_state("Viewed ArrayBuffer is detached"));
    };
    let bytes = bytes_of(stream);
    let Some(first) = bytes.first() else {
        return Ok(());
    };
    if stream.state.get() == State::Closed {
        if length != 0 {
            return Err(invalid_state("View is not zero-length"));
        }
    } else if length == 0 {
        return Err(invalid_state("View is zero-length"));
    }
    if first.offset + first.filled != offset
        || first.filled + length > first.length
        || js::buffer_length(&first.buffer) != Some(room)
    {
        return Err(invalid_value(
            ErrorKind::Range,
            "argument 'view'",
            view,
            "is invalid",
        ));
    }
    bytes.set_buffer(js::transfer_buffer(&buffer)?);
    respond_with(stream, length)
}

fn respond_with(stream: &Stream, count: usize) -> Completion<()> {
    let bytes = bytes_of(stream);
    bytes.invalidate();
    if stream.state.get() == State::Closed {
        if bytes
            .first()
            .is_some_and(|it| it.reading == Reading::Nobody)
        {
            let _first = bytes.take_first();
        }
        if stream.is_read_into() {
            while stream.has_requests()
                && let Some(own) = bytes.take_first()
            {
                commit(stream, &own)?;
            }
        }
    } else {
        respond_while_readable(stream, count)?;
    }
    pull_if_needed(stream);
    Ok(())
}

fn respond_while_readable(stream: &Stream, count: usize) -> Completion<()> {
    let bytes = bytes_of(stream);
    let Some(mut first) = bytes.take_first() else {
        return Ok(());
    };
    first.filled += count;
    if first.reading == Reading::Nobody {
        bytes.pending.borrow_mut().push_front(first);
        enqueue_detached(stream);
        for filled in fill_from_queue(stream) {
            commit(stream, &filled)?;
        }
        return Ok(());
    }
    if first.filled < first.least {
        bytes.pending.borrow_mut().push_front(first);
        return Ok(());
    }
    let rest = first.filled % first.element_size;
    if rest > 0 {
        let end = first.offset + first.filled;
        add_piece(stream, copy_part(&first.buffer, end - rest, end), 0, rest);
        first.filled -= rest;
    }
    let filled = fill_from_queue(stream);
    commit(stream, &first)?;
    for own in filled {
        commit(stream, &own)?;
    }
    Ok(())
}

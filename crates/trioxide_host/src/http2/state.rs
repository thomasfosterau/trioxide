//! What sessions and streams keep for themselves.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, VecDeque},
};

use trioxide_ecma::{self as js, Completion, Face, Header, Instance, Object, Value, ValueLink};

use super::protocol::session::Session as Protocol;
use crate::hidden::state;

/// Whom to tell that something was written.
pub(crate) enum Waiting {
    /// A stream, about the write that it waits for.
    Stream(Value),
    Function(Value),
}

impl Waiting {
    pub(super) fn value(&self) -> &Value {
        match self {
            Self::Stream(value) | Self::Function(value) => value,
        }
    }
}

/// What the program waits for from the other side: a function, and since when.
pub(super) type Asked = (Value, f64);

/// What `Http2Session` keeps, with what is between the protocol and the connection: when to read,
/// when to write, and whom to tell what happened.
#[derive(Default)]
pub(crate) struct SessionState {
    header: Header,
    face: Face,
    pub(super) is_server: Cell<bool>,
    /// None before there is a connection, and after it.
    pub(super) protocol: RefCell<Option<Protocol>>,
    pub(super) socket: ValueLink,
    /// What the program sees of the socket.
    pub(super) shown_socket: ValueLink,
    /// The program's, as an object of the library's own.
    pub(super) options: ValueLink,
    pub(super) server: ValueLink,
    pub(super) timer: ValueLink,

    pub(super) destroy_code: Cell<u32>,
    pub(super) is_ready: Cell<bool>,
    pub(super) is_closed: Cell<bool>,
    pub(super) is_destroyed: Cell<bool>,
    /// Whether the protocol is there for the session's methods.
    pub(super) is_open: Cell<bool>,
    pub(super) encrypted: Cell<Option<bool>>,
    pub(super) alpn: ValueLink,
    pub(super) goaway_code: Cell<Option<u32>>,
    pub(super) goaway_last: Cell<Option<u32>>,
    pub(super) pending_acks: Cell<u32>,
    pub(super) write_queue: Cell<f64>,
    /// The origins that the other side may answer for, once something asked.
    pub(super) origins: RefCell<Option<Vec<js::JsString>>>,
    pub(crate) most_origins: Cell<f64>,
    pub(super) local_settings: ValueLink,
    pub(super) remote_settings: ValueLink,
    /// The streams that aren't destroyed: those with a number, and those that wait for one.
    pub(super) streams: RefCell<BTreeMap<u32, Value>>,
    pub(super) pending: RefCell<Vec<Value>>,
    /// Requests that wait for the connection.
    pub(crate) requests: RefCell<Vec<Value>>,
    pub(crate) authority: ValueLink,
    pub(crate) scheme: ValueLink,

    /// Whether the protocol has ended, and whether the session waits for its streams to do that.
    pub(super) is_over: Cell<bool>,
    pub(super) is_closing: Cell<bool>,
    /// How often something was sent, and that number when the program last wrote.
    pub(super) sent_count: Cell<u64>,
    pub(super) sent_count_at_write: Cell<u64>,
    pub(super) most_pings: Cell<usize>,
    pub(super) most_settings: Cell<usize>,
    pub(super) most_invalid: Cell<u32>,
    pub(super) most_rejected: Cell<u32>,
    pub(super) invalid_count: Cell<u32>,
    pub(super) rejected_count: Cell<u32>,
    pub(super) pings: RefCell<VecDeque<Asked>>,
    pub(super) settings: RefCell<VecDeque<Asked>>,

    /// Whether the socket is one of ours, which gives and takes bytes without its stream.
    pub(super) is_direct: Cell<bool>,
    /// What arrived and wasn't read yet, from this position in the first.
    pub(super) input: RefCell<VecDeque<Value>>,
    pub(super) offset: Cell<usize>,
    pub(super) is_reading: Cell<bool>,
    pub(super) is_paused: Cell<bool>,
    /// From when output is gathered to when it is sent.
    pub(super) is_sending: Cell<bool>,
    pub(super) is_writing: Cell<bool>,
    /// Whether the socket is being called with output.
    pub(super) is_calling: Cell<bool>,
    pub(super) is_scheduled: Cell<bool>,
    /// How deep in reading and sending this is.
    pub(super) depth: Cell<u32>,
    /// Whether nothing but the event loop called this.
    pub(super) is_at_loop: Cell<bool>,
    /// The streams to reset once something was sent.
    pub(super) resets: RefCell<Vec<Value>>,
    pub(super) writes: RefCell<HashMap<u32, Waiting>>,
    pub(super) last_write: Cell<u32>,
    /// The writes that end with what is being sent.
    pub(super) in_flight: RefCell<Vec<u32>>,
    /// The function to call when that is sent.
    pub(super) on_sent: ValueLink,
    /// Whether the end of the session waits for that, and its error.
    pub(super) is_finishing: Cell<bool>,
    pub(super) close_error: ValueLink,
}

state!(
    SessionState,
    SESSION,
    SESSIONS,
    [
        socket,
        shown_socket,
        options,
        server,
        timer,
        alpn,
        local_settings,
        remote_settings,
        authority,
        scheme,
        on_sent,
        close_error
    ],
    |this, links| {
        if links.is_visiting() {
            this.streams.borrow().values().for_each(|it| links.any(it));
            for list in [&this.pending, &this.requests, &this.resets] {
                list.borrow().iter().for_each(|it| links.any(it));
            }
            for asked in [&this.pings, &this.settings] {
                asked.borrow().iter().for_each(|(it, _)| links.any(it));
            }
            this.input.borrow().iter().for_each(|it| links.any(it));
            let writes = this.writes.borrow();
            writes.values().for_each(|it| links.any(it.value()));
        } else {
            let _old = (
                this.streams.take(),
                [&this.pending, &this.requests, &this.resets].map(RefCell::take),
                [&this.pings, &this.settings].map(RefCell::take),
                this.input.take(),
                this.writes.take(),
            );
        }
    }
);

/// What `Http2Stream` keeps.
#[derive(Default)]
pub(crate) struct StreamState {
    header: Header,
    face: Face,
    pub(super) session: ValueLink,
    /// None until the session gives it one.
    pub(super) id: Cell<Option<u32>>,
    /// Whether the protocol knows of it.
    pub(super) is_open: Cell<bool>,
    pub(super) timer: ValueLink,
    pub(super) did_read: Cell<bool>,
    pub(super) is_closed: Cell<bool>,
    pub(crate) are_headers_sent: Cell<bool>,
    pub(super) is_head_request: Cell<bool>,
    pub(super) is_aborted: Cell<bool>,
    pub(crate) has_trailers: Cell<bool>,
    pub(super) are_trailers_ready: Cell<bool>,
    pub(super) is_reset_later: Cell<bool>,
    pub(super) is_shutdown: Cell<bool>,
    pub(super) end_after_headers: Cell<bool>,
    pub(super) code: Cell<u32>,
    pub(super) write_queue: Cell<f64>,
    /// Whether the program takes what arrives.
    pub(super) is_reading: Cell<bool>,
    /// How much arrived that the other side wasn't told may be followed by more.
    pub(super) unconsumed: Cell<usize>,
    /// Whether nothing more may be written.
    pub(super) is_shut: Cell<bool>,
    pub(super) reset_code: Cell<u32>,

    /// Of the write that is under way: what it still waits for, its length, what went wrong and
    /// whom to tell.
    pub(super) write_left: Cell<u8>,
    pub(super) write_length: Cell<f64>,
    pub(super) write_error: ValueLink,
    pub(super) write_callback: ValueLink,

    pub(crate) sent_headers: ValueLink,
    /// The same as the program gave them, in a list.
    pub(crate) raw_headers: ValueLink,
    pub(super) sent_trailers: ValueLink,
    pub(super) sent_info: ValueLink,
    pub(super) authority: ValueLink,
    pub(super) scheme: ValueLink,
    pub(crate) origin: ValueLink,
    /// Runs functions where the program made the request.
    pub(crate) scope: ValueLink,
    /// The headers of a request that waits for its session, and whether it has no body.
    pub(crate) opening: RefCell<Option<(Vec<super::protocol::hpack::Header>, bool)>>,
    /// The request and the response of a server's stream, and their socket.
    pub(super) request: ValueLink,
    pub(super) response: ValueLink,
    pub(super) shown_socket: ValueLink,
}

state!(
    StreamState,
    STREAM,
    STREAMS,
    [
        session,
        timer,
        write_error,
        write_callback,
        sent_headers,
        raw_headers,
        sent_trailers,
        sent_info,
        authority,
        scheme,
        origin,
        scope,
        request,
        response,
        shown_socket
    ],
    |_this, links| {}
);

/// A session: its object, and what this keeps for it.
#[derive(Clone)]
pub(crate) struct Session {
    pub(crate) object: Value,
    pub(crate) state: Instance<SessionState>,
}

impl Session {
    /// The session that an object is, if it's one.
    pub(crate) fn of(object: &Value) -> Completion<Option<Self>> {
        if object.is_nullish() {
            return Ok(None);
        }
        let site = js::site!(symbol SESSION.with(Clone::clone));
        let state = js::instance_behind::<SessionState>(&js::get_v_at(object, site)?);
        Ok(state.map(|state| Self {
            object: object.clone(),
            state,
        }))
    }

    /// The session whose method is called.
    pub(crate) fn this(object: &Value) -> Completion<Self> {
        Self::of(object)?.ok_or_else(|| js::type_error("The value is not an Http2Session"))
    }
}

/// A stream: its object, and what this keeps for it.
#[derive(Clone)]
pub(crate) struct Stream {
    pub(crate) object: Value,
    pub(crate) state: Instance<StreamState>,
}

impl Stream {
    /// The stream that an object is, if it's one.
    pub(crate) fn of(object: &Value) -> Completion<Option<Self>> {
        let site = js::site!(symbol STREAM.with(Clone::clone));
        let state = js::instance_behind::<StreamState>(&js::get_v_at(object, site)?);
        Ok(state.map(|state| Self {
            object: object.clone(),
            state,
        }))
    }

    /// The stream whose method is called.
    pub(crate) fn this(object: &Value) -> Completion<Self> {
        Self::of(object)?.ok_or_else(|| js::type_error("The value is not an Http2Stream"))
    }

    pub(crate) fn session(&self) -> Completion<Option<Session>> {
        Session::of(self.state.session.peek())
    }
}

/// Runs something in a later turn of the event loop.
pub(crate) fn later(task: impl FnOnce() -> Completion<()> + 'static) {
    js::set_immediate(js::bind_task("Immediate", move || {
        task()?;
        Ok(Value::Undefined)
    }));
}

/// Runs something once the program did what it does now.
pub(crate) fn soon(task: impl FnOnce() -> Completion<()> + 'static) {
    js::next_tick(move || {
        task()?;
        Ok(Value::Undefined)
    });
}

/// A copy of an object's own properties.
pub(crate) fn copy_of(source: &Value) -> Completion<Object> {
    let own = Object::new();
    js::copy_data_properties(&own, source, &[])?;
    Ok(own)
}

/// The same in an object that inherits nothing.
pub(crate) fn bare_copy_of(source: &Value) -> Completion<Object> {
    let own = Object::create(None);
    js::copy_data_properties(&own, source, &[])?;
    Ok(own)
}

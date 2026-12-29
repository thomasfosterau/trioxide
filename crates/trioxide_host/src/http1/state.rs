//! What messages and connections keep for themselves.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};

use trioxide_ecma::{Face, Header, JsString, Value, ValueLink};

use crate::{hidden::state, http::Parser};

/// A header that a message will send.
#[derive(Debug, Clone)]
pub(crate) struct OwnHeader {
    /// Its name in lower case.
    pub(crate) key: JsString,
    pub(crate) name: Value,
    pub(crate) value: Value,
}

/// What an outgoing message keeps.
#[derive(Default)]
pub(crate) struct OutgoingState {
    header: Header,
    face: Face,
    /// What waits for the socket: data, encodings and callbacks.
    pub(crate) waiting: RefCell<Vec<[Value; 3]>>,
    pub(crate) headers: RefCell<Option<Vec<OwnHeader>>>,
    /// Whether the connection ends with the message.
    pub(crate) is_last: Cell<bool>,
    /// Whether the program wrote a `Keep-Alive` header of its own.
    pub(crate) has_keep_alive: Cell<bool>,
    pub(crate) is_connection_removed: Cell<bool>,
    pub(crate) is_length_removed: Cell<bool>,
    pub(crate) is_coding_removed: Cell<bool>,
    pub(crate) bytes_written: Cell<f64>,
    pub(crate) content_length: Cell<Option<f64>>,
    pub(crate) is_bodyless: Cell<bool>,
    pub(crate) trailer: RefCell<String>,
    pub(crate) is_head_sent: Cell<bool>,
    pub(crate) corked: Cell<f64>,
    pub(crate) uncork_pending: Cell<bool>,
    pub(crate) is_closed: Cell<bool>,
    pub(crate) needs_drain: Cell<bool>,
    pub(crate) expects_continue: Cell<bool>,
    pub(crate) is_continue_sent: Cell<bool>,
    pub(crate) errored: ValueLink,
    pub(crate) keep_alive_timeout: Cell<f64>,
    pub(crate) max_requests: Cell<f64>,
    pub(crate) high_water_mark: Cell<f64>,
    /// What the performance timeline is told of a client's request.
    pub(crate) described: ValueLink,
    /// When a request or response began, if something observes that.
    pub(crate) started_at: Cell<Option<f64>>,
}

state!(
    OutgoingState,
    OUTGOING_STATE,
    OUTGOING_STATES,
    [errored, described],
    |this, links| {
        if links.is_visiting() {
            this.waiting
                .borrow()
                .iter()
                .flatten()
                .for_each(|it| links.any(it));
            for header in this.headers.borrow().iter().flatten() {
                links.any(&header.name);
                links.any(&header.value);
            }
        } else {
            let _old = (this.waiting.take(), this.headers.take());
        }
    }
);

/// What a server keeps of a connection: the requests on it and the responses that wait their turn.
#[derive(Default)]
pub(crate) struct Connection {
    header: Header,
    face: Face,
    pub(super) server: ValueLink,
    /// Its number among those of the server.
    pub(super) id: Cell<u64>,
    /// None once the connection isn't the server's any more.
    pub(super) parser: RefCell<Option<Parser>>,
    /// The request being received, or `undefined`.
    pub(super) incoming: ValueLink,
    pub(super) requests: RefCell<VecDeque<Value>>,
    pub(super) waiting: RefCell<VecDeque<Value>>,
    pub(super) request_count: Cell<f64>,
    /// When the request being received started, for the server's timeouts. Not above 0 if none is.
    pub(super) started_at: Cell<f64>,
    pub(super) is_head_complete: Cell<bool>,
    pub(super) is_keep_alive_timeout_set: Cell<bool>,
}

state!(
    Connection,
    CONNECTION,
    CONNECTIONS,
    [server, incoming],
    |this, links| {
        if links.is_visiting() {
            this.requests.borrow().iter().for_each(|it| links.any(it));
            this.waiting.borrow().iter().for_each(|it| links.any(it));
        } else {
            let _old = (this.requests.take(), this.waiting.take());
        }
    }
);

/// What an HTTP server keeps.
#[derive(Default)]
pub(crate) struct Serving {
    header: Header,
    face: Face,
    /// The sockets of its connections.
    pub(super) sockets: RefCell<std::collections::BTreeMap<u64, Value>>,
    pub(super) last_id: Cell<u64>,
    /// The timer that looks for requests which take too long.
    pub(super) checker: ValueLink,
}

state!(Serving, SERVING, SERVINGS, [checker], |this, links| {
    if links.is_visiting() {
        this.sockets.borrow().values().for_each(|it| links.any(it));
    } else {
        let _old = this.sockets.take();
    }
});

/// The state of an outgoing message, if it is one.
macro_rules! outgoing_of {
    ($message:expr) => {
        ::trioxide_ecma::instance_behind::<$crate::http1::state::OutgoingState>(
            &::trioxide_ecma::get_v_at(
                $message,
                ::trioxide_ecma::site!(symbol $crate::http1::state::OUTGOING_STATE.with(Clone::clone)),
            )?,
        )
    };
}

/// The same for a message whose method is called.
macro_rules! own_outgoing {
    ($message:expr) => {
        $crate::http1::state::outgoing_of!($message).ok_or_else(|| {
            ::trioxide_ecma::type_error("The value is not an http.OutgoingMessage")
        })?
    };
}

/// What a server keeps of the connection of a socket.
macro_rules! connection_of {
    ($socket:expr) => {
        ::trioxide_ecma::instance_behind::<$crate::http1::state::Connection>(
            &::trioxide_ecma::get_v_at(
                $socket,
                ::trioxide_ecma::site!(symbol $crate::http1::state::CONNECTION.with(Clone::clone)),
            )?,
        )
    };
}

/// What a server keeps, if it is one of HTTP.
macro_rules! serving_of {
    ($server:expr) => {
        ::trioxide_ecma::instance_behind::<$crate::http1::state::Serving>(
            &::trioxide_ecma::get_v_at(
                $server,
                ::trioxide_ecma::site!(symbol $crate::http1::state::SERVING.with(Clone::clone)),
            )?,
        )
    };
}

pub(crate) use {connection_of, outgoing_of, own_outgoing, serving_of};

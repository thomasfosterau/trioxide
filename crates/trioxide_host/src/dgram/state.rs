//! What sockets keep for themselves.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{Face, Header, Value, ValueLink};

use crate::{
    hidden::state,
    udp::{self, Handle, Outcome},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Binding {
    #[default]
    None,
    Started,
    Bound,
}

/// Whether a socket only talks to one address.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Connecting {
    #[default]
    None,
    Started,
    Done,
}

/// What a socket keeps.
#[derive(Default)]
pub(crate) struct SocketState {
    header: Header,
    face: Face,
    pub(super) handle: RefCell<Option<Rc<Handle>>>,
    pub(super) is_open: Cell<bool>,
    pub(super) is_referenced: Cell<bool>,
    pub(super) is_v4: Cell<bool>,
    pub(super) is_only_v6: Cell<bool>,
    pub(super) reuses_address: Cell<bool>,
    pub(super) reuses_port: Cell<bool>,
    pub(super) binding: Cell<Binding>,
    pub(super) connecting: Cell<Connecting>,
    /// The sizes to set once it's bound, or 0.
    pub(super) receive_size: Cell<f64>,
    pub(super) send_size: Cell<f64>,
    /// `dns.lookup`, or a function of the program's.
    pub(super) lookup: ValueLink,
    /// What to call when it closes, if other processes share it.
    pub(super) on_close: ValueLink,
    /// The callback of `bind`.
    pub(super) on_bound: ValueLink,
    /// Functions for when it's bound.
    pub(super) waiting: RefCell<Option<Vec<Value>>>,
}

state!(
    SocketState,
    SOCKET_STATE,
    SOCKET_STATES,
    [lookup, on_close, on_bound],
    |this, links| {
        if links.is_visiting() {
            let waiting = this.waiting.borrow();
            waiting
                .iter()
                .flatten()
                .for_each(|action| links.any(action));
        } else {
            let _old = this.waiting.take();
        }
    }
);

impl SocketState {
    /// Does something with the system's socket, or fails if there is none.
    pub(super) fn of_handle<T>(&self, act: impl FnOnce(&Handle) -> Outcome<T>) -> Outcome<T> {
        match &*self.handle.borrow() {
            Some(own) => act(own),
            None => Err(udp::not_open()),
        }
    }
}

/// The state of a socket.
macro_rules! socket_state {
    ($socket:expr) => {
        js::instance_behind::<$crate::dgram::state::SocketState>(&js::get_v_at(
            $socket,
            js::site!(symbol $crate::dgram::state::SOCKET_STATE.with(Clone::clone)),
        )?)
        .ok_or_else(|| js::type_error("The value is not a dgram.Socket"))?
    };
}

pub(super) use socket_state;

//! What sockets and servers keep for themselves.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{
    self as js, Attributes, Completion, Cyclic, Face, Faced, FacedClass, Header, Instance, Links,
    Symbol, Value, ValueLink,
};

/// Declares a state that an object keeps under a Symbol, where programs hardly see it.
macro_rules! state {
    ($name:ident, $key:ident, $class:ident, [$($link:ident),*], |$this:ident, $links:ident| $more:block) => {
        thread_local! {
            pub(super) static $key: Symbol = Symbol::new(Some("kState".into()));
            static $class: FacedClass = FacedClass::of_literal(Vec::new());
        }

        impl Cyclic for $name {
            fn header(&self) -> &Header {
                &self.header
            }

            fn trace(&self, $links: &mut Links<'_, '_>) {
                $links.face(&self.face);
                $($links.value(&self.$link);)*
                let $this = self;
                $more
            }
        }

        impl Faced for $name {
            fn face(&self) -> &Face {
                &self.face
            }

            fn class(&self) -> &'static std::thread::LocalKey<FacedClass> {
                &$class
            }

            fn read(_: &Instance<Self>, _: usize) -> Value {
                Value::Undefined
            }

            fn position(&self, _: &[u8]) -> Option<usize> {
                None
            }

            fn write(_: &Instance<Self>, _: usize, _: Value) -> Completion<()> {
                Ok(())
            }

            fn is_assigned(&self, _: usize) -> bool {
                true
            }
        }

        impl $name {
            /// Gives an object a state of its own.
            pub(super) fn put_into(self, object: &Value) -> Instance<Self> {
                let state = Instance::new(self);
                if let Value::Object(object) = object {
                    let key = $key.with(Clone::clone);
                    object.define_value(key, js::face(&state), Attributes::HIDDEN);
                }
                state
            }
        }
    };
}

/// The addresses of both ends of a connection, each as its IP address, port and family.
#[derive(Debug, Clone, Default)]
pub(super) struct Names {
    pub(super) local: [Value; 3],
    pub(super) peer: [Value; 3],
}

/// What a socket keeps.
#[derive(Default)]
pub(crate) struct SocketState {
    header: Header,
    face: Face,
    /// Its number in [`crate::tcp`], or 0.
    pub(super) handle: Cell<u32>,
    pub(super) is_reading: Cell<bool>,
    /// The server that counts it.
    pub(super) server: ValueLink,
    pub(super) timer: ValueLink,
    /// What takes the data that arrives, if the stream doesn't.
    pub(super) consume: ValueLink,
    /// The stream that it's on top of, whose addresses are its own.
    pub(super) inner: ValueLink,
    pub(super) names: RefCell<Option<Names>>,
    /// What to set once it is connected.
    pub(super) no_delay: Cell<bool>,
    pub(super) keep_alive: Cell<Option<f64>>,
    pub(super) is_unreferenced: Cell<bool>,
    /// The number of the attempt to connect that is under way, or 0.
    pub(super) attempt: Cell<u32>,
    pub(super) attempt_timer: ValueLink,
    pub(super) bytes_read: Cell<f64>,
    pub(super) bytes_written: Cell<f64>,
    /// What was written before there was a connection, with its callbacks.
    pub(super) waiting: RefCell<Vec<(Vec<u8>, Value)>>,
}

state!(
    SocketState,
    SOCKET_STATE,
    SOCKET_STATES,
    [server, timer, consume, inner, attempt_timer],
    |this, links| {
        // Addresses are texts and numbers.
        if links.is_visiting() {
            let waiting = this.waiting.borrow();
            waiting.iter().for_each(|(_, callback)| links.any(callback));
        } else {
            let _old = this.waiting.take();
        }
    }
);

/// What a server keeps.
#[derive(Default)]
pub(super) struct ServerState {
    header: Header,
    face: Face,
    /// The number of its listener, the listener of another process, or `undefined`.
    pub(super) handle: ValueLink,
    /// What to call when it closes, if other processes share it.
    pub(super) shared: ValueLink,
    /// What takes its connections, if they aren't for this process.
    pub(super) accept: ValueLink,
    pub(super) is_exclusive: Cell<bool>,
    pub(super) is_only_v6: Cell<bool>,
    pub(super) reuses_port: Cell<bool>,
    pub(super) is_unreferenced: Cell<bool>,
    pub(super) is_listening: Cell<bool>,
}

state!(
    ServerState,
    SERVER_STATE,
    SERVER_STATES,
    [handle, shared, accept],
    |_this, _links| {}
);

/// The state of a socket, if it is one.
macro_rules! state_of {
    ($socket:expr) => {
        js::instance_behind::<$crate::net::state::SocketState>(&js::get_v_at(
            $socket,
            js::site!(symbol $crate::net::state::SOCKET_STATE.with(Clone::clone)),
        )?)
    };
}

/// The state of a server.
macro_rules! server_state {
    ($server:expr) => {
        js::instance_behind::<$crate::net::state::ServerState>(&js::get_v_at(
            $server,
            js::site!(symbol $crate::net::state::SERVER_STATE.with(Clone::clone)),
        )?)
        .ok_or_else(|| js::type_error("The value is not a net.Server"))?
    };
}

pub(super) use {server_state, state_of};

//! What a channel keeps for itself.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{Face, Header, JsString, Value, ValueLink};

use crate::hidden::state;

/// A message with a socket, until the other process says that it has it.
pub(super) struct Unanswered {
    pub(super) text: JsString,
    pub(super) own: Value,
    pub(super) options: Value,
    pub(super) callback: Value,
    pub(super) retries: u32,
}

/// What `process.channel` of either process keeps.
#[derive(Default)]
pub(crate) struct ChannelState {
    header: Header,
    face: Face,
    /// The child or `process`.
    pub(super) target: ValueLink,
    /// What to call at the end.
    pub(super) on_close: ValueLink,
    pub(super) stream: Cell<u32>,
    pub(super) references: Cell<i32>,
    /// Whether the program said itself if the channel keeps it running.
    pub(super) is_explicit: Cell<bool>,
    pub(super) is_open: Cell<bool>,
    /// How much is still to be written.
    pub(super) waiting: Cell<usize>,
    /// The arguments of `_send` for what waits until the other process has the socket that was sent
    /// last.
    pub(super) queue: RefCell<Option<Vec<[Value; 4]>>>,
    pub(super) unanswered: RefCell<Option<Unanswered>>,
    /// The start of a line whose end hasn't arrived.
    pub(super) rest: RefCell<Vec<u8>>,
    /// The number of a socket that came with the message that is arriving.
    pub(super) received: RefCell<Value>,
    /// The sockets of servers that went to the other process, and those that came from it, by the
    /// servers' keys.
    pub(super) sent_sockets: RefCell<Vec<(JsString, Value)>>,
    pub(super) received_sockets: RefCell<Vec<(JsString, Value)>>,
}

state!(
    ChannelState,
    CHANNEL_STATE,
    CHANNEL_STATES,
    [target, on_close],
    |this, links| {
        if links.is_visiting() {
            let queue = this.queue.borrow();
            queue
                .iter()
                .flatten()
                .flatten()
                .for_each(|it| links.any(it));
            if let Some(sent) = &*this.unanswered.borrow() {
                links.any(&sent.own);
                links.any(&sent.options);
                links.any(&sent.callback);
            }
            for lists in [&this.sent_sockets, &this.received_sockets] {
                lists.borrow().iter().for_each(|(_, it)| links.any(it));
            }
        } else {
            let _old = (this.queue.take(), this.unanswered.take());
            let _old = (this.sent_sockets.take(), this.received_sockets.take());
        }
    }
);

/// The state of a channel.
macro_rules! channel_state {
    ($channel:expr) => {
        js::instance_behind::<$crate::ipc::state::ChannelState>(&js::get_v_at(
            $channel,
            js::site!(symbol $crate::ipc::state::CHANNEL_STATE.with(Clone::clone)),
        )?)
        .ok_or_else(|| js::type_error("Illegal invocation"))?
    };
}
pub(super) use channel_state;

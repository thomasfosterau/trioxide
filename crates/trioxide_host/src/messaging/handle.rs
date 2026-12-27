//! What receives messages for a port or a `BroadcastChannel`.

use std::cell::Cell;

use trioxide_ecma::{
    self as js, Completion, Face, Header, Instance, JsString, Link, Nullable, Value, ValueLink,
};

use super::{
    classes,
    end::{End, Letter},
    message_event,
};
use crate::hidden::faced;

thread_local! {
    /// Of a port or a channel: its handle.
    static HANDLE: js::PrivateName = js::PrivateName::new("handle");
}

/// What receives messages for something the program has.
#[derive(Default)]
pub(crate) struct Handle {
    header: Header,
    face: Face,
    pub(super) end: Link<End>,
    /// The port or the channel.
    owner: ValueLink,
    /// The name of a `BroadcastChannel`.
    pub(super) name: Option<JsString>,
    pub(super) is_closed: Cell<bool>,
    /// Whether the handle keeps the program running.
    pub(super) is_referenced: Cell<bool>,
    is_closing: Cell<bool>,
    is_receiving: Cell<bool>,
    /// Whether it is between messages that were there at the same time.
    is_busy: Cell<bool>,
}

faced!(Handle, HANDLES, [owner], |this, links| {
    links.link(&this.end);
});

/// The handle of a port, or of a `BroadcastChannel`.
pub(super) fn handle_of(value: &Value, is_channel: bool) -> Option<Instance<Handle>> {
    let own = HANDLE.with(|name| value.as_object()?.private_field(name))?;
    js::instance_behind::<Handle>(&own).filter(|handle| handle.name.is_some() == is_channel)
}

/// Gives a port or a channel a handle.
pub(super) fn give_handle(
    owner: &js::Object,
    end: Instance<End>,
    name: Option<JsString>,
) -> Instance<Handle> {
    let handle = Instance::new(Handle {
        name,
        ..Handle::default()
    });
    handle.link_value(|it| &it.owner, owner.into());
    end.link(|it| &it.handle, Nullable::of(handle.clone()));
    handle.link(|it| &it.end, Nullable::of(end));
    HANDLE.with(|name| owner.set_private_field(name, js::face(&handle).into()));
    handle
}

/// How a port or a channel says that something happened.
fn tell(
    owner: &Value,
    is_port: bool,
    kind: &str,
    value: &Value,
    ports: &[Value],
) -> Completion<()> {
    if is_port {
        return js::events::dispatch_value(owner, &kind.into(), value, || {
            message_event(kind, value, (kind == "message").then_some(ports))
        });
    }
    let event = message_event(kind, value, None)?;
    dispatch(owner, event)
}

fn dispatch(owner: &Value, event: Value) -> Completion<()> {
    let method = js::Method::member(owner, js::site!("dispatchEvent"))?;
    method.call(&[event], "this.dispatchEvent")?;
    Ok(())
}

impl Handle {
    pub(super) fn is_open(&self) -> bool {
        !self.is_closing.get()
    }

    fn detach(&self) -> Option<Instance<End>> {
        let end = self.end.get().into_object()?;
        end.link(|it| &it.handle, Nullable::default());
        Some(end)
    }
}

/// What a handle does that needs it again later.
pub(crate) trait Receive {
    /// Takes over the end of another handle, which closes.
    fn take(&self, other: &Self);
    /// Makes a task for a message: one that comes while the handle is stopped has none until it
    /// starts.
    fn wake(&self);
    /// Gives the program the next message.
    fn deliver(&self) -> Completion<()>;
    fn start(&self);
    fn stop(&self);
    /// Whether the handle keeps the program running.
    fn reference(&self, is_referenced: bool);
    /// Lets another thread have the end, by its mailbox and that of the other end.
    fn leave(&self) -> [Value; 2];
    fn let_go(&self);
    fn close(&self);
}

impl Receive for Instance<Handle> {
    fn take(&self, other: &Self) {
        let end = other.end.get();
        other.link(|it| &it.end, Nullable::default());
        if let Some(end) = end.object() {
            end.link(|it| &it.handle, Nullable::of(self.clone()));
        }
        self.link(|it| &it.end, end);
        other.close();
        self.wake();
    }

    fn wake(&self) {
        let is_ending = self
            .end
            .get()
            .object()
            .is_some_and(|end| end.is_closed_next());
        if self.is_receiving.get() || is_ending {
            let handle = self.clone();
            js::queue_background_event(move || {
                handle.deliver()?;
                Ok(Value::Undefined)
            });
        }
    }

    fn deliver(&self) -> Completion<()> {
        let Some(end) = self.end.get().into_object() else {
            return Ok(());
        };
        if end.count() == 0 {
            return Ok(());
        }
        if end.is_closed_next() {
            self.close();
            return Ok(());
        }
        if !self.is_receiving.get() {
            return Ok(());
        }
        let letter = end.take();
        self.is_busy.set(end.count() > 0);
        let owner = self.owner.get();
        let is_port = self.name.is_none();
        match letter {
            Ok(Letter { value, ports, .. }) => tell(&owner, is_port, "message", &value, &ports)?,
            // Another thread sent something that this one can't have.
            Err(reason) => tell(&owner, is_port, "messageerror", &reason.into_value(), &[])?,
        }
        let is_ending = self
            .end
            .get()
            .object()
            .is_some_and(|end| end.is_closed_next());
        if !self.is_receiving.get() && is_ending {
            self.wake();
        }
        Ok(())
    }

    fn start(&self) {
        if self.is_closing.get() || self.is_receiving.replace(true) {
            return;
        }
        let count = self.end.get().object().map_or(0, |end| end.count());
        for _ in 0..count {
            self.wake();
        }
    }

    fn stop(&self) {
        self.is_receiving.set(false);
    }

    fn reference(&self, is_referenced: bool) {
        if !self.is_closing.get() && self.is_referenced.replace(is_referenced) != is_referenced {
            js::keep_running(is_referenced);
        }
    }

    fn leave(&self) -> [Value; 2] {
        let Some(end) = self.detach() else {
            return [Value::Undefined, Value::Undefined];
        };
        self.link(|it| &it.end, Nullable::default());
        if let Some(mailbox) = end.mailbox.get() {
            crate::mailbox::leave(mailbox);
        }
        [&end.mailbox, &end.far_mailbox].map(|it| it.get().map_or(Value::Undefined, Value::from))
    }

    fn let_go(&self) {
        if let Some(end) = self.detach() {
            end.close();
        }
        self.link(|it| &it.end, Nullable::default());
    }

    fn close(&self) {
        if self.is_closing.get() {
            return;
        }
        self.reference(false);
        self.is_closing.set(true);
        let end = self.end.get();
        // As in Node, the messages of this turn still arrive if one of them closes the port.
        if !self.is_busy.get() {
            self.let_go();
        }
        let handle = self.clone();
        js::queue_closing(move || {
            handle.is_closed.set(true);
            handle.let_go();
            if handle.name.is_none() {
                let event = js::evaluate_new(&classes()?.close_event.into(), &[], "Event")?;
                dispatch(&handle.owner.get(), event)?;
            }
            if let Some(end) = end.object() {
                end.tell_closed();
            }
            Ok(Value::Undefined)
        });
    }
}

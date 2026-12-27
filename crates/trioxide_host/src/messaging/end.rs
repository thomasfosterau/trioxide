//! The ends of channels, which can move from port to port and to other threads.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
};

use trioxide_ecma::{
    self as js, Completion, Cyclic, Header, Instance, Link, Links, Nullable, Value,
};

use super::handle::{Handle, Receive};
use crate::mailbox::{self, Id};

/// A message, before it goes to another thread.
#[derive(Default)]
pub(crate) struct Letter {
    pub(crate) value: Value,
    /// The ports in it.
    pub(crate) ports: Vec<Value>,
    /// The handles of the ports in it, and of those that its other objects need.
    pub(super) handles: Vec<Instance<Handle>>,
}

enum Waiting {
    Letter(Letter),
    /// The other end was closed.
    Closed,
}

/// One end of a channel. Its messages wait here until the other end moves to another thread: from
/// then on they are in a mailbox, which all threads can reach by its number.
#[derive(Default)]
pub(crate) struct End {
    header: Header,
    messages: RefCell<VecDeque<Waiting>>,
    /// The other end, if that is on this thread.
    pub(super) peer: Link<End>,
    /// The handle that messages are for, until it closes.
    pub(super) handle: Link<Handle>,
    pub(super) mailbox: Cell<Option<Id>>,
    /// The mailbox of the other end.
    pub(super) far_mailbox: Cell<Option<Id>>,
}

impl Cyclic for End {
    fn header(&self) -> &Header {
        &self.header
    }

    fn trace(&self, links: &mut Links<'_, '_>) {
        links.link(&self.peer);
        links.link(&self.handle);
        if !links.is_visiting() {
            drop(self.messages.take());
            return;
        }
        for waiting in &*self.messages.borrow() {
            if let Waiting::Letter(letter) = waiting {
                links.any(&letter.value);
                letter.ports.iter().for_each(|port| links.any(port));
                for handle in &letter.handles {
                    links.instance(&Nullable::of(handle.clone()));
                }
            }
        }
    }
}

/// One end that knows no other.
pub(super) fn new_end() -> Instance<End> {
    Instance::new(End::default())
}

/// Two ends that know each other.
pub(super) fn new_channel() -> (Instance<End>, Instance<End>) {
    let (first, second) = (new_end(), new_end());
    first.link(|it| &it.peer, Nullable::of(second.clone()));
    second.link(|it| &it.peer, Nullable::of(first.clone()));
    (first, second)
}

/// An end that reads a mailbox, and may write to another.
pub(super) fn open_mailbox(mailbox: Id, far: Option<Id>) -> Instance<End> {
    let end = new_end();
    use_mailbox(&end, mailbox, far);
    end
}

fn use_mailbox(end: &Instance<End>, own: Id, far: Option<Id>) {
    end.mailbox.set(Some(own));
    end.far_mailbox.set(far);
    let reader = end.clone();
    mailbox::open(own, far, move || match reader.handle.get().object() {
        Some(handle) => handle.deliver(),
        None => Ok(()),
    });
}

/// Sends a message to a mailbox, with what it needs of the ports in it.
fn post(mailbox: Id, letter: &Letter) -> Completion<()> {
    let ends = prepare_to_leave(&letter.handles)?;
    let ports = js::create_array_from_list(letter.ports.iter().cloned());
    let content = js::create_array_from_list([letter.value.clone(), ports.into()]);
    mailbox::post(mailbox, &content.into(), ends)
}

/// Lets the ends of these handles be sent, and returns the numbers of their mailboxes and of those
/// of the other ends.
pub(super) fn prepare_to_leave(handles: &[Instance<Handle>]) -> Completion<Vec<(Id, Id)>> {
    let mut found = Vec::new();
    for handle in handles {
        let Some(end) = handle.end.get().into_object() else {
            continue;
        };
        move_out(&end)?;
        if let (Some(own), Some(far)) = (end.mailbox.get(), end.far_mailbox.get()) {
            found.push((own, far));
        }
    }
    Ok(found)
}

/// Gives a channel between two ends on this thread mailboxes, for one of them to leave.
fn move_out(end: &Instance<End>) -> Completion<()> {
    if end.mailbox.get().is_some() {
        return Ok(());
    }
    let (own, far) = (mailbox::create(), mailbox::create());
    end.move_messages(own)?;
    match end.peer.get().into_object() {
        Some(peer) => {
            peer.move_messages(far)?;
            peer.link(|it| &it.peer, Nullable::default());
            end.link(|it| &it.peer, Nullable::default());
            use_mailbox(&peer, far, Some(own));
        }
        None => mailbox::close(far),
    }
    use_mailbox(end, own, Some(far));
    Ok(())
}

impl End {
    fn move_messages(&self, mailbox: Id) -> Completion<()> {
        for waiting in self.messages.take() {
            match waiting {
                Waiting::Letter(letter) => post(mailbox, &letter)?,
                Waiting::Closed => mailbox::post_closed(mailbox),
            }
        }
        Ok(())
    }

    /// Whether another end is the one that gets what is sent from this one.
    pub(super) fn is_peer(&self, other: &Instance<End>) -> bool {
        match self.far_mailbox.get() {
            Some(far) => other.mailbox.get() == Some(far),
            None => self.peer.get().object() == Some(other),
        }
    }

    pub(super) fn count(&self) -> usize {
        match self.mailbox.get() {
            Some(mailbox) => mailbox::count(mailbox),
            None => self.messages.borrow().len(),
        }
    }

    /// Whether what waits next is that the other end was closed.
    pub(super) fn is_closed_next(&self) -> bool {
        match self.mailbox.get() {
            Some(mailbox) => mailbox::is_closed_next(mailbox),
            None => matches!(self.messages.borrow().front(), Some(Waiting::Closed)),
        }
    }

    /// The next message. Another thread may have sent something that this one can't have.
    pub(super) fn take(&self) -> Completion<Letter> {
        let Some(mailbox) = self.mailbox.get() else {
            let next = self.messages.borrow_mut().pop_front();
            return Ok(match next {
                Some(Waiting::Letter(letter)) => letter,
                _ => Letter::default(),
            });
        };
        let content = mailbox::take(mailbox)?;
        let mut content = js::create_list_from_array_like(&content)?.into_iter();
        let value = content.next().unwrap_or_default();
        let ports = content.next().unwrap_or_default();
        Ok(Letter {
            value,
            ports: js::create_list_from_array_like(&ports)?,
            handles: Vec::new(),
        })
    }

    /// Gives this end a message.
    pub(super) fn receive(&self, letter: Letter) {
        self.push(Waiting::Letter(letter));
    }

    fn push(&self, waiting: Waiting) {
        if let Some(handle) = self.handle.get().object() {
            self.messages.borrow_mut().push_back(waiting);
            handle.wake();
        }
    }

    /// Sends a message to the other end.
    pub(super) fn send(&self, letter: Letter) -> Completion<()> {
        if let Some(far) = self.far_mailbox.get() {
            return post(far, &letter);
        }
        if let Some(peer) = self.peer.get().object() {
            peer.receive(letter);
        }
        Ok(())
    }

    /// Tells the other end that this one was closed.
    pub(super) fn tell_closed(&self) {
        if let Some(far) = self.far_mailbox.take() {
            mailbox::post_closed(far);
        }
        if let Some(peer) = self.peer.get().object() {
            peer.link(|it| &it.peer, Nullable::default());
            peer.push(Waiting::Closed);
        }
    }

    pub(super) fn close(&self) {
        if let Some(mailbox) = self.mailbox.get() {
            mailbox::close(mailbox);
        }
    }
}

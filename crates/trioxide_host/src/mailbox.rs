//! `native:mailbox`: the queues of message ports whose other end is on another thread.
//!
//! A mailbox has a number, which is what the rest goes by: a port moves to another thread by
//! telling it the numbers of its own mailbox and of its peer's. One belongs to the thread that has
//! opened it last, which is told when a message comes.

use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
};

use trioxide_ecma::{self as js, Call, Completion, Inbox, Message, Value};

type Id = u32;

/// What waits in a mailbox.
enum Letter {
    Message {
        message: Message,
        /// The mailboxes and peers of the ports in it, for when it's never read.
        ports: Vec<Id>,
    },
    /// The other end was closed.
    Closed,
}

struct Mailbox {
    letters: VecDeque<Letter>,
    /// The thread that has it open.
    reader: Option<Arc<Inbox>>,
    /// Where messages from the same port go.
    peer: Option<Id>,
}

#[derive(Default)]
struct Mailboxes {
    open: HashMap<Id, Mailbox>,
    next: Id,
    /// The mailboxes of the `BroadcastChannel`s with each name.
    groups: HashMap<String, Vec<Id>>,
}

static MAILBOXES: LazyLock<Mutex<Mailboxes>> = LazyLock::new(Mutex::default);

thread_local! {
    /// What to call when a message comes, for each mailbox this thread has open.
    static READERS: RefCell<HashMap<Id, Value>> = RefCell::default();
}

fn mailboxes() -> MutexGuard<'static, Mailboxes> {
    MAILBOXES.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Mailboxes {
    fn create(&mut self) -> Id {
        self.next += 1;
        let mailbox = Mailbox {
            letters: VecDeque::new(),
            reader: None,
            peer: None,
        };
        self.open.insert(self.next, mailbox);
        self.next
    }

    /// Delivers a letter, or drops it if the mailbox was closed.
    fn post(&mut self, id: Id, letter: Letter) {
        let Some(mailbox) = self.open.get_mut(&id) else {
            self.discard(letter);
            return;
        };
        mailbox.letters.push_back(letter);
        if let Some(reader) = &mailbox.reader {
            reader.post(move || arrived(id));
        }
    }

    /// Closes the ports in a letter that no one will read.
    fn discard(&mut self, letter: Letter) {
        if let Letter::Message { ports, .. } = letter {
            for &[own, other] in ports.as_chunks::<2>().0 {
                self.close(own);
                self.post(other, Letter::Closed);
            }
        }
    }

    fn close(&mut self, id: Id) {
        if let Some(mailbox) = self.open.remove(&id) {
            for letter in mailbox.letters {
                self.discard(letter);
            }
        }
    }
}

/// Tells the port that a letter came, unless it moved away since.
fn arrived(id: Id) -> Completion {
    match READERS.with_borrow(|readers| readers.get(&id).cloned()) {
        Some(reader) => js::call(&reader, &Value::Undefined, &[]),
        None => Ok(Value::Undefined),
    }
}

/// Closes what this thread still has open, as it ends.
#[cfg(feature = "threads")]
pub(crate) fn close_all() {
    let ids: Vec<Id> = READERS.with_borrow_mut(|readers| readers.drain().map(|it| it.0).collect());
    let mut mailboxes = mailboxes();
    for id in ids {
        let peer = mailboxes.open.get(&id).and_then(|mailbox| mailbox.peer);
        mailboxes.close(id);
        if let Some(peer) = peer {
            mailboxes.post(peer, Letter::Closed);
        }
        for group in mailboxes.groups.values_mut() {
            group.retain(|own| *own != id);
        }
    }
}

fn id(call: &Call<'_>, index: usize) -> Completion<Id> {
    js::to_uint32(&call.argument(index))
}

/// `create_mailbox()`: the number of a new mailbox.
pub fn create_mailbox(_: &Call<'_>) -> Completion {
    Ok(mailboxes().create().into())
}

/// `open_mailbox(id, peer, callback)`: makes this thread the one that reads a mailbox. It calls
/// back for each message that comes from now on. `peer` is where a port sends its messages.
pub fn open_mailbox(call: &Call<'_>) -> Completion {
    let id = id(call, 0)?;
    let peer = match call.argument(1) {
        Value::Undefined => None,
        peer => Some(js::to_uint32(&peer)?),
    };
    let reader = js::inbox();
    if let Some(mailbox) = mailboxes().open.get_mut(&id) {
        mailbox.reader = Some(reader);
        mailbox.peer = peer;
    }
    READERS.with_borrow_mut(|readers| readers.insert(id, call.argument(2)));
    Ok(Value::Undefined)
}

/// `leave_mailbox(id)`: stops reading a mailbox, for another thread to open it.
pub fn leave_mailbox(call: &Call<'_>) -> Completion {
    let id = id(call, 0)?;
    if let Some(mailbox) = mailboxes().open.get_mut(&id) {
        mailbox.reader = None;
    }
    let reader = READERS.with_borrow_mut(|readers| readers.remove(&id));
    drop(reader);
    Ok(Value::Undefined)
}

/// `close_mailbox(id)`: the messages in it, and those that will come, are lost.
pub fn close_mailbox(call: &Call<'_>) -> Completion {
    let id = id(call, 0)?;
    let reader = READERS.with_borrow_mut(|readers| readers.remove(&id));
    drop(reader);
    mailboxes().close(id);
    Ok(Value::Undefined)
}

fn message(call: &Call<'_>) -> Completion<Letter> {
    // What a worker wrote before it sent this gets to its parent first.
    js::flush_output();
    let ports = js::iterable_to_list(&call.argument(2), "")?;
    Ok(Letter::Message {
        message: js::pack(&call.argument(1))?,
        ports: ports.iter().map(js::to_uint32).collect::<Completion<_>>()?,
    })
}

/// `post_message(id, value, ports)`: sends something that was cloned already, and that nothing
/// uses any more. `ports` has the mailbox and the peer of each port in it.
pub fn post_message(call: &Call<'_>) -> Completion {
    let id = id(call, 0)?;
    let letter = message(call)?;
    mailboxes().post(id, letter);
    Ok(Value::Undefined)
}

/// `post_closed(id)`: says that the port that sent messages to this mailbox was closed.
pub fn post_closed(call: &Call<'_>) -> Completion {
    let id = id(call, 0)?;
    mailboxes().post(id, Letter::Closed);
    Ok(Value::Undefined)
}

/// `count_messages(id)`: how many letters are in a mailbox.
pub fn count_messages(call: &Call<'_>) -> Completion {
    let id = id(call, 0)?;
    let count = mailboxes().open.get(&id).map_or(0, |it| it.letters.len());
    Ok(count.into())
}

/// `is_closed_next(id)`: whether the next letter says that the other end was closed.
pub fn is_closed_next(call: &Call<'_>) -> Completion {
    let id = id(call, 0)?;
    let mailboxes = mailboxes();
    let next = mailboxes.open.get(&id).and_then(|it| it.letters.front());
    Ok(matches!(next, Some(Letter::Closed)).into())
}

/// `take_message(id)`: the value of the next letter.
pub fn take_message(call: &Call<'_>) -> Completion {
    let id = id(call, 0)?;
    let letter = mailboxes()
        .open
        .get_mut(&id)
        .and_then(|mailbox| mailbox.letters.pop_front());
    match letter {
        Some(Letter::Message { message, .. }) => message.unpack(),
        _ => Ok(Value::Undefined),
    }
}

/// `join_group(name, id)`: gives a mailbox what is broadcast to `name`, until it's closed with
/// `leave_group`.
pub fn join_group(call: &Call<'_>) -> Completion {
    let name = js::to_string(&call.argument(0))?.to_string();
    let id = id(call, 1)?;
    mailboxes().groups.entry(name).or_default().push(id);
    Ok(Value::Undefined)
}

/// `leave_group(name, id)`.
pub fn leave_group(call: &Call<'_>) -> Completion {
    let name = js::to_string(&call.argument(0))?.to_string();
    let id = id(call, 1)?;
    let mut mailboxes = mailboxes();
    if let Some(group) = mailboxes.groups.get_mut(&name) {
        group.retain(|own| *own != id);
        if group.is_empty() {
            mailboxes.groups.remove(&name);
        }
    }
    Ok(Value::Undefined)
}

/// `broadcast(id, value, ports, name)`: sends a message to every mailbox of a group but `id`.
pub fn broadcast(call: &Call<'_>) -> Completion {
    let id = id(call, 0)?;
    let Letter::Message { message, .. } = message(call)? else {
        return Ok(Value::Undefined);
    };
    let name = js::to_string(&call.argument(3))?.to_string();
    let mut mailboxes = mailboxes();
    let group = mailboxes.groups.get(&name).cloned().unwrap_or_default();
    for member in group.into_iter().filter(|member| *member != id) {
        let letter = Letter::Message {
            message: message.clone(),
            ports: Vec::new(),
        };
        mailboxes.post(member, letter);
    }
    Ok(Value::Undefined)
}

/// `has_threads()`: whether the program can have more than one.
pub fn has_threads(_: &Call<'_>) -> Completion {
    Ok(js::has_workers().into())
}

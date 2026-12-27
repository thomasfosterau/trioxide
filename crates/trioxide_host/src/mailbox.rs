//! The queues of message ports whose other end is on another thread.
//!
//! A mailbox has a number, which is what the rest goes by: a port moves to another thread by
//! telling it the numbers of its own mailbox and of its peer's. One belongs to the thread that has
//! opened it last, which is told when a message comes.

use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    rc::Rc,
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
};

use trioxide_ecma::{self as js, Completion, Inbox, Message, Value};

/// The number of a mailbox.
pub(crate) type Id = u32;

/// What to call when a message comes.
type Reader = Rc<dyn Fn() -> Completion<()>>;

/// What waits in a mailbox.
enum Letter {
    Message {
        message: Message,
        /// The mailboxes and peers of the ports in it, for when it's never read.
        ports: Vec<(Id, Id)>,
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
    static READERS: RefCell<HashMap<Id, Reader>> = RefCell::default();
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
            for (own, other) in ports {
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
    if let Some(reader) = READERS.with_borrow(|readers| readers.get(&id).cloned()) {
        reader()?;
    }
    Ok(Value::Undefined)
}

/// Closes what this thread still has open, as it ends.
#[cfg(feature = "worker_threads")]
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

/// The number of a new mailbox.
pub(crate) fn create() -> Id {
    mailboxes().create()
}

/// Makes this thread the one that reads a mailbox, and calls back for each message that comes from
/// now on. `peer` is where a port sends its messages.
pub(crate) fn open(id: Id, peer: Option<Id>, reader: impl Fn() -> Completion<()> + 'static) {
    let inbox = js::inbox();
    if let Some(mailbox) = mailboxes().open.get_mut(&id) {
        mailbox.reader = Some(inbox);
        mailbox.peer = peer;
    }
    READERS.with_borrow_mut(|readers| readers.insert(id, Rc::new(reader)));
}

/// Stops reading a mailbox, for another thread to open it.
pub(crate) fn leave(id: Id) {
    if let Some(mailbox) = mailboxes().open.get_mut(&id) {
        mailbox.reader = None;
    }
    let reader = READERS.with_borrow_mut(|readers| readers.remove(&id));
    drop(reader);
}

/// Closes a mailbox: the messages in it, and those that will come, are lost.
pub(crate) fn close(id: Id) {
    let reader = READERS.with_borrow_mut(|readers| readers.remove(&id));
    drop(reader);
    mailboxes().close(id);
}

fn letter(value: &Value, ports: Vec<(Id, Id)>) -> Completion<Letter> {
    // What a worker wrote before it sent this gets to its parent first.
    js::flush_output();
    let message = js::pack(value)?;
    Ok(Letter::Message { message, ports })
}

/// Sends something that was cloned already, and that nothing uses any more. `ports` has the mailbox
/// and the peer of each port in it.
pub(crate) fn post(id: Id, value: &Value, ports: Vec<(Id, Id)>) -> Completion<()> {
    let letter = letter(value, ports)?;
    mailboxes().post(id, letter);
    Ok(())
}

/// Says that the port that sent messages to this mailbox was closed.
pub(crate) fn post_closed(id: Id) {
    mailboxes().post(id, Letter::Closed);
}

/// How many letters are in a mailbox.
pub(crate) fn count(id: Id) -> usize {
    mailboxes().open.get(&id).map_or(0, |it| it.letters.len())
}

/// Whether the next letter says that the other end was closed.
pub(crate) fn is_closed_next(id: Id) -> bool {
    let mailboxes = mailboxes();
    let next = mailboxes.open.get(&id).and_then(|it| it.letters.front());
    matches!(next, Some(Letter::Closed))
}

/// The value of the next letter.
pub(crate) fn take(id: Id) -> Completion {
    let letter = mailboxes()
        .open
        .get_mut(&id)
        .and_then(|mailbox| mailbox.letters.pop_front());
    match letter {
        Some(Letter::Message { message, .. }) => message.unpack(),
        _ => Ok(Value::Undefined),
    }
}

/// Gives a mailbox what is broadcast to `name`, until it leaves the group.
pub(crate) fn join_group(name: &str, id: Id) {
    let mut mailboxes = mailboxes();
    mailboxes.groups.entry(name.into()).or_default().push(id);
}

/// Stops what [`join_group`] started.
pub(crate) fn leave_group(name: &str, id: Id) {
    let mut mailboxes = mailboxes();
    if let Some(group) = mailboxes.groups.get_mut(name) {
        group.retain(|own| *own != id);
        if group.is_empty() {
            mailboxes.groups.remove(name);
        }
    }
}

/// Sends a message to every mailbox of a group but `id`.
pub(crate) fn broadcast(id: Id, value: &Value, name: &str) -> Completion<()> {
    let Letter::Message { message, .. } = letter(value, Vec::new())? else {
        return Ok(());
    };
    let mut mailboxes = mailboxes();
    let group = mailboxes.groups.get(name).cloned().unwrap_or_default();
    for member in group.into_iter().filter(|member| *member != id) {
        let letter = Letter::Message {
            message: message.clone(),
            ports: Vec::new(),
        };
        mailboxes.post(member, letter);
    }
    Ok(())
}

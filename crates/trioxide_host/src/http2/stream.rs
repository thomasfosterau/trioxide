//! The streams of a session, and what they have to send.

use std::collections::{BTreeSet, HashMap, VecDeque};

use super::messaging::Message;

/// How large a window may be.
pub(super) const LARGEST_WINDOW: i64 = i32::MAX as i64;

/// The windows of a stream or the connection, in both directions.
#[derive(Clone, Debug)]
pub(super) struct Flow {
    /// How much may be sent.
    pub send: i64,
    /// How much may arrive before the other side has to wait.
    pub local: i64,
    /// How much arrived since the last update of the window.
    pub received: i64,
    /// How much of that was used.
    pub consumed: i64,
    /// By how much the window was made smaller, which updates make up for.
    pub reduction: i64,
    /// Whether an update waits to be sent.
    pub is_updating: bool,
}

impl Flow {
    pub fn new(send: i64, local: i64) -> Self {
        Self {
            send,
            local,
            received: 0,
            consumed: 0,
            reduction: 0,
            is_updating: false,
        }
    }

    /// Takes what arrived into account. Says whether the window had room for it.
    pub fn receive(&mut self, amount: usize) -> bool {
        self.received += i64::try_from(amount).unwrap_or(i64::MAX);
        self.received <= self.local
    }

    /// Takes what was used into account. Returns the update of the window that is due.
    pub fn consume(&mut self, amount: usize) -> Option<u32> {
        self.consumed += i64::try_from(amount).unwrap_or(i64::MAX);
        let used = self.consumed.min(self.received);
        // Many small updates aren't worth it.
        if self.is_updating || used <= 0 || used < self.local / 2 {
            return None;
        }
        self.received -= used;
        self.consumed -= used;
        self.is_updating = true;
        u32::try_from(used).ok()
    }

    /// Changes the size of the window for what arrives. Returns the update that says so.
    pub fn resize(&mut self, size: i64) -> Option<u32> {
        let mut change = size - self.local;
        self.local = size;
        if change <= 0 {
            // What was sent already can't be taken back, so later updates are less.
            self.received += change;
            self.reduction -= change;
            return None;
        }
        let made_up = change.min(self.reduction);
        self.reduction -= made_up;
        self.received += made_up;
        change -= made_up;
        u32::try_from(change).ok().filter(|&change| change > 0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum State {
    /// The first headers are there, but no answer.
    Opening,
    Opened,
    /// It was reset, though the frame that says so may not be sent yet.
    Closing,
    /// It is promised.
    Reserved,
}

pub(super) struct Stream {
    pub state: State,
    pub is_read_shut: bool,
    pub is_write_shut: bool,
    pub flow: Flow,
    pub message: Message,
    pub priority: Priority,
    /// Whether it is among those which the limits on concurrent streams are about.
    pub is_counted: bool,
}

impl Stream {
    /// The number of its state, as in the specification's order.
    pub fn number(&self, is_mine: bool) -> u32 {
        match (self.state, self.is_read_shut, self.is_write_shut) {
            (State::Reserved, ..) => 3 + u32::from(!is_mine),
            (_, true, true) => 7,
            (_, false, true) => 5,
            (_, true, false) => 6,
            _ => 2,
        }
    }
}

/// Which stream goes first (RFC 9218).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Priority {
    pub urgency: u8,
    /// Whether it takes turns with others that are as urgent.
    pub is_incremental: bool,
}

impl Default for Priority {
    fn default() -> Self {
        Self {
            urgency: 3,
            is_incremental: false,
        }
    }
}

impl Priority {
    /// Reads the value of a `priority` header. One that isn't valid says nothing.
    pub fn parse(value: &[u8]) -> Option<Self> {
        let mut priority = Self::default();
        for item in std::str::from_utf8(value).ok()?.split(',') {
            // Parameters mean nothing here.
            let item = item.split(';').next()?.trim_matches([' ', '\t']);
            match item {
                "" => return None,
                "i" | "i=?1" => priority.is_incremental = true,
                "i=?0" => priority.is_incremental = false,
                _ if item.starts_with("i=") => return None,
                _ => {
                    if let Some(urgency) = item.strip_prefix("u=") {
                        priority.urgency = urgency.parse().ok().filter(|&urgency| urgency < 8)?;
                    }
                }
            }
        }
        Some(priority)
    }
}

/// The place of a stream among those that have data to send.
type Place = (u8, u64, u64, u32);

/// The streams that have data to send.
#[derive(Default)]
pub(super) struct Schedule {
    places: BTreeSet<Place>,
    by_id: HashMap<u32, Place>,
    count: u64,
}

impl Schedule {
    pub fn add(&mut self, id: u32, priority: Priority) {
        if self.by_id.contains_key(&id) {
            return;
        }
        let first = (priority.urgency, 0, 0, 0);
        let cycle = self
            .places
            .range(first..)
            .next()
            .filter(|place| place.0 == priority.urgency)
            .map_or(0, |place| place.1);
        self.insert(id, priority.urgency, cycle);
    }

    fn insert(&mut self, id: u32, urgency: u8, cycle: u64) {
        self.count += 1;
        let place = (urgency, cycle, self.count, id);
        self.places.insert(place);
        self.by_id.insert(id, place);
    }

    pub fn remove(&mut self, id: u32) {
        if let Some(place) = self.by_id.remove(&id) {
            self.places.remove(&place);
        }
    }

    /// After a stream sent some, others that take turns with it are next.
    pub fn rotate(&mut self, id: u32, priority: Priority, amount: usize) {
        if priority.is_incremental
            && let Some(&(urgency, cycle, ..)) = self.by_id.get(&id)
        {
            self.remove(id);
            self.insert(id, urgency, cycle + amount.max(1) as u64);
        }
    }

    pub fn next(&self) -> Option<u32> {
        self.places.first().map(|place| place.3)
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }
}

/// Bytes to send, and the number of the write that is done once they are.
pub(super) struct Chunk {
    pub bytes: Vec<u8>,
    pub write: Option<u32>,
}

/// What a stream has to send.
#[derive(Default)]
pub(super) struct Body {
    pub chunks: VecDeque<Chunk>,
    /// How much of the first chunk was sent.
    pub position: usize,
    pub available: usize,
    /// Whether nothing is added any more.
    pub is_ended: bool,
    pub has_trailers: bool,
    /// Whether the headers before it were sent, but not its end.
    pub is_attached: bool,
    /// Whether it waits for the window to grow.
    pub is_blocked: bool,
}

impl Body {
    /// Moves some to the output, and the numbers of the writes that it ends.
    pub fn take(&mut self, mut amount: usize, out: &mut Vec<u8>, writes: &mut Vec<u32>) {
        self.available -= amount;
        while let Some(chunk) = self.chunks.front()
            && (amount > 0 || chunk.bytes.len() == self.position)
        {
            let rest = &chunk.bytes[self.position..];
            let part = &rest[..rest.len().min(amount)];
            out.extend_from_slice(part);
            amount -= part.len();
            self.position += part.len();
            if self.position == chunk.bytes.len() {
                writes.extend(chunk.write);
                self.chunks.pop_front();
                self.position = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_priorities() {
        for (value, urgency, is_incremental) in [
            ("u=0", 0, false),
            ("i", 3, true),
            ("u=5, i", 5, true),
            ("i=?0,u=7", 7, false),
            ("i=?1;x=1", 3, true),
            ("other=1", 3, false),
            ("ab", 3, false),
        ] {
            let priority = Priority {
                urgency,
                is_incremental,
            };
            assert_eq!(Priority::parse(value.as_bytes()), Some(priority), "{value}");
        }
        for value in ["u=8", "u=x", "i=1", ""] {
            assert_eq!(Priority::parse(value.as_bytes()), None, "{value}");
        }
    }

    #[test]
    fn takes_turns_only_where_asked() {
        let sent = |priority: Priority| {
            let mut schedule = Schedule::default();
            schedule.add(1, priority);
            schedule.add(3, priority);
            let next = |schedule: &mut Schedule| {
                let id = schedule.next().expect("not empty");
                schedule.rotate(id, priority, 100);
                id
            };
            [0; 4].map(|_: u32| next(&mut schedule))
        };
        let mut priority = Priority::default();
        assert_eq!(sent(priority), [1, 1, 1, 1]);
        priority.is_incremental = true;
        assert_eq!(sent(priority), [1, 3, 1, 3]);
    }

    #[test]
    fn makes_up_for_a_smaller_window() {
        let mut flow = Flow::new(0, 100);
        assert_eq!(flow.resize(40), None);
        assert!(flow.receive(100));
        assert_eq!(flow.consume(100), Some(40));
        assert_eq!(flow.resize(150), Some(50));
    }
}

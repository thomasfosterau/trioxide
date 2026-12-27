//! One side of an HTTP/2 connection (RFC 9113), without the connection.
//!
//! It is given what arrives, says what happened (`Event`s), and writes what has to be sent. Where
//! the specification leaves a choice this does as nghttp2, which Node uses, so that programs see
//! the same.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    mem,
    time::Instant,
};

use super::{
    frame::{self, After, Category, Fault, Frame, code},
    hpack::{Decoder, Encoder, Header},
    messaging::Message,
    stream::{Body, Chunk, Flow, Priority, Schedule, State, Stream},
};

mod receive;
mod send;

const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

/// How many frames may continue a block of headers.
const MOST_CONTINUATIONS: usize = 8;

/// How many acknowledgements may wait to be sent.
const MOST_ACKS: usize = 1000;

/// Numbers of settings, as they are sent.
pub(crate) mod setting {
    pub const HEADER_TABLE_SIZE: u16 = 1;
    pub const ENABLE_PUSH: u16 = 2;
    pub const MAX_CONCURRENT_STREAMS: u16 = 3;
    pub const INITIAL_WINDOW_SIZE: u16 = 4;
    pub const MAX_FRAME_SIZE: u16 = 5;
    pub const MAX_HEADER_LIST_SIZE: u16 = 6;
    pub const ENABLE_CONNECT_PROTOCOL: u16 = 8;
}

/// What one side allows the other.
#[derive(Clone)]
pub(crate) struct Settings {
    pub header_table_size: u32,
    pub enable_push: u32,
    pub max_concurrent_streams: u32,
    pub initial_window_size: u32,
    pub max_frame_size: u32,
    pub max_header_list_size: u32,
    pub enable_connect_protocol: u32,
    /// Settings that this doesn't know.
    pub custom: BTreeMap<u16, u32>,
}

impl Settings {
    fn new() -> Self {
        Self {
            header_table_size: 4096,
            enable_push: 1,
            max_concurrent_streams: u32::MAX,
            initial_window_size: 65535,
            max_frame_size: 16384,
            max_header_list_size: u32::MAX,
            enable_connect_protocol: 0,
            custom: BTreeMap::new(),
        }
    }

    /// The settings with their numbers, in order.
    pub fn pairs(&self) -> Vec<(u16, u32)> {
        let known = [
            (setting::HEADER_TABLE_SIZE, self.header_table_size),
            (setting::ENABLE_PUSH, self.enable_push),
            (setting::MAX_CONCURRENT_STREAMS, self.max_concurrent_streams),
            (setting::INITIAL_WINDOW_SIZE, self.initial_window_size),
            (setting::MAX_FRAME_SIZE, self.max_frame_size),
            (setting::MAX_HEADER_LIST_SIZE, self.max_header_list_size),
            (
                setting::ENABLE_CONNECT_PROTOCOL,
                self.enable_connect_protocol,
            ),
        ];
        let custom = self.custom.iter().map(|(&id, &value)| (id, value));
        known.into_iter().chain(custom).collect()
    }

    fn set(&mut self, id: u16, value: u32) {
        *match id {
            setting::HEADER_TABLE_SIZE => &mut self.header_table_size,
            setting::ENABLE_PUSH => &mut self.enable_push,
            setting::MAX_CONCURRENT_STREAMS => &mut self.max_concurrent_streams,
            setting::INITIAL_WINDOW_SIZE => &mut self.initial_window_size,
            setting::MAX_FRAME_SIZE => &mut self.max_frame_size,
            setting::MAX_HEADER_LIST_SIZE => &mut self.max_header_list_size,
            setting::ENABLE_CONNECT_PROTOCOL => &mut self.enable_connect_protocol,
            _ => self.custom.entry(id).or_default(),
        } = value;
    }
}

/// How frames are made longer, to hide how long their content is.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Padding {
    None,
    /// To a multiple of eight bytes.
    Aligned,
    Most,
}

pub(crate) struct Options {
    pub max_deflate_table_size: usize,
    /// How many streams the other side allows, until it says so.
    pub peer_max_concurrent_streams: u32,
    pub max_send_header_block_length: usize,
    pub max_settings: usize,
    pub padding: Padding,
    /// How many streams the other side may reset at once, and in a second after that.
    pub reset_burst: f64,
    pub reset_rate: f64,
    pub max_header_pairs: usize,
    /// How many promises may wait for their responses.
    pub max_reserved_streams: u32,
    /// Whether the values of headers may begin and end with blanks.
    pub allows_blanks: bool,
}

/// The most that a block of headers may count for.
const LARGEST_HEADERS: usize = 16_777_215;

/// What happened, for the program to know.
#[derive(Debug)]
pub(crate) enum Event {
    Headers {
        id: u32,
        category: Category,
        flags: u8,
        headers: Vec<Header>,
    },
    Data {
        id: u32,
        bytes: Vec<u8>,
    },
    /// A frame of data ended.
    DataEnd {
        id: u32,
        is_empty: bool,
        ends: bool,
    },
    Settings {
        is_ack: bool,
    },
    Ping {
        is_ack: bool,
        payload: [u8; 8],
    },
    GoAway {
        last: u32,
        code: u32,
        data: Vec<u8>,
    },
    Alternative {
        id: u32,
        origin: Vec<u8>,
        value: Vec<u8>,
    },
    Origin(Vec<Vec<u8>>),
    /// A frame that isn't valid.
    Invalid(Fault),
    StreamClosed {
        id: u32,
        code: u32,
    },
    NotSent {
        id: u32,
        kind: u8,
        fault: Fault,
    },
    /// The body of a stream is sent, and its trailers may be.
    WantsTrailers(u32),
    /// A write of nothing had its turn.
    Written(u32),
}

/// The start of a frame.
#[derive(Clone, Copy)]
struct Head {
    length: usize,
    kind: u8,
    flags: u8,
    id: u32,
}

impl Head {
    fn has(self, flag: u8) -> bool {
        self.flags & flag != 0
    }
}

/// What the next bytes are.
enum Input {
    /// What a client begins with, of which so many bytes were there.
    Preface(usize),
    Head,
    Payload(Head),
    /// Data, which is passed on as it arrives.
    Data {
        head: Head,
        left: usize,
        padding: usize,
        is_ignored: bool,
    },
    Padding(Head),
}

/// A block of headers of which more frames follow.
struct Block {
    head: Head,
    payload: Vec<u8>,
    count: usize,
}

/// Limits how often something may happen: a bucket that fills with time.
struct Bucket {
    tokens: f64,
    burst: f64,
    rate: f64,
    filled: Instant,
}

impl Bucket {
    fn take(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.duration_since(self.filled).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.rate).min(self.burst);
        self.filled = now;
        self.tokens -= 1.0;
        self.tokens >= 0.0
    }
}

pub(crate) struct Session {
    is_server: bool,
    options: Options,
    encoder: Encoder,
    decoder: Decoder,
    /// What this side allows, as far as the other side acknowledged it.
    pub local: Settings,
    pub remote: Settings,
    has_remote_settings: bool,
    unacknowledged: VecDeque<Vec<(u16, u32)>>,
    /// What this side allows once its settings are acknowledged.
    pending_concurrency: u32,
    pending_connect_protocol: bool,
    streams: HashMap<u32, Stream>,
    bodies: HashMap<u32, Body>,
    schedule: Schedule,
    pub flow: Flow,
    outgoing_count: u32,
    incoming_count: u32,
    reserved_count: u32,
    pub next_id: u32,
    last_received: u32,
    pub last_processed: u32,
    /// The last streams that this side and the other one handle, as they said.
    local_last: u32,
    remote_last: u32,
    /// Whether an end of the session was sent, or is about to be.
    is_ending: bool,
    has_ended: bool,
    sent_go_away: bool,
    received_go_away: bool,
    /// Settings and pings, everything else, and headers that open streams, which are limited.
    urgent: VecDeque<Frame>,
    regular: VecDeque<Frame>,
    openings: VecDeque<Frame>,
    input: Input,
    is_first_frame: bool,
    buffer: Vec<u8>,
    block: Option<Block>,
    resets: Bucket,
    pub events: VecDeque<Event>,
    /// What is to be sent, and the numbers of the writes that are done once it is.
    pub output: Vec<u8>,
    pub writes: Vec<u32>,
}

type Outcome<T = ()> = Result<T, Fault>;

impl Session {
    pub fn new(is_server: bool, options: Options) -> Self {
        let remote = Settings {
            max_concurrent_streams: options.peer_max_concurrent_streams,
            ..Settings::new()
        };
        let initial = 65535;
        Self {
            is_server,
            encoder: Encoder::new(options.max_deflate_table_size),
            decoder: Decoder::new(),
            local: Settings::new(),
            remote,
            has_remote_settings: false,
            unacknowledged: VecDeque::new(),
            pending_concurrency: u32::MAX,
            pending_connect_protocol: false,
            streams: HashMap::new(),
            bodies: HashMap::new(),
            schedule: Schedule::default(),
            flow: Flow::new(initial, initial),
            outgoing_count: 0,
            incoming_count: 0,
            reserved_count: 0,
            next_id: if is_server { 2 } else { 1 },
            last_received: 0,
            last_processed: 0,
            local_last: LARGEST_ID,
            remote_last: LARGEST_ID,
            is_ending: false,
            has_ended: false,
            sent_go_away: false,
            received_go_away: false,
            urgent: VecDeque::new(),
            regular: VecDeque::new(),
            openings: VecDeque::new(),
            input: if is_server {
                Input::Preface(0)
            } else {
                Input::Head
            },
            is_first_frame: true,
            buffer: Vec::new(),
            block: None,
            resets: Bucket {
                tokens: options.reset_burst,
                burst: options.reset_burst,
                rate: options.reset_rate,
                filled: Instant::now(),
            },
            events: VecDeque::new(),
            output: if is_server {
                Vec::new()
            } else {
                PREFACE.to_vec()
            },
            writes: Vec::new(),
            options,
        }
    }

    pub fn stream(&self, id: u32) -> Option<&Stream> {
        self.streams.get(&id)
    }

    /// How much the tables of both directions take.
    pub fn table_sizes(&self) -> (usize, usize) {
        (self.encoder.table_size(), self.decoder.table_size())
    }

    /// How many frames wait to be sent.
    pub fn queue_length(&self) -> usize {
        self.urgent.len() + self.regular.len() + self.openings.len()
    }

    fn is_mine(&self, id: u32) -> bool {
        id != 0 && id.is_multiple_of(2) == self.is_server
    }

    /// Whether no stream with this number was there yet.
    fn is_idle(&self, id: u32) -> bool {
        if self.is_mine(id) {
            self.next_id <= id
        } else {
            self.last_received < id
        }
    }

    pub fn wants_read(&self) -> bool {
        !self.has_ended
            && (!self.streams.is_empty() || !(self.sent_go_away || self.received_go_away))
    }

    pub fn wants_write(&self) -> bool {
        !self.has_ended
            && (!self.urgent.is_empty()
                || !self.regular.is_empty()
                || (!self.schedule.is_empty() && self.flow.send > 0)
                || (!self.openings.is_empty() && !self.is_full()))
    }

    /// Whether the other side allows no more streams.
    fn is_full(&self) -> bool {
        self.outgoing_count >= self.remote.max_concurrent_streams
    }
}

const LARGEST_ID: u32 = i32::MAX as u32;

// Its streams.
impl Session {
    fn open(&mut self, id: u32, state: State, message: Message) {
        let is_mine = self.is_mine(id);
        let is_reserved = state == State::Reserved;
        if is_reserved {
            self.reserved_count += u32::from(!is_mine);
        } else if is_mine {
            self.outgoing_count += 1;
        } else {
            self.incoming_count += 1;
        }
        let mut message = message;
        message.allows_blanks = self.options.allows_blanks;
        let stream = Stream {
            state,
            // Only one side sends in a stream that is promised.
            is_read_shut: is_reserved && is_mine,
            is_write_shut: is_reserved && !is_mine,
            flow: Flow::new(
                self.remote.initial_window_size.into(),
                self.local.initial_window_size.into(),
            ),
            message,
            priority: Priority::default(),
            is_counted: !is_reserved,
        };
        self.streams.insert(id, stream);
    }

    fn shut_read(&mut self, id: u32) {
        if let Some(stream) = self.streams.get_mut(&id) {
            stream.is_read_shut = true;
            if stream.is_write_shut {
                self.close(id, code::NO_ERROR);
            }
        }
    }

    fn shut_write(&mut self, id: u32) {
        if let Some(stream) = self.streams.get_mut(&id) {
            stream.is_write_shut = true;
            if stream.is_read_shut {
                self.close(id, code::NO_ERROR);
            }
        }
    }

    fn close(&mut self, id: u32, code: u32) {
        let Some(stream) = self.streams.remove(&id) else {
            return;
        };
        let count = match (self.is_mine(id), stream.is_counted) {
            (true, true) => Some(&mut self.outgoing_count),
            (true, false) => None,
            (false, true) => Some(&mut self.incoming_count),
            (false, false) => Some(&mut self.reserved_count),
        };
        if let Some(count) = count {
            *count -= 1;
        }
        self.schedule.remove(id);
        if let Some(body) = self.bodies.get_mut(&id) {
            body.is_attached = false;
        }
        self.events.push_back(Event::StreamClosed { id, code });
    }

    /// Closes the streams that one side opened and the other one won't handle.
    fn close_after(&mut self, last: u32, is_mine: bool) {
        let is_unhandled = |id: &&u32| self.is_mine(**id) == is_mine && **id > last;
        let mut ids: Vec<u32> = self.streams.keys().filter(is_unhandled).copied().collect();
        ids.sort_unstable();
        for id in ids {
            self.close(id, code::REFUSED_STREAM);
        }
    }

    fn consume(&mut self, id: u32, amount: usize) {
        self.consume_connection(amount);
        self.consume_stream(id, amount);
    }

    pub fn consume_connection(&mut self, amount: usize) {
        if let Some(increment) = self.flow.consume(amount) {
            self.regular
                .push_back(Frame::WindowUpdate { id: 0, increment });
        }
    }

    pub fn consume_stream(&mut self, id: u32, amount: usize) {
        if let Some(stream) = self.streams.get_mut(&id)
            && let Some(increment) = stream.flow.consume(amount)
        {
            self.regular
                .push_back(Frame::WindowUpdate { id, increment });
        }
    }
}

// What the program asks for.
impl Session {
    pub fn request(&mut self, headers: Vec<Header>, after: After) -> Outcome<u32> {
        if self.is_server {
            return Err(Fault::Protocol);
        }
        let id = self.take_id()?;
        self.openings.push_back(Frame::Headers {
            id,
            is_request: true,
            headers,
            after,
        });
        Ok(id)
    }

    fn take_id(&mut self) -> Outcome<u32> {
        let id = self.next_id;
        if id > LARGEST_ID {
            return Err(Fault::NoStreamId);
        }
        self.next_id += 2;
        Ok(id)
    }

    /// Sends headers in a stream that is there.
    pub fn send_headers(&mut self, id: u32, headers: Vec<Header>, after: After) {
        let stream = self.streams.get(&id);
        let queue = if stream.is_some_and(|stream| stream.state == State::Reserved) {
            &mut self.openings
        } else {
            &mut self.regular
        };
        queue.push_back(Frame::Headers {
            id,
            is_request: false,
            headers,
            after,
        });
    }

    pub fn push(&mut self, id: u32, headers: Vec<Header>) -> Outcome<u32> {
        if !self.is_server {
            return Err(Fault::Protocol);
        }
        let promised = self.take_id()?;
        let method = headers.iter().find(|header| &*header.name == b":method");
        let message = Message::answer_to(method.map_or(b"GET", |header| &*header.value));
        self.open(promised, State::Reserved, message);
        self.regular.push_back(Frame::PushPromise {
            id,
            promised,
            headers,
        });
        Ok(promised)
    }

    pub fn send_settings(&mut self, settings: Vec<(u16, u32)>) {
        for &(id, value) in &settings {
            if id == setting::MAX_CONCURRENT_STREAMS {
                self.pending_concurrency = value;
            } else if id == setting::ENABLE_CONNECT_PROTOCOL {
                self.pending_connect_protocol = value == 1;
            }
        }
        self.unacknowledged.push_back(settings.clone());
        self.urgent.push_back(Frame::Settings(settings));
    }

    pub fn send_ping(&mut self, payload: [u8; 8]) {
        self.urgent.push_back(Frame::Ping {
            is_ack: false,
            payload,
        });
    }

    pub fn send_alternative(&mut self, id: u32, origin: Vec<u8>, value: Vec<u8>) {
        self.regular
            .push_back(Frame::Alternative { id, origin, value });
    }

    pub fn send_origins(&mut self, origins: Vec<Vec<u8>>) {
        self.regular.push_back(Frame::Origin(origins));
    }

    pub fn go_away(&mut self, last: u32, code: u32, data: Vec<u8>, is_final: bool) {
        if self.is_ending {
            return;
        }
        self.is_ending = is_final;
        self.regular.push_back(Frame::GoAway {
            last,
            code,
            data,
            is_final,
        });
    }

    /// Ends the session: after saying why, nothing is sent or read.
    pub fn terminate(&mut self, code: u32, reason: &str) {
        self.go_away(self.last_processed, code, reason.into(), true);
    }

    pub fn reset(&mut self, id: u32, code: u32) {
        // A request that wasn't sent needn't be.
        if self.is_mine(id)
            && let Some(index) = self.openings.iter().position(
                |frame| matches!(frame, Frame::Headers { id: opening, .. } if *opening == id),
            )
            && !self.streams.contains_key(&id)
        {
            self.openings.remove(index);
            self.events.push_back(Event::NotSent {
                id,
                kind: frame::HEADERS,
                fault: Fault::StreamClosing,
            });
            self.events.push_back(Event::StreamClosed { id, code });
            return;
        }
        if let Some(stream) = self.streams.get_mut(&id) {
            if stream.state == State::Closing {
                return;
            }
            stream.state = State::Closing;
            self.schedule.remove(id);
        }
        self.regular.push_back(Frame::Reset { id, code });
    }

    /// Changes how much may arrive in the connection before the other side has to wait.
    pub fn resize_window(&mut self, size: u32) {
        if let Some(increment) = self.flow.resize(size.into()) {
            self.regular
                .push_back(Frame::WindowUpdate { id: 0, increment });
        }
    }

    /// What a stream has to send. It may be there before the stream is.
    pub fn body(&mut self, id: u32) -> &mut Body {
        self.bodies.entry(id).or_default()
    }

    pub fn write(&mut self, id: u32, bytes: Vec<u8>, write: Option<u32>) {
        let body = self.body(id);
        body.available += bytes.len();
        body.chunks.push_back(Chunk { bytes, write });
        self.resume(id);
    }

    /// Nothing more is written to a stream.
    pub fn end_body(&mut self, id: u32) {
        self.body(id).is_ended = true;
        self.resume(id);
    }

    /// Sends the end of a stream, after its body was sent without.
    pub fn send_end(&mut self, id: u32) -> Outcome {
        let body = self.body(id);
        if body.is_attached {
            return Err(Fault::DataExists);
        }
        body.has_trailers = false;
        self.attach(id);
        Ok(())
    }

    /// Forgets what a stream has to send. Returns the writes that never will be done.
    pub fn drop_body(&mut self, id: u32) -> Vec<u32> {
        self.schedule.remove(id);
        let body = self.bodies.remove(&id);
        body.map_or(Vec::new(), |body| {
            body.chunks.iter().filter_map(|chunk| chunk.write).collect()
        })
    }

    /// The headers were sent, so the body may be.
    fn attach(&mut self, id: u32) {
        self.body(id).is_attached = true;
        self.resume(id);
    }

    fn resume(&mut self, id: u32) {
        if let Some(stream) = self.streams.get(&id)
            && stream.state != State::Closing
            && let Some(body) = self.bodies.get(&id)
            && body.is_attached
            && !body.is_blocked
        {
            self.schedule.add(id, stream.priority);
        }
    }

    fn unblock(&mut self, id: u32) {
        if let Some(body) = self.bodies.get_mut(&id)
            && mem::take(&mut body.is_blocked)
        {
            self.resume(id);
        }
    }
}

#[cfg(test)]
mod tests;

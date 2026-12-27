//! The frames of HTTP/2 (RFC 9113, 6), as they are written.

use super::hpack::Header;

pub(crate) const DATA: u8 = 0;
pub(crate) const HEADERS: u8 = 1;
pub(crate) const PRIORITY: u8 = 2;
pub(crate) const RESET: u8 = 3;
pub(crate) const SETTINGS: u8 = 4;
pub(crate) const PUSH_PROMISE: u8 = 5;
pub(crate) const PING: u8 = 6;
pub(crate) const GO_AWAY: u8 = 7;
pub(crate) const WINDOW_UPDATE: u8 = 8;
pub(crate) const CONTINUATION: u8 = 9;
pub(crate) const ALTERNATIVE: u8 = 10;
pub(crate) const ORIGIN: u8 = 12;

/// Flags. An acknowledgement has the bit of the end of a stream.
pub(crate) const ACK: u8 = 1;
pub(crate) const END_STREAM: u8 = 1;
pub(crate) const END_HEADERS: u8 = 4;
pub(crate) const PADDED: u8 = 8;
pub(crate) const HAS_PRIORITY: u8 = 0x20;

/// How long the start of a frame is.
pub(crate) const HEAD: usize = 9;

/// The most that this side puts in a frame, whatever the other side allows.
pub(crate) const LONGEST: usize = 16384;

/// Codes of errors, as they are sent.
pub(crate) mod code {
    pub const NO_ERROR: u32 = 0;
    pub const PROTOCOL: u32 = 1;
    pub const INTERNAL: u32 = 2;
    pub const FLOW_CONTROL: u32 = 3;
    pub const STREAM_CLOSED: u32 = 5;
    pub const FRAME_SIZE: u32 = 6;
    pub const REFUSED_STREAM: u32 = 7;
    pub const CANCEL: u32 = 8;
    pub const COMPRESSION: u32 = 9;
    pub const ENHANCE_YOUR_CALM: u32 = 11;
}

/// Why something can't be done. The numbers are nghttp2's, which programs see.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Fault {
    Protocol = -505,
    NoStreamId = -509,
    StreamClosed = -510,
    StreamClosing = -511,
    StreamShut = -512,
    StartNotAllowed = -516,
    FrameSize = -522,
    FlowControl = -524,
    PushDisabled = -528,
    DataExists = -529,
    SessionClosing = -530,
    InvalidHeader = -531,
    InvalidMessage = -532,
    RefusedStream = -533,
    CallbackFailed = -902,
    BadMagic = -903,
    Flooded = -904,
    TooManyContinuations = -905,
}

impl Fault {
    /// What says the same to the other side.
    pub fn code(self) -> u32 {
        match self {
            Self::StreamClosed => code::STREAM_CLOSED,
            Self::FrameSize => code::FRAME_SIZE,
            Self::FlowControl => code::FLOW_CONTROL,
            Self::RefusedStream => code::REFUSED_STREAM,
            Self::Protocol | Self::InvalidHeader | Self::InvalidMessage => code::PROTOCOL,
            _ => code::INTERNAL,
        }
    }
}

/// What a block of headers is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Category {
    Request = 0,
    Response = 1,
    PushResponse = 2,
    /// Trailers, or a response that isn't the final one.
    Headers = 3,
}

/// What comes after headers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum After {
    /// Nothing: they end the stream.
    End,
    Body,
    /// More headers.
    Headers,
}

/// A frame that waits to be written. Data doesn't: it is taken from its stream when it is its turn.
#[derive(Debug)]
pub(crate) enum Frame {
    Headers {
        id: u32,
        is_request: bool,
        headers: Vec<Header>,
        after: After,
    },
    Reset {
        id: u32,
        code: u32,
    },
    Settings(Vec<(u16, u32)>),
    SettingsAck,
    PushPromise {
        id: u32,
        promised: u32,
        headers: Vec<Header>,
    },
    Ping {
        is_ack: bool,
        payload: [u8; 8],
    },
    GoAway {
        last: u32,
        code: u32,
        data: Vec<u8>,
        /// Whether nothing comes after it.
        is_final: bool,
    },
    WindowUpdate {
        id: u32,
        increment: u32,
    },
    Alternative {
        id: u32,
        origin: Vec<u8>,
        value: Vec<u8>,
    },
    Origin(Vec<Vec<u8>>),
}

pub(crate) fn head(out: &mut Vec<u8>, length: usize, kind: u8, flags: u8, id: u32) {
    let length = u32::try_from(length).expect("no frame is that long");
    out.extend_from_slice(&length.to_be_bytes()[1..]);
    out.extend_from_slice(&[kind, flags]);
    out.extend_from_slice(&id.to_be_bytes());
}

pub(crate) fn write_settings(settings: &[(u16, u32)], out: &mut Vec<u8>) {
    for (id, value) in settings {
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(&value.to_be_bytes());
    }
}

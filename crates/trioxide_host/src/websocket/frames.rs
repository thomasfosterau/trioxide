//! What a client of the WebSocket protocol (RFC 6455) sends and reads, also of compressed messages
//! (RFC 7692).

use flate2::{Decompress, FlushDecompress, Status};
use sha1::{Digest, Sha1};

use crate::{buffer, zlib::STEP};

/// What the server adds to the client's key to show that it knows the protocol.
const SUFFIX: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// The end of compressed data that messages leave out.
const TAIL: [u8; 4] = [0, 0, 0xff, 0xff];

const MAX_FRAGMENTS: usize = 131_072;
const MAX_SIZE: usize = 128 << 20;

pub(super) const CONTINUATION: u8 = 0;
pub(super) const TEXT: u8 = 1;
pub(super) const BINARY: u8 = 2;
pub(super) const CLOSE: u8 = 8;
pub(super) const PING: u8 = 9;
pub(super) const PONG: u8 = 10;

fn random<const LENGTH: usize>() -> [u8; LENGTH] {
    let mut bytes = [0; LENGTH];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    bytes
}

fn base64(bytes: &[u8]) -> String {
    buffer::encode_base64(bytes, buffer::BASE64, true)
}

/// A random key, and what the server has to answer to it.
pub(super) fn handshake() -> [String; 2] {
    let key = base64(&random::<16>());
    let answer = base64(&Sha1::digest(format!("{key}{SUFFIX}")));
    [key, answer]
}

/// The only frame of a message. It is masked, as all that clients send.
pub(super) fn frame(opcode: u8, data: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(data.len() + 14);
    output.push(0x80 | opcode);
    if let Ok(length @ ..126) = u8::try_from(data.len()) {
        output.push(0x80 | length);
    } else if let Ok(length) = u16::try_from(data.len()) {
        output.push(0x80 | 0x7e);
        output.extend(length.to_be_bytes());
    } else {
        output.push(0x80 | 0x7f);
        output.extend((data.len() as u64).to_be_bytes());
    }
    let mask = random::<4>();
    output.extend(mask);
    output.extend(
        data.iter()
            .zip(mask.iter().cycle())
            .map(|(it, key)| it ^ key),
    );
    output
}

/// What a server sent next.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// A whole message.
    Message {
        is_text: bool,
        data: Vec<u8>,
    },
    Control(u8, Vec<u8>),
    /// Something that ends the connection.
    Wrong(&'static str),
    /// The same, which the server hears of with a code.
    Refused(u16, &'static str),
}

/// A frame whose data is still to come.
struct Frame {
    opcode: u8,
    is_last: bool,
    /// Its length if that is less than 126, or else where the length is.
    size: u8,
    length: Option<usize>,
}

/// A message of which a frame came.
struct Message {
    is_text: bool,
    is_compressed: bool,
    fragments: usize,
    data: Vec<u8>,
}

/// Takes what a server sends apart.
#[derive(Default)]
pub(super) struct Reader {
    input: Vec<u8>,
    /// How much of the input was read.
    start: usize,
    frame: Option<Frame>,
    message: Option<Message>,
    /// What decompresses messages if both sides want that, or what is wrong with how.
    inflater: Option<Result<Decompress, &'static str>>,
}

impl Reader {
    /// Lets the server compress messages. Its extension has this `server_max_window_bits`.
    pub(super) fn accept_compressed(&mut self, bits: &str) {
        let is_number = bits.bytes().all(|byte| byte.is_ascii_digit());
        let is_valid = is_number && bits.parse().is_ok_and(|it: u32| (8..=15).contains(&it));
        self.inflater = Some(if bits.is_empty() || is_valid {
            Ok(Decompress::new(false))
        } else {
            Err("Invalid server_max_window_bits")
        });
    }

    pub(super) fn push(&mut self, bytes: &[u8]) {
        self.input.drain(..std::mem::take(&mut self.start));
        self.input.extend_from_slice(bytes);
    }

    /// The next bytes, unless there aren't as many yet.
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let bytes = self.input.get(self.start..)?.get(..count)?;
        self.start += count;
        Some(bytes)
    }

    /// `None` if more has to come first.
    pub(super) fn next(&mut self) -> Option<Step> {
        loop {
            let frame = match self.frame.take() {
                Some(frame) => frame,
                None => match self.read_header()? {
                    Ok(frame) => frame,
                    Err(problem) => return Some(Step::Wrong(problem)),
                },
            };
            let frame = self.frame.insert(frame);
            let (opcode, is_last, size) = (frame.opcode, frame.is_last, frame.size);
            let length = match frame.length {
                Some(length) => length,
                None => match self.read_length(opcode, size)? {
                    Ok(length) => length,
                    Err(step) => return Some(step),
                },
            };
            if let Some(frame) = &mut self.frame {
                frame.length = Some(length);
            }
            let start = self.start;
            self.take(length)?;
            self.frame = None;
            let body = start..self.start;
            if opcode >= CLOSE {
                return Some(Step::Control(opcode, self.input[body].to_vec()));
            }
            if let Some(step) = self.read_fragment(body, is_last) {
                return Some(step);
            }
        }
    }

    fn read_header(&mut self) -> Option<Result<Frame, &'static str>> {
        let &[first, second] = self.take(2)? else {
            return None;
        };
        let (opcode, is_last, size) = (first & 15, first & 128 != 0, second & 127);
        let is_start = matches!(opcode, TEXT | BINARY);
        let (is_control, is_open) = (opcode >= CLOSE, self.message.is_some());
        let problems = [
            (
                (3..CLOSE).contains(&opcode) || opcode > PONG,
                "Invalid opcode received",
            ),
            (second & 128 != 0, "Frame cannot be masked"),
            (
                first & 64 != 0 && self.inflater.is_none(),
                "Expected RSV1 to be clear.",
            ),
            (first & 0x30 != 0, "RSV1, RSV2, RSV3 must be clear"),
            (!is_last && is_control, "Invalid frame type was fragmented."),
            (is_start && is_open, "Expected continuation frame"),
            (
                size > 125 && is_control,
                "Control frame either too large or fragmented",
            ),
            (
                opcode == CONTINUATION && !is_open,
                "Unexpected continuation frame",
            ),
        ];
        if let Some((_, problem)) = problems.iter().find(|(is_wrong, _)| *is_wrong) {
            return Some(Err(problem));
        }
        if is_start {
            self.message = Some(Message {
                is_text: opcode == TEXT,
                is_compressed: first & 64 != 0,
                fragments: 0,
                data: Vec::new(),
            });
        }
        Some(Ok(Frame {
            opcode,
            is_last,
            size,
            length: None,
        }))
    }

    fn read_length(&mut self, opcode: u8, size: u8) -> Option<Result<usize, Step>> {
        let length = match size {
            ..126 => size.into(),
            126 => u16::from_be_bytes(self.take(2)?.try_into().ok()?).into(),
            127.. => {
                let length = u64::from_be_bytes(self.take(8)?.try_into().ok()?);
                let Ok(length) = i32::try_from(length) else {
                    let problem = "Received payload length > 2^31 bytes.";
                    return Some(Err(Step::Wrong(problem)));
                };
                length.unsigned_abs() as usize
            }
        };
        let before = self.message.as_ref().map_or(0, |it| it.data.len());
        if opcode < CLOSE && length + before > MAX_SIZE {
            let problem = "Payload size exceeds maximum allowed size";
            return Some(Err(Step::Refused(1009, problem)));
        }
        Some(Ok(length))
    }

    /// Adds a frame's data to its message, which is returned if it's whole.
    fn read_fragment(&mut self, body: std::ops::Range<usize>, is_last: bool) -> Option<Step> {
        let message = self.message.as_mut()?;
        let body = &self.input[body];
        let mut is_small = true;
        if message.is_compressed {
            let tail: &[u8] = if is_last { &TAIL } else { &[] };
            for input in [body, tail] {
                let inflated = match self.inflater.as_mut()? {
                    Ok(inner) if is_small => inflate(inner, input, MAX_SIZE, &mut message.data),
                    Ok(_) => Ok(false),
                    Err(problem) => Err(*problem),
                };
                match inflated {
                    Ok(fits) => is_small = fits,
                    Err(problem) => return Some(Step::Refused(1007, problem)),
                }
            }
        }
        if message.fragments == MAX_FRAGMENTS {
            return Some(Step::Refused(1008, "Too many message fragments"));
        }
        message.fragments += 1;
        if !message.is_compressed {
            message.data.extend_from_slice(body);
        }
        if !is_small {
            let problem = "Max decompressed message size exceeded";
            return Some(Step::Refused(1009, problem));
        }
        if !is_last {
            return None;
        }
        let message = self.message.take()?;
        Some(Step::Message {
            is_text: message.is_text,
            data: message.data,
        })
    }
}

/// Returns whether the output stayed in the limit.
fn inflate(
    inner: &mut Decompress,
    mut input: &[u8],
    limit: usize,
    output: &mut Vec<u8>,
) -> Result<bool, &'static str> {
    loop {
        let before = (inner.total_in(), inner.total_out());
        output.reserve(STEP);
        let status = inner
            .decompress_vec(input, output, FlushDecompress::Sync)
            .map_err(|_| "invalid compressed data")?;
        if output.len() > limit {
            return Ok(false);
        }
        let read = usize::try_from(inner.total_in() - before.0).expect("no more than the input");
        input = &input[read..];
        if status == Status::StreamEnd {
            // A server may end the data with a message. The next one starts anew.
            inner.reset(false);
            return Ok(true);
        }
        if read == 0 && before.1 == inner.total_out() {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_come_in_any_pieces() {
        let long = vec![7; 300];
        let mut input = vec![0x01, 2, b'h', b'e', 0x89, 1, b'!', 0x80, 1, b'y'];
        input.extend([0x82, 126, 1, 44]);
        input.extend(&long);
        let mut expected = vec![
            Step::Control(PING, b"!".to_vec()),
            Step::Message {
                is_text: true,
                data: b"hey".to_vec(),
            },
            Step::Message {
                is_text: false,
                data: long,
            },
        ];
        expected.reverse();
        let mut reader = Reader::default();
        for byte in input {
            reader.push(&[byte]);
            while let Some(step) = reader.next() {
                assert_eq!(Some(step), expected.pop());
            }
        }
        assert_eq!(expected, []);
    }

    #[test]
    fn frames_that_break_the_rules() {
        for (input, problem) in [
            (&[0x83, 0][..], "Invalid opcode received"),
            (&[0x81, 0x80], "Frame cannot be masked"),
            (&[0xc1, 0], "Expected RSV1 to be clear."),
            (&[0xa1, 0], "RSV1, RSV2, RSV3 must be clear"),
            (&[0x08, 0], "Invalid frame type was fragmented."),
            (&[0x89, 126], "Control frame either too large or fragmented"),
            (&[0x80, 0], "Unexpected continuation frame"),
            (&[0x01, 0, 0x81, 0], "Expected continuation frame"),
            (
                &[0x82, 127, 0, 0, 0, 0, 0x80, 0, 0, 0],
                "Received payload length > 2^31 bytes.",
            ),
        ] {
            let mut reader = Reader::default();
            reader.push(input);
            assert_eq!(reader.next(), Some(Step::Wrong(problem)));
        }
        let mut reader = Reader::default();
        reader.push(&[0x82, 127, 0, 0, 0, 0, 0x08, 0, 0, 1]);
        let problem = "Payload size exceeds maximum allowed size";
        assert_eq!(reader.next(), Some(Step::Refused(1009, problem)));
    }
}

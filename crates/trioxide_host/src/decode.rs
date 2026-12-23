//! `native:decode`: the content codings of HTTP, a chunk at a time.
//!
//! As lenient as curl and undici: what a body that breaks off meant so far still counts.

use std::{cell::RefCell, io::Write};

use brotli_decompressor::DecompressorWriter;
use flate2::{Crc, Decompress, FlushDecompress, Status};
use trioxide_ecma::{self as js, Call, Completion, Value};

/// What a decoder adds to its output at a time.
const STEP: usize = 1 << 15;

const HEADER: &str = "incorrect header check";
const DATA: &str = "invalid compressed data";

enum Decoder {
    Gzip(Gzip),
    /// `deflate`, which should have zlib's header but doesn't always. `None` before the first
    /// byte, which tells.
    Deflate(Option<Decompress>),
    Brotli(Box<DecompressorWriter<Vec<u8>>>),
    /// The data has ended. The rest is ignored.
    Done,
}

struct Gzip {
    state: Member,
    /// A header or a trailer that isn't complete yet.
    input: Vec<u8>,
    /// Whether a member ended before.
    has_ended: bool,
}

enum Member {
    Header,
    Data(Decompress, Crc),
    Trailer(Crc),
}

/// `decoder(coding)`: a function that takes bytes and returns those they stand for, or what is
/// wrong with them.
pub fn decoder(call: &Call<'_>) -> Completion {
    let coding = crate::text(call, 0)?;
    let decoder = RefCell::new(match coding.as_ascii() {
        Some("gzip" | "x-gzip") => Decoder::Gzip(Gzip {
            state: Member::Header,
            input: Vec::new(),
            has_ended: false,
        }),
        Some("deflate") => Decoder::Deflate(None),
        Some("br") => Decoder::Brotli(Box::new(DecompressorWriter::new(Vec::new(), STEP))),
        _ => return Ok(Value::Undefined),
    });
    Ok(js::native_closure("decode", move |call| {
        let mut output = Vec::new();
        let result = js::with_bytes(&call.argument(0), |bytes| {
            decoder.borrow_mut().decode(bytes, &mut output)
        });
        Ok(match result {
            Some(Err(problem)) => problem.into(),
            _ => js::create_uint8_array(output).into(),
        })
    }))
}

impl Decoder {
    fn decode(&mut self, input: &[u8], output: &mut Vec<u8>) -> Result<(), &'static str> {
        match self {
            Self::Done => {}
            Self::Gzip(gzip) => {
                if gzip.decode(input, output)? {
                    *self = Self::Done;
                }
            }
            Self::Deflate(inner) => {
                let Some(&first) = input.first() else {
                    return Ok(());
                };
                let inner = inner.get_or_insert_with(|| Decompress::new(first & 15 == 8));
                if inflate(inner, input, output)?.is_some() {
                    *self = Self::Done;
                }
            }
            Self::Brotli(inner) => {
                let read = inner.write(input);
                output.append(inner.get_mut());
                if read.map_err(|_| "Decompression failed")? < input.len() {
                    *self = Self::Done;
                }
            }
        }
        Ok(())
    }
}

/// Returns how much of the input was read if the data ends in it.
fn inflate(
    inner: &mut Decompress,
    input: &[u8],
    output: &mut Vec<u8>,
) -> Result<Option<usize>, &'static str> {
    let start = inner.total_in();
    let position = |inner: &Decompress| {
        usize::try_from(inner.total_in() - start).expect("it reads no more than the input")
    };
    loop {
        let before = (inner.total_in(), inner.total_out());
        output.reserve(STEP);
        let rest = &input[position(inner)..];
        let status = inner
            .decompress_vec(rest, output, FlushDecompress::Sync)
            .map_err(|_| if before == (0, 0) { HEADER } else { DATA })?;
        if status == Status::StreamEnd {
            return Ok(Some(position(inner)));
        }
        // With space left, no more output means that it waits for input.
        if before == (inner.total_in(), inner.total_out()) {
            return Ok(None);
        }
    }
}

impl Gzip {
    /// Whether the rest isn't gzip any more.
    fn decode(&mut self, chunk: &[u8], output: &mut Vec<u8>) -> Result<bool, &'static str> {
        self.input.extend_from_slice(chunk);
        loop {
            match &mut self.state {
                Member::Header => match header(&self.input) {
                    Ok(Some(length)) => {
                        self.input.drain(..length);
                        self.state = Member::Data(Decompress::new(false), Crc::new());
                    }
                    Ok(None) => return Ok(false),
                    Err(_) if self.has_ended => return Ok(true),
                    Err(problem) => return Err(problem),
                },
                Member::Data(inner, crc) => {
                    let start = output.len();
                    let end = inflate(inner, &self.input, output)?;
                    crc.update(&output[start..]);
                    let Some(end) = end else {
                        self.input.clear();
                        return Ok(false);
                    };
                    self.input.drain(..end);
                    self.state = Member::Trailer(std::mem::take(crc));
                }
                Member::Trailer(crc) => {
                    let Some(trailer) = self.input.first_chunk::<8>() else {
                        return Ok(false);
                    };
                    let [sum, length] = [&trailer[..4], &trailer[4..]].map(|bytes| {
                        u32::from_le_bytes(bytes.try_into().expect("half of the trailer"))
                    });
                    if sum != crc.sum() {
                        return Err("incorrect data check");
                    }
                    if length != crc.amount() {
                        return Err("incorrect length check");
                    }
                    self.input.drain(..8);
                    self.state = Member::Header;
                    self.has_ended = true;
                }
            }
        }
    }
}

/// The length of a member's header (RFC 1952), if it's complete.
fn header(input: &[u8]) -> Result<Option<usize>, &'static str> {
    const FIXED: usize = 10;
    let magic = [0x1f, 0x8b];
    let known = input.len().min(magic.len());
    if input[..known] != magic[..known] {
        return Err(HEADER);
    }
    if input.get(2).is_some_and(|&method| method != 8) {
        return Err("unknown compression method");
    }
    let Some(&flags) = input.get(3) else {
        return Ok(None);
    };
    if flags & 0xe0 != 0 {
        return Err("unknown header flags set");
    }
    let mut at = FIXED;
    // An extra field, a name and a comment, and a checksum.
    if flags & 4 != 0 {
        let Some(length) = input.get(at..at + 2) else {
            return Ok(None);
        };
        at += 2 + usize::from(u16::from_le_bytes([length[0], length[1]]));
    }
    for flag in [8, 16] {
        if flags & flag != 0 {
            let Some(length) = input
                .get(at..)
                .and_then(|text| text.iter().position(|&byte| byte == 0))
            else {
                return Ok(None);
            };
            at += length + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    Ok((input.len() >= at).then_some(at))
}

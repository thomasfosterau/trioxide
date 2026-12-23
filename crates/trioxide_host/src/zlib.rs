//! `native:zlib`: DEFLATE, and the formats of zlib and gzip around it, a chunk at a time.

use std::cell::RefCell;

use flate2::{Compress, Compression, Crc, Decompress, FlushCompress, FlushDecompress, Status};
use trioxide_ecma::{self as js, Call, Completion, Value};

/// What is added to the output at a time.
pub const STEP: usize = 1 << 15;

const HEADER: &str = "incorrect header check";
const DATA: &str = "invalid compressed data";
const END: &str = "unexpected end of file";

/// A gzip header that says nothing, as zlib writes on Unix.
const GZIP_HEADER: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];

/// `compressor(format)`: a function that takes bytes, or nothing at the end, and returns what
/// they add to the output.
pub fn compressor(call: &Call<'_>) -> Completion {
    let format = crate::text(call, 0)?;
    let is_gzip = format.as_ascii() == Some("gzip");
    let has_header = format.as_ascii() == Some("deflate");
    let state = RefCell::new((
        Compress::new(Compression::default(), has_header),
        is_gzip.then(Crc::new),
    ));
    let is_started = std::cell::Cell::new(false);
    Ok(js::native_closure("compress", move |call| {
        let (inner, crc) = &mut *state.borrow_mut();
        let mut output = Vec::new();
        if !is_started.replace(true) && is_gzip {
            output.extend(GZIP_HEADER);
        }
        let is_chunk = js::with_bytes(&call.argument(0), |bytes| {
            if let Some(crc) = crc {
                crc.update(bytes);
            }
            deflate(inner, bytes, FlushCompress::None, &mut output);
        });
        if is_chunk.is_none() {
            deflate(inner, &[], FlushCompress::Finish, &mut output);
            if let Some(crc) = crc {
                output.extend(crc.sum().to_le_bytes());
                output.extend(crc.amount().to_le_bytes());
            }
        }
        Ok(js::create_uint8_array(output).into())
    }))
}

fn deflate(inner: &mut Compress, input: &[u8], flush: FlushCompress, output: &mut Vec<u8>) {
    let start = inner.total_in();
    loop {
        let read = usize::try_from(inner.total_in() - start).expect("no more than the input");
        output.reserve(STEP);
        let status = inner
            .compress_vec(&input[read..], output, flush)
            .expect("it is not used after its end");
        // With space left, it has written all it can.
        if status == Status::StreamEnd
            || (flush == FlushCompress::None && output.len() < output.capacity())
        {
            return;
        }
    }
}

enum Decompressor {
    Gzip(Gzip),
    Deflate(Decompress),
    /// The data has ended, and whether anything may follow it.
    Done(bool),
}

/// `decompressor(format)`: a function that takes bytes, or nothing at the end. It returns those
/// they stand for and whether more follows the end of the data, or what is wrong.
pub fn decompressor(call: &Call<'_>) -> Completion {
    let format = crate::text(call, 0)?;
    let is_raw = format.as_ascii() == Some("deflate-raw");
    let state = RefCell::new(if format.as_ascii() == Some("gzip") {
        Decompressor::Gzip(Gzip::default())
    } else {
        Decompressor::Deflate(Decompress::new(!is_raw))
    });
    Ok(js::native_closure("decompress", move |call| {
        let mut output = Vec::new();
        let state = &mut *state.borrow_mut();
        let result = js::with_bytes(&call.argument(0), |bytes| {
            state.decode(bytes, is_raw, &mut output)
        });
        Ok(match result {
            Some(Ok(has_more)) => {
                js::create_array_from_list([js::create_uint8_array(output).into(), has_more.into()])
                    .into()
            }
            Some(Err(problem)) => problem.into(),
            None if state.is_complete() => Value::Undefined,
            None => END.into(),
        })
    }))
}

impl Decompressor {
    fn decode(
        &mut self,
        input: &[u8],
        is_raw: bool,
        output: &mut Vec<u8>,
    ) -> Result<bool, &'static str> {
        let has_more = match self {
            Self::Done(is_open) => return Ok(!*is_open && !input.is_empty()),
            Self::Gzip(gzip) => match gzip.decode(input, output)? {
                Some(_) => true,
                None => return Ok(false),
            },
            Self::Deflate(inner) => match inflate(inner, input, output)? {
                // Node ignores what follows raw data.
                Some(end) => !is_raw && end < input.len(),
                None => return Ok(false),
            },
        };
        *self = Self::Done(is_raw);
        Ok(has_more)
    }

    fn is_complete(&self) -> bool {
        match self {
            Self::Gzip(gzip) => gzip.is_complete(),
            Self::Deflate(_) => false,
            Self::Done(_) => true,
        }
    }
}

/// A decoder of gzip's members, one after another.
#[derive(Default)]
pub struct Gzip {
    state: Member,
    /// A header or a trailer that isn't complete yet.
    input: Vec<u8>,
    /// Whether a member ended before.
    has_ended: bool,
}

#[derive(Default)]
enum Member {
    #[default]
    Header,
    Data(Decompress, Crc),
    Trailer(Crc),
}

/// Whether the data can start with a header of zlib (RFC 1950).
fn has_zlib_header(input: &[u8]) -> bool {
    match *input {
        [method, flags, ..] => {
            method & 15 == 8 && u16::from_be_bytes([method, flags]).is_multiple_of(31)
        }
        _ => true,
    }
}

/// Returns how much of the input was read if the data ends in it.
pub fn inflate(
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
            .map_err(|_| {
                if before == (0, 0) && !has_zlib_header(input) {
                    HEADER
                } else {
                    DATA
                }
            })?;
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
    /// Returns what follows the last member, if something does that isn't gzip.
    pub fn decode(
        &mut self,
        chunk: &[u8],
        output: &mut Vec<u8>,
    ) -> Result<Option<Vec<u8>>, &'static str> {
        self.input.extend_from_slice(chunk);
        loop {
            match &mut self.state {
                Member::Header => match header(&self.input) {
                    Ok(Some(length)) => {
                        self.input.drain(..length);
                        self.state = Member::Data(Decompress::new(false), Crc::new());
                    }
                    Ok(None) => return Ok(None),
                    Err(_) if self.has_ended => return Ok(Some(std::mem::take(&mut self.input))),
                    Err(problem) => return Err(problem),
                },
                Member::Data(inner, crc) => {
                    let start = output.len();
                    let end = inflate(inner, &self.input, output)?;
                    crc.update(&output[start..]);
                    let Some(end) = end else {
                        self.input.clear();
                        return Ok(None);
                    };
                    self.input.drain(..end);
                    self.state = Member::Trailer(std::mem::take(crc));
                }
                Member::Trailer(crc) => {
                    let Some(trailer) = self.input.first_chunk::<8>() else {
                        return Ok(None);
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

impl Gzip {
    fn is_complete(&self) -> bool {
        self.has_ended && matches!(self.state, Member::Header) && self.input.is_empty()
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

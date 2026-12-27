//! DEFLATE, and the formats of zlib and gzip around it, a chunk at a time.

use flate2::{Compress, Compression, Crc, Decompress, FlushCompress, FlushDecompress, Status};

/// What is added to the output at a time.
pub const STEP: usize = 1 << 15;

const HEADER: &str = "incorrect header check";
const DATA: &str = "invalid compressed data";
pub(crate) const END: &str = "unexpected end of file";

/// A gzip header that says nothing, as zlib writes on Unix.
const GZIP_HEADER: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];

/// Compresses data as `CompressionStream` does.
pub(crate) struct Compressor {
    inner: Compress,
    /// Only `gzip` has one.
    sum: Option<Crc>,
    is_started: bool,
}

impl Compressor {
    /// One for `gzip`, `deflate` or `deflate-raw`.
    pub(crate) fn new(format: &str) -> Self {
        Self {
            inner: Compress::new(Compression::default(), format == "deflate"),
            sum: (format == "gzip").then(Crc::new),
            is_started: false,
        }
    }

    fn start(&mut self) -> Vec<u8> {
        let has_header = self.sum.is_some() && !self.is_started;
        self.is_started = true;
        if has_header {
            GZIP_HEADER.to_vec()
        } else {
            Vec::new()
        }
    }

    pub(crate) fn compress(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut output = self.start();
        if let Some(sum) = &mut self.sum {
            sum.update(bytes);
        }
        deflate(&mut self.inner, bytes, FlushCompress::None, &mut output);
        output
    }

    /// What is left at the end.
    pub(crate) fn finish(&mut self) -> Vec<u8> {
        let mut output = self.start();
        deflate(&mut self.inner, &[], FlushCompress::Finish, &mut output);
        if let Some(sum) = &self.sum {
            output.extend(sum.sum().to_le_bytes());
            output.extend(sum.amount().to_le_bytes());
        }
        output
    }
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

/// Decompresses data as `DecompressionStream` does.
pub(crate) struct Decompressor {
    state: Data,
    is_raw: bool,
}

enum Data {
    Gzip(Gzip),
    Deflate(Decompress),
    Done,
}

impl Decompressor {
    /// One for `gzip`, `deflate` or `deflate-raw`.
    pub(crate) fn new(format: &str) -> Self {
        let is_raw = format == "deflate-raw";
        Self {
            state: if format == "gzip" {
                Data::Gzip(Gzip::default())
            } else {
                Data::Deflate(Decompress::new(!is_raw))
            },
            is_raw,
        }
    }

    /// Adds what the bytes stand for to `output`. The result is whether more follows the end of the
    /// data, or what is wrong.
    pub(crate) fn decompress(
        &mut self,
        input: &[u8],
        output: &mut Vec<u8>,
    ) -> Result<bool, &'static str> {
        let has_more = match &mut self.state {
            // Node ignores what follows raw data.
            Data::Done => return Ok(!self.is_raw && !input.is_empty()),
            Data::Gzip(gzip) => match gzip.decode(input, output)? {
                Some(_) => true,
                None => return Ok(false),
            },
            Data::Deflate(inner) => match inflate(inner, input, output)? {
                Some(end) => !self.is_raw && end < input.len(),
                None => return Ok(false),
            },
        };
        self.state = Data::Done;
        Ok(has_more)
    }

    /// Whether the data may end here.
    pub(crate) fn is_complete(&self) -> bool {
        match &self.state {
            Data::Gzip(gzip) => gzip.is_complete(),
            Data::Deflate(_) => false,
            Data::Done => true,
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

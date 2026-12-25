//! `native:deflate`: zlib's formats, for `node:zlib`.

use trioxide_ecma::{self as js, Call, Completion};
use zlib_rs::{
    Deflate, DeflateConfig, DeflateFlush, Inflate, InflateError, InflateFlush, Method, Status,
    Strategy, crc32::crc32 as add_to_crc32,
};

use crate::codec::{Codec, Problem, Progress, handle};

const FINISH: u8 = 4;

fn number(call: &Call<'_>, index: usize) -> Completion<i32> {
    js::to_int32(&call.argument(index))
}

fn position(total: u64) -> usize {
    usize::try_from(total).expect("no more than there is")
}

struct Deflater {
    inner: Deflate,
    dictionary: Vec<u8>,
}

/// `deflater(windowBits, level, memLevel, strategy, dictionary)`. Negative window bits stand for
/// raw data, and 16 more for gzip's format.
pub fn deflater(call: &Call<'_>) -> Completion {
    let config = DeflateConfig {
        level: number(call, 1)?,
        method: Method::Deflated,
        window_bits: number(call, 0)?,
        mem_level: number(call, 2)?,
        strategy: Strategy::try_from(number(call, 3)?).unwrap_or_default(),
    };
    let mut codec = Deflater {
        inner: Deflate::new_with_config(config),
        dictionary: js::with_bytes(&call.argument(4), <[u8]>::to_vec).unwrap_or_default(),
    };
    let result = codec.set_dictionary();
    Ok(handle(
        result.map(|()| Box::new(codec) as Box<dyn Codec + Send>),
    ))
}

impl Deflater {
    fn set_dictionary(&mut self) -> Result<(), Problem> {
        if self.dictionary.is_empty() {
            return Ok(());
        }
        let result = self.inner.set_dictionary(&self.dictionary);
        // gzip has none, and Node ignores it.
        result.map(|_| ()).or(Ok(()))
    }
}

impl Codec for Deflater {
    fn process(&mut self, input: &[u8], output: &mut [u8], flush: u8) -> Result<Progress, Problem> {
        let flush = DeflateFlush::try_from(i32::from(flush)).unwrap_or_default();
        let (read, written) = (self.inner.total_in(), self.inner.total_out());
        let result = self.inner.compress(input, output, flush);
        let progress = Progress {
            written: position(self.inner.total_out() - written),
            left: input.len() - position(self.inner.total_in() - read),
        };
        match result {
            Ok(Status::BufError)
                if flush == DeflateFlush::Finish && progress.written < output.len() =>
            {
                Err(Problem::end())
            }
            Ok(_) => Ok(progress),
            // Data after the end.
            Err(_) => Err(Problem::new("Zlib error", -2, "Z_STREAM_ERROR")),
        }
    }

    fn reset(&mut self) -> Result<(), Problem> {
        self.inner.reset();
        self.set_dictionary()
    }

    fn set_level(&mut self, level: i32) -> Result<(), Problem> {
        match self.inner.set_level(level) {
            Ok(_) => Ok(()),
            Err(_) => Err(Problem::new(
                "Failed to set parameters",
                -2,
                "Z_STREAM_ERROR",
            )),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Zlib,
    Raw,
    /// Members of gzip's, one after another.
    Gzip,
    /// Either of zlib's and gzip's, as the first byte tells.
    Unknown,
}

struct Inflater {
    inner: Inflate,
    initial: Format,
    format: Format,
    window_bits: u8,
    dictionary: Vec<u8>,
    has_ended: bool,
}

/// `inflater(format, windowBits, dictionary)`, whose format is 0 for zlib's, 1 for raw data, 2
/// for gzip's and 3 for zlib's or gzip's.
pub fn inflater(call: &Call<'_>) -> Completion {
    let format = match number(call, 0)? {
        0 => Format::Zlib,
        1 => Format::Raw,
        2 => Format::Gzip,
        _ => Format::Unknown,
    };
    let window_bits = u8::try_from(number(call, 1)?).unwrap_or(15);
    let mut codec = Inflater {
        inner: Inflate::new(true, 15),
        initial: format,
        format,
        window_bits,
        dictionary: js::with_bytes(&call.argument(2), <[u8]>::to_vec).unwrap_or_default(),
        has_ended: false,
    };
    let result = codec.reset();
    Ok(handle(
        result.map(|()| Box::new(codec) as Box<dyn Codec + Send>),
    ))
}

impl Inflater {
    fn start(&mut self) {
        const GZIP: u8 = 16;
        let bits = match self.format {
            Format::Gzip => self.window_bits + GZIP,
            _ => self.window_bits,
        };
        self.inner = Inflate::new(self.format != Format::Raw, bits);
        self.has_ended = false;
    }

    fn problem(&self, error: InflateError) -> Problem {
        let (number, code) = match error {
            InflateError::NeedDict { .. } => {
                let message = if self.dictionary.is_empty() {
                    "Missing dictionary"
                } else {
                    "Bad dictionary"
                };
                return Problem::new(message, 2, "Z_NEED_DICT");
            }
            InflateError::StreamError => (-2, "Z_STREAM_ERROR"),
            InflateError::DataError => (-3, "Z_DATA_ERROR"),
            InflateError::MemError => (-4, "Z_MEM_ERROR"),
        };
        let message = self.inner.error_message().unwrap_or("Zlib error");
        Problem::new(message, number, code)
    }
}

impl Codec for Inflater {
    fn process(&mut self, input: &[u8], output: &mut [u8], flush: u8) -> Result<Progress, Problem> {
        let mut progress = Progress {
            written: 0,
            left: input.len(),
        };
        if self.format == Format::Unknown
            && let Some(first) = input.first()
        {
            self.format = if *first == 0x1f {
                Format::Gzip
            } else {
                Format::Zlib
            };
            self.start();
        }
        loop {
            let rest = &input[input.len() - progress.left..];
            if self.has_ended {
                // Another member follows, or anything after a zero is ignored.
                if self.format != Format::Gzip || rest.first().is_none_or(|&byte| byte == 0) {
                    return Ok(progress);
                }
                self.start();
            }
            let (read, written) = (self.inner.total_in(), self.inner.total_out());
            let space = &mut output[progress.written..];
            let result = self.inner.decompress(rest, space, InflateFlush::NoFlush);
            progress.left -= position(self.inner.total_in() - read);
            progress.written += position(self.inner.total_out() - written);
            match result {
                Ok(Status::StreamEnd) => self.has_ended = true,
                Ok(_) if flush == FINISH && progress.written < output.len() => {
                    return Err(Problem::end());
                }
                Ok(_) => return Ok(progress),
                Err(error @ InflateError::NeedDict { .. }) => {
                    if self.dictionary.is_empty()
                        || self.inner.set_dictionary(&self.dictionary).is_err()
                    {
                        return Err(self.problem(error));
                    }
                }
                Err(error) => return Err(self.problem(error)),
            }
        }
    }

    fn reset(&mut self) -> Result<(), Problem> {
        self.format = self.initial;
        self.start();
        if self.format == Format::Raw && !self.dictionary.is_empty() {
            let result = self.inner.set_dictionary(&self.dictionary);
            return result
                .map(|_| ())
                .map_err(|_| Problem::new("Failed to set dictionary", -3, "Z_DATA_ERROR"));
        }
        Ok(())
    }
}

/// `crc32(bytes, value)`: a CRC-32 that goes on from another.
pub fn crc32(call: &Call<'_>) -> Completion {
    let start = js::to_uint32(&call.argument(1))?;
    let sum = js::with_bytes(&call.argument(0), |bytes| add_to_crc32(start, bytes));
    Ok(sum.unwrap_or(start).into())
}

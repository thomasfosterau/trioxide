//! The part of `node:zlib` with Zstandard.

use std::collections::VecDeque;

use structured_zstd::{
    decoding::{
        ContentChecksum, DictionaryHandle, FrameDecoder,
        errors::{FrameDecoderError, FrameHeaderError, ReadFrameHeaderError},
        frame_header_input_needed,
    },
    encoding::{CompressionContext, CompressionLevel, CompressionParameters, Strategy},
};
use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::{
    codec::{AnyCodec, Codec, Problem, Progress},
    compression::{Flushes, Format, Made, provide_formats, read_parameters},
};

const END: u8 = 2;
const WINDOW_LOG_MAX: u32 = 100;

/// How much is compressed before the output is looked at.
const STEP: usize = 1 << 17;

const FLUSHES: Flushes = Flushes {
    most: END,
    usual: 0,
    finish: END,
    full: 1,
};

/// The options, as pairs of a parameter's number and its value.
type Parameters = Vec<(u32, i32)>;

fn parameters(options: &Value, most: u32) -> Completion<Parameters> {
    read_parameters(options, most, "ERR_ZSTD_INVALID_PARAM", "zstd")
}

fn dictionary(options: &Value) -> Completion<Vec<u8>> {
    if options.is_nullish() {
        return Ok(Vec::new());
    }
    let dictionary = js::get_v_at(options, js::site!("dictionary"))?;
    Ok(js::with_bytes(&dictionary, <[u8]>::to_vec).unwrap_or_default())
}

/// How much data there is, if the program knows it.
fn size(options: &Value) -> Completion<Option<u64>> {
    if options.is_nullish() {
        return Ok(None);
    }
    let size = js::get_v_at(options, js::site!("pledgedSrcSize"))?;
    if size.is_nullish() {
        return Ok(None);
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it stays in range"
    )]
    Ok(Some(js::to_number(&size)? as u64))
}

struct Compression;

impl Format for Compression {
    const NAME: &'static str = "ZstdCompress";
    const INDEX: usize = 9;
    const FLUSHES: Flushes = FLUSHES;
    const IS_CLASS: bool = true;

    fn create(options: &Value) -> Completion<Made> {
        let parameters = parameters(options, 402)?;
        Made::new(compressor(parameters, dictionary(options)?, size(options)?))
    }
}

struct Decompression;

impl Format for Decompression {
    const NAME: &'static str = "ZstdDecompress";
    const INDEX: usize = 10;
    const FLUSHES: Flushes = FLUSHES;
    const IS_CLASS: bool = true;

    fn create(options: &Value) -> Completion<Made> {
        let parameters = parameters(options, WINDOW_LOG_MAX)?;
        Made::new(decompressor(parameters, &dictionary(options)?))
    }
}

/// Adds the part.
pub fn exports(_: &Call<'_>) -> Completion {
    provide_formats::<Compression, Decompression>(
        "zstd",
        ["zstdCompress", "zstdCompressSync"],
        ["zstdDecompress", "zstdDecompressSync"],
    )
}

struct Compressor {
    inner: CompressionContext,
    parameters: Vec<(u32, i32)>,
    dictionary: Vec<u8>,
    size: Option<u64>,
    output: VecDeque<u8>,
    /// Whether the frame has started, and whether it has ended.
    has_started: bool,
    has_ended: bool,
}

fn compressor(
    parameters: Parameters,
    dictionary: Vec<u8>,
    size: Option<u64>,
) -> Result<AnyCodec, Problem> {
    let mut codec = Compressor {
        inner: CompressionContext::new(CompressionLevel::Default),
        parameters,
        dictionary,
        size,
        output: VecDeque::new(),
        has_started: false,
        has_ended: false,
    };
    codec.reset()?;
    Ok(AnyCodec::Here(Box::new(codec)))
}

fn strategy(number: u32) -> Option<Strategy> {
    Some(match number {
        1 => Strategy::Fast,
        2 => Strategy::Dfast,
        3 => Strategy::Greedy,
        4 => Strategy::Lazy,
        5 => Strategy::Lazy2,
        6 => Strategy::Btlazy2,
        7 => Strategy::Btopt,
        8 => Strategy::Btultra,
        9 => Strategy::Btultra2,
        _ => return None,
    })
}

impl Compressor {
    /// Sets the parameters, by the numbers of `ZSTD_cParameter`.
    fn start(&mut self) -> Option<()> {
        let level = self.parameters.iter().rfind(|(number, _)| *number == 100);
        let level = CompressionLevel::from_level(level.map_or(0, |&(_, level)| level));
        let mut builder = CompressionParameters::builder(level);
        let mut inner = CompressionContext::new(level);
        for &(number, value) in &self.parameters {
            let is_set = value != 0;
            let value = u32::try_from(value).ok();
            builder = match number {
                100 => builder,
                160 => builder.enable_long_distance_matching(is_set),
                200 => {
                    inner.set_content_size_flag(is_set).ok()?;
                    builder
                }
                201 => {
                    inner.set_content_checksum(is_set).ok()?;
                    builder
                }
                202 => {
                    inner.set_dictionary_id_flag(is_set).ok()?;
                    builder
                }
                // Threads, which this doesn't have.
                400..=402 => {
                    value?;
                    builder
                }
                101..=107 | 161..=164 if !is_set => builder,
                101 => builder.window_log(value?),
                102 => builder.hash_log(value?),
                103 => builder.chain_log(value?),
                104 => builder.search_log(value?),
                105 => builder.min_match(value?),
                106 => builder.target_length(value?),
                107 => builder.strategy(strategy(value?)?),
                161 => builder.ldm_hash_log(value?),
                162 => builder.ldm_min_match(value?),
                163 => builder.ldm_bucket_size_log(value?),
                164 => builder.ldm_hash_rate_log(value?),
                _ => return None,
            };
        }
        inner.set_parameters(&builder.build().ok()?).ok()?;
        inner.set_dictionary_from_bytes(&self.dictionary).ok()?;
        self.inner = inner;
        Some(())
    }

    fn compress(&mut self, input: &[u8], space: usize, flush: u8) -> std::io::Result<usize> {
        let is_end = flush >= END;
        if !self.has_started && (!input.is_empty() || flush != 0) {
            let known = is_end.then_some(input.len() as u64);
            if let Some(size) = self.size.or(known) {
                self.inner.set_pledged_content_size(size)?;
            }
            self.has_started = true;
        }
        let mut read = 0;
        while read < input.len() && self.output.len() < space {
            self.has_ended = false;
            let piece = &input[read..input.len().min(read + STEP)];
            let taken = self.inner.write(&mut self.output, piece)?;
            if taken == 0 {
                return Err(std::io::ErrorKind::InvalidInput.into());
            }
            read += taken;
        }
        if read == input.len() && self.output.len() < space {
            if is_end && !self.has_ended {
                self.inner.finish_frame(&mut self.output)?;
                self.has_ended = true;
            } else if flush == 1 && self.has_started && !self.has_ended {
                self.inner.flush(&mut self.output)?;
            }
        }
        Ok(input.len() - read)
    }
}

impl Codec for Compressor {
    fn process(&mut self, input: &[u8], output: &mut [u8], flush: u8) -> Result<Progress, Problem> {
        let left = self.compress(input, output.len(), flush);
        // What can go wrong is only a size other than the one that was promised.
        let left = left
            .map_err(|_| Problem::new("Src size is incorrect", 72, "ZSTD_error_srcSize_wrong"))?;
        let written = std::io::Read::read(&mut self.output, output).unwrap_or(0);
        // The queue may be in two pieces.
        let more = std::io::Read::read(&mut self.output, &mut output[written..]).unwrap_or(0);
        Ok(Progress {
            written: written + more,
            left,
        })
    }

    fn reset(&mut self) -> Result<(), Problem> {
        self.output.clear();
        self.has_started = false;
        self.has_ended = false;
        self.start().ok_or_else(|| {
            let code = "ERR_ZLIB_INITIALIZATION_FAILED";
            Problem::new("Setting parameter failed", -1, code)
        })
    }
}

enum Stage {
    Header,
    /// How many bytes of a frame without data are left.
    Skipping(usize),
    Data,
    Ended,
}

struct Decompressor {
    inner: FrameDecoder,
    dictionary: Option<DictionaryHandle>,
    /// Input that isn't a whole block yet.
    input: Vec<u8>,
    stage: Stage,
}

fn decompressor(parameters: Parameters, dictionary: &[u8]) -> Result<AnyCodec, Problem> {
    let wrong = |message| Problem::new(message, -1, "ERR_ZLIB_INITIALIZATION_FAILED");
    let mut inner = FrameDecoder::new();
    inner.set_content_checksum(ContentChecksum::Verify);
    for (number, value) in parameters {
        let is_set = value == 0
            || number == WINDOW_LOG_MAX
                && (10..=31).contains(&value)
                && inner.set_max_window_size(1 << value).is_ok();
        if !is_set {
            return Err(wrong("Setting parameter failed"));
        }
    }
    let dictionary = if dictionary.is_empty() {
        None
    } else {
        let own = DictionaryHandle::from_serialized_or_raw_content(dictionary);
        Some(own.map_err(|_| wrong("Failed to load zstd dictionary"))?)
    };
    Ok(AnyCodec::Anywhere(Box::new(Decompressor {
        inner,
        dictionary,
        input: Vec::new(),
        stage: Stage::Header,
    })))
}

fn problem(error: &FrameDecoderError) -> Problem {
    use FrameDecoderError as Error;
    let (message, number, code) = match error {
        Error::ReadFrameHeaderError(ReadFrameHeaderError::BadMagicNumber(_)) => {
            return unknown();
        }
        Error::WindowSizeTooBig { .. }
        | Error::FrameHeaderError(FrameHeaderError::WindowTooBig { .. })
        | Error::FailedToInitialize(FrameHeaderError::WindowTooBig { .. }) => (
            "Frame requires too much memory for decoding",
            16,
            "ZSTD_error_frameParameter_windowTooLarge",
        ),
        Error::ReadFrameHeaderError(_) => (
            "Unsupported frame parameter",
            14,
            "ZSTD_error_frameParameter_unsupported",
        ),
        Error::ChecksumMismatch { .. } => (
            "Restored data doesn't match checksum",
            22,
            "ZSTD_error_checksum_wrong",
        ),
        Error::DictNotProvided { .. } | Error::DictIdMismatch { .. } => {
            ("Dictionary mismatch", 32, "ZSTD_error_dictionary_wrong")
        }
        _ => (
            "Data corruption detected",
            20,
            "ZSTD_error_corruption_detected",
        ),
    };
    Problem::new(message, number, code)
}

fn unknown() -> Problem {
    Problem::new("Unknown frame descriptor", 10, "ZSTD_error_prefix_unknown")
}

impl Decompressor {
    /// Reads a frame's header if it's complete.
    fn read_header(&mut self) -> Result<bool, Problem> {
        let needed = frame_header_input_needed(&self.input, false).map_err(|_| unknown())?;
        if self.input.is_empty() || self.input.len() < needed {
            return Ok(false);
        }
        let mut rest = self.input.as_slice();
        let result = match &self.dictionary {
            Some(dictionary) => self.inner.reset_with_dict_handle(&mut rest, dictionary),
            None => self.inner.reset(&mut rest),
        };
        self.stage = match result {
            Ok(()) => Stage::Data,
            Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame {
                length,
                ..
            })) => Stage::Skipping(usize::try_from(length).unwrap_or(usize::MAX)),
            Err(error) => return Err(problem(&error)),
        };
        let read = match self.stage {
            Stage::Skipping(_) => needed,
            _ => self.input.len() - rest.len(),
        };
        self.input.drain(..read);
        Ok(true)
    }
}

impl Codec for Decompressor {
    fn process(&mut self, input: &[u8], output: &mut [u8], _: u8) -> Result<Progress, Problem> {
        if matches!(self.stage, Stage::Ended) {
            return Ok(Progress {
                written: 0,
                left: input.len(),
            });
        }
        self.input.extend_from_slice(input);
        let mut written = 0;
        loop {
            match self.stage {
                Stage::Header => {
                    if !self.read_header()? {
                        break;
                    }
                }
                Stage::Skipping(count) => {
                    let taken = count.min(self.input.len());
                    self.input.drain(..taken);
                    if taken < count {
                        self.stage = Stage::Skipping(count - taken);
                        break;
                    }
                    self.stage = Stage::Header;
                }
                Stage::Data => {
                    let result = self
                        .inner
                        .decode_from_to(&self.input, &mut output[written..]);
                    let (read, count) = result.map_err(|error| problem(&error))?;
                    self.input.drain(..read);
                    written += count;
                    if self.inner.is_finished() && self.inner.can_collect() == 0 {
                        self.stage = Stage::Ended;
                    } else if written == output.len() || (read == 0 && count == 0) {
                        break;
                    }
                }
                Stage::Ended => break,
            }
        }
        // Only what follows the end is left. The rest is kept here.
        let left = match self.stage {
            Stage::Ended => std::mem::take(&mut self.input).len().min(input.len()),
            _ => 0,
        };
        Ok(Progress { written, left })
    }

    fn reset(&mut self) -> Result<(), Problem> {
        self.input.clear();
        self.stage = Stage::Header;
        Ok(())
    }
}

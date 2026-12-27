//! The content codings of HTTP, a chunk at a time.
//!
//! As lenient as curl and undici: what a body that breaks off meant so far still counts.

use std::io::Write;

use brotli_decompressor::DecompressorWriter;
use flate2::Decompress;

use crate::zlib::{Gzip, STEP, inflate};

pub(crate) enum Decoder {
    Gzip(Gzip),
    /// `deflate`, which should have zlib's header but doesn't always. `None` before the first
    /// byte, which tells.
    Deflate(Option<Decompress>),
    Brotli(Box<DecompressorWriter<Vec<u8>>>),
    /// The data has ended. The rest is ignored.
    Done,
}

impl Decoder {
    /// For the name of a coding in lower case, if it is known.
    pub(crate) fn of(coding: &str) -> Option<Self> {
        Some(match coding {
            "gzip" | "x-gzip" => Self::Gzip(Gzip::default()),
            "deflate" => Self::Deflate(None),
            "br" => Self::Brotli(Box::new(DecompressorWriter::new(Vec::new(), STEP))),
            _ => return None,
        })
    }

    /// Adds what some bytes stand for to `output`, or says what is wrong with them.
    pub(crate) fn decode(
        &mut self,
        input: &[u8],
        output: &mut Vec<u8>,
    ) -> Result<(), &'static str> {
        match self {
            Self::Done => {}
            Self::Gzip(gzip) => {
                if gzip.decode(input, output)?.is_some() {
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

//! `native:decode`: the content codings of HTTP, a chunk at a time.
//!
//! As lenient as curl and undici: what a body that breaks off meant so far still counts.

use std::{cell::RefCell, io::Write};

use brotli_decompressor::DecompressorWriter;
use flate2::Decompress;
use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::zlib::{Gzip, STEP, inflate};

enum Decoder {
    Gzip(Gzip),
    /// `deflate`, which should have zlib's header but doesn't always. `None` before the first
    /// byte, which tells.
    Deflate(Option<Decompress>),
    Brotli(Box<DecompressorWriter<Vec<u8>>>),
    /// The data has ended. The rest is ignored.
    Done,
}

/// `decoder(coding)`: a function that takes bytes and returns those they stand for, or what is
/// wrong with them.
pub fn decoder(call: &Call<'_>) -> Completion {
    let coding = crate::text(call, 0)?;
    let decoder = RefCell::new(match coding.as_ascii() {
        Some("gzip" | "x-gzip") => Decoder::Gzip(Gzip::default()),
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

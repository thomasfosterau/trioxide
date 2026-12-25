//! `native:brotli`: Brotli, for `node:zlib`.

use brotli::{
    BrotliDecompressStream, BrotliResult, BrotliState, HeapAlloc, HuffmanCode,
    enc::{
        StandardAlloc,
        encode::{BrotliEncoderOperation, BrotliEncoderParameter, BrotliEncoderStateStruct},
    },
};
use trioxide_ecma::{self as js, Call, Completion};

use crate::codec::{Codec, Problem, Progress, handle};

const FINISH: u8 = 2;

/// The options, as pairs of a parameter's number and its value.
fn parameters(call: &Call<'_>) -> Completion<Vec<(u32, u32)>> {
    let numbers = js::create_list_from_array_like(&call.argument(0))?;
    let mut parameters = Vec::new();
    for [number, value] in numbers.as_chunks().0 {
        parameters.push((js::to_uint32(number)?, js::to_uint32(value)?));
    }
    Ok(parameters)
}

struct Compressor {
    inner: BrotliEncoderStateStruct<StandardAlloc>,
    parameters: Vec<(u32, u32)>,
}

/// `compressor(parameters)`.
pub fn compressor(call: &Call<'_>) -> Completion {
    let mut codec = Compressor {
        inner: BrotliEncoderStateStruct::new(StandardAlloc::default()),
        parameters: parameters(call)?,
    };
    let result = codec.reset();
    Ok(handle(
        result.map(|()| Box::new(codec) as Box<dyn Codec + Send>),
    ))
}

fn parameter(number: u32) -> Option<BrotliEncoderParameter> {
    use BrotliEncoderParameter as Parameter;
    Some(match number {
        0 => Parameter::BROTLI_PARAM_MODE,
        1 => Parameter::BROTLI_PARAM_QUALITY,
        2 => Parameter::BROTLI_PARAM_LGWIN,
        3 => Parameter::BROTLI_PARAM_LGBLOCK,
        4 => Parameter::BROTLI_PARAM_DISABLE_LITERAL_CONTEXT_MODELING,
        5 => Parameter::BROTLI_PARAM_SIZE_HINT,
        6 => Parameter::BROTLI_PARAM_LARGE_WINDOW,
        _ => return None,
    })
}

impl Codec for Compressor {
    fn process(&mut self, input: &[u8], output: &mut [u8], flush: u8) -> Result<Progress, Problem> {
        let operation = match flush {
            1 => BrotliEncoderOperation::BROTLI_OPERATION_FLUSH,
            FINISH => BrotliEncoderOperation::BROTLI_OPERATION_FINISH,
            3 => BrotliEncoderOperation::BROTLI_OPERATION_EMIT_METADATA,
            _ => BrotliEncoderOperation::BROTLI_OPERATION_PROCESS,
        };
        let (mut left, mut read) = (input.len(), 0);
        let (mut space, mut written) = (output.len(), 0);
        let is_done = self.inner.compress_stream(
            operation,
            &mut left,
            input,
            &mut read,
            &mut space,
            output,
            &mut written,
            &mut None,
            &mut |_, _, _, _| (),
        );
        if is_done {
            Ok(Progress { written, left })
        } else {
            let code = "ERR_BROTLI_COMPRESSION_FAILED";
            Err(Problem::new("Compression failed", -1, code))
        }
    }

    fn reset(&mut self) -> Result<(), Problem> {
        self.inner = BrotliEncoderStateStruct::new(StandardAlloc::default());
        for &(number, value) in &self.parameters {
            // The two that the crate doesn't have only tune how it compresses.
            if let Some(parameter) = parameter(number)
                && !self.inner.set_parameter(parameter, value)
            {
                let code = "ERR_ZLIB_INITIALIZATION_FAILED";
                return Err(Problem::new("Setting parameter failed", -1, code));
            }
        }
        Ok(())
    }
}

type State = BrotliState<HeapAlloc<u8>, HeapAlloc<u32>, HeapAlloc<HuffmanCode>>;

struct Decompressor {
    inner: Box<State>,
    is_large: bool,
}

/// `decompressor(parameters)`.
pub fn decompressor(call: &Call<'_>) -> Completion {
    const LARGE_WINDOW: u32 = 1;
    let is_large = parameters(call)?
        .iter()
        .any(|&(number, value)| number == LARGE_WINDOW && value != 0);
    let inner = Decompressor::start(is_large);
    Ok(handle(Ok(Box::new(Decompressor { inner, is_large }))))
}

impl Decompressor {
    fn start(is_large: bool) -> Box<State> {
        let (bytes, numbers) = (HeapAlloc::new(0), HeapAlloc::new(0));
        let codes = HeapAlloc::new(HuffmanCode::default());
        Box::new(if is_large {
            BrotliState::new(bytes, numbers, codes)
        } else {
            BrotliState::new_strict(bytes, numbers, codes)
        })
    }
}

impl Codec for Decompressor {
    fn process(&mut self, input: &[u8], output: &mut [u8], flush: u8) -> Result<Progress, Problem> {
        let (mut left, mut read) = (input.len(), 0);
        let (mut space, mut written) = (output.len(), 0);
        let result = BrotliDecompressStream(
            &mut left,
            &mut read,
            input,
            &mut space,
            &mut written,
            output,
            &mut 0,
            &mut self.inner,
        );
        match result {
            BrotliResult::ResultFailure => {
                let number = self.inner.error_code as i32;
                let name = format!("{:?}", self.inner.error_code);
                let name = name.trim_start_matches("BROTLI_DECODER");
                Err(Problem::new(
                    "Decompression failed",
                    number,
                    format!("ERR_{name}"),
                ))
            }
            BrotliResult::NeedsMoreInput if flush == FINISH => Err(Problem::end()),
            _ => Ok(Progress { written, left }),
        }
    }

    fn reset(&mut self) -> Result<(), Problem> {
        self.inner = Self::start(self.is_large);
        Ok(())
    }
}

//! `native:websocket`: what a client of the WebSocket protocol (RFC 6455) sends, and compressed
//! messages (RFC 7692).

use std::cell::RefCell;

use flate2::{Decompress, FlushDecompress, Status};
use sha1::{Digest, Sha1};
use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::{buffer, zlib::STEP};

/// What the server adds to the client's key to show that it knows the protocol.
const SUFFIX: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// The end of compressed data that messages leave out.
const TAIL: [u8; 4] = [0, 0, 0xff, 0xff];

fn random<const LENGTH: usize>() -> [u8; LENGTH] {
    let mut bytes = [0; LENGTH];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    bytes
}

fn base64(bytes: &[u8]) -> String {
    buffer::encode_base64(bytes, buffer::BASE64, true)
}

/// `handshake()`: a random key, and what the server has to answer to it.
pub fn handshake(_call: &Call<'_>) -> Completion {
    let key = base64(&random::<16>());
    let answer = base64(&Sha1::digest(format!("{key}{SUFFIX}")));
    Ok(js::create_array_from_list([key.as_str().into(), answer.as_str().into()]).into())
}

/// `frame(opcode, data)`: the only frame of a message, whose data are bytes or text. It is masked,
/// as all that clients send.
pub fn frame(call: &Call<'_>) -> Completion {
    let mut data = Vec::new();
    buffer::append(&mut data, &call.argument(1), &Value::Undefined);
    let opcode = u8::try_from(crate::size(call, 0, 0)?).unwrap_or_default();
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
    Ok(js::create_uint8_array(output).into())
}

/// `inflater(limit)`: a function that decompresses the data of frames. Its second argument is
/// whether a message ends. It returns the data, `undefined` if there would be more of it than the
/// limit, or what is wrong.
pub fn inflater(call: &Call<'_>) -> Completion {
    let limit = crate::size(call, 0, usize::MAX)?;
    let state = RefCell::new(Decompress::new(false));
    Ok(js::native_closure("inflate", move |call| {
        let is_last = js::to_boolean(&call.argument(1));
        let tail: &[u8] = if is_last { &TAIL } else { &[] };
        let inner = &mut *state.borrow_mut();
        let mut output = Vec::new();
        let mut result = Ok(true);
        js::with_bytes(&call.argument(0), |bytes| {
            for input in [bytes, tail] {
                if result == Ok(true) {
                    result = inflate(inner, input, limit, &mut output);
                }
            }
        });
        Ok(match result {
            Ok(true) => buffer::create(output),
            Ok(false) => Value::Undefined,
            Err(problem) => problem.into(),
        })
    }))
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

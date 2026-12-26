//! `Uint8Array` to and from base64 and hexadecimal (ECMA-262 §23.3).

use super::typed_array::{self, Element, with_bytes, with_bytes_mut};
use crate::{
    Call, Completion, JsString, Object, Throw, Value, builtins::Slots, error, get_v_at, literal,
    object_literal, site, to_boolean,
};

/// The digits of base64.
pub(super) const DIGITS: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// Those of base64url.
const URL_DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub(super) fn encode(bytes: &[u8], digits: &[u8; 64], is_padded: bool) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let part = |index: usize| u32::from(chunk.get(index).copied().unwrap_or(0));
        let bits = part(0) << 16 | part(1) << 8 | part(2);
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(digits[(bits >> (18 - 6 * index) & 63) as usize].into());
            } else if is_padded {
                out.push('=');
            }
        }
    }
    out
}

/// What decoding does with a last chunk of fewer than four digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastChunk {
    Loose,
    Strict,
    StopBeforePartial,
}

/// How far a string was decoded.
struct Decoded {
    read: usize,
    bytes: Vec<u8>,
    error: Option<&'static str>,
}

/// `FromBase64`.
struct Decoder<'t> {
    text: &'t [u16],
    is_url: bool,
    last_chunk: LastChunk,
    /// How many bytes there is room for.
    room: usize,
}

const INVALID_CHARACTER: &str = "Found a character that cannot be part of a valid base64 string.";
const INCOMPLETE: &str = "The base64 input terminates with a single character, excluding padding.";
const MISSING_PADDING: &str = "Missing padding in the base64 string.";
const EXTRA_BITS: &str = "The base64 input has extra bits in its last digit.";

impl Decoder<'_> {
    /// `SkipAsciiWhitespace`.
    fn skip(&self, mut index: usize) -> usize {
        while matches!(self.text.get(index), Some(0x09 | 0x0a | 0x0c | 0x0d | 0x20)) {
            index += 1;
        }
        index
    }

    fn digit(&self, unit: u16) -> Option<u8> {
        Some(match (u8::try_from(unit).ok()?, self.is_url) {
            (byte @ b'A'..=b'Z', _) => byte - b'A',
            (byte @ b'a'..=b'z', _) => byte - b'a' + 26,
            (byte @ b'0'..=b'9', _) => byte - b'0' + 52,
            (b'+', false) | (b'-', true) => 62,
            (b'/', false) | (b'_', true) => 63,
            _ => return None,
        })
    }

    fn decode(&self) -> Decoded {
        let mut decoded = Decoded {
            read: 0,
            bytes: Vec::new(),
            error: None,
        };
        decoded.error = self.decode_into(&mut decoded).err();
        decoded
    }

    fn decode_into(&self, out: &mut Decoded) -> Result<(), &'static str> {
        if self.room == 0 {
            return Ok(());
        }
        out.bytes
            .reserve(self.room.min(self.text.len().div_ceil(4) * 3));
        let mut index = 0;
        // The digits of a chunk, and how many there are.
        let (mut bits, mut count) = (0_u32, 0_usize);
        loop {
            index = self.skip(index);
            let Some(&unit) = self.text.get(index) else {
                if count > 0 {
                    match self.last_chunk {
                        LastChunk::StopBeforePartial => return Ok(()),
                        LastChunk::Strict => return Err(MISSING_PADDING),
                        LastChunk::Loose if count == 1 => return Err(INCOMPLETE),
                        LastChunk::Loose => finish(bits, count, false, out)?,
                    }
                }
                out.read = self.text.len();
                return Ok(());
            };
            index += 1;
            if unit == u16::from(b'=') {
                return self.decode_padding(index, bits, count, out);
            }
            let digit = self.digit(unit).ok_or(INVALID_CHARACTER)?;
            let room = self.room - out.bytes.len();
            if room < 3 && count == room + 1 {
                return Ok(());
            }
            bits = bits << 6 | u32::from(digit);
            count += 1;
            if count == 4 {
                out.bytes.extend_from_slice(&bits.to_be_bytes()[1..]);
                (bits, count) = (0, 0);
                out.read = index;
                if out.bytes.len() == self.room {
                    return Ok(());
                }
            }
        }
    }

    /// What follows the first `=`.
    fn decode_padding(
        &self,
        index: usize,
        bits: u32,
        count: usize,
        out: &mut Decoded,
    ) -> Result<(), &'static str> {
        if count < 2 {
            return Err(INVALID_CHARACTER);
        }
        let mut index = self.skip(index);
        if count == 2 {
            match self.text.get(index) {
                None if self.last_chunk == LastChunk::StopBeforePartial => return Ok(()),
                None => return Err(MISSING_PADDING),
                Some(&unit) if unit == u16::from(b'=') => index = self.skip(index + 1),
                Some(_) => {}
            }
        }
        if index < self.text.len() {
            return Err(INVALID_CHARACTER);
        }
        finish(bits, count, self.last_chunk == LastChunk::Strict, out)?;
        out.read = self.text.len();
        Ok(())
    }
}

/// `DecodeFinalBase64Chunk`, of two or three digits.
fn finish(bits: u32, count: usize, is_strict: bool, out: &mut Decoded) -> Result<(), &'static str> {
    let bits = bits << (6 * (4 - count));
    let [_, first, second, third] = bits.to_be_bytes();
    let (bytes, extra) = if count == 2 {
        (&[first][..], second)
    } else {
        (&[first, second][..], third)
    };
    if is_strict && extra != 0 {
        return Err(EXTRA_BITS);
    }
    out.bytes.extend_from_slice(bytes);
    Ok(())
}

/// `FromHex`.
fn decode_hex(text: &[u16], room: usize) -> Decoded {
    let mut decoded = Decoded {
        read: 0,
        bytes: Vec::new(),
        error: None,
    };
    if !text.len().is_multiple_of(2) {
        decoded.error = Some("Input string must contain hex characters in even length");
        return decoded;
    }
    let digit = |unit: u16| char::from_u32(unit.into())?.to_digit(16);
    decoded.bytes.reserve(room.min(text.len() / 2));
    for pair in text.as_chunks::<2>().0.iter().take(room) {
        let byte = digit(pair[0]).zip(digit(pair[1]));
        let byte = byte.and_then(|(high, low)| u8::try_from(high << 4 | low).ok());
        let Some(byte) = byte else {
            decoded.error = Some("Input string must contain hex characters in even length");
            break;
        };
        decoded.bytes.push(byte);
        decoded.read += 2;
    }
    decoded
}

fn invalid(message: &str) -> Throw {
    error::syntax_error(message)
}

/// `ValidateUint8Array`.
fn this_bytes<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Value> {
    match call.this.as_object().map(Object::slots) {
        Some(Slots::TypedArray(array)) if array.element == Element::Uint8 => Ok(call.this),
        _ => Err(super::incompatible_receiver(method, call.this)),
    }
}

/// How many bytes the array has, unless its buffer is detached.
fn length_of(array: &Value, method: &str) -> Completion<usize> {
    match array.as_object().map(Object::slots) {
        Some(Slots::TypedArray(own)) => own.length().ok_or_else(|| typed_array::detached(method)),
        _ => unreachable!("checked before"),
    }
}

/// The units of the first argument, which must be a string.
fn text(call: &Call<'_>) -> Completion<Vec<u16>> {
    match call.borrowed(0) {
        Value::String(text) => Ok(text.to_units()),
        other => Err(error::type_error(&format!(
            "{} is not a string",
            error::describe(other)
        ))),
    }
}

/// `GetOptionsObject`: `None` for `undefined`.
fn options(value: &Value) -> Completion<Option<&Value>> {
    match value {
        Value::Undefined => Ok(None),
        Value::Object(_) => Ok(Some(value)),
        _ => Err(error::type_error(&format!(
            "{} is not an object",
            error::describe(value)
        ))),
    }
}

fn wrong_option(name: &str, value: &Value) -> Throw {
    let value = error::describe(value);
    error::type_error(&format!("{value} is not a valid value for option {name}"))
}

/// Whether the option `alphabet` asks for base64url.
fn is_url(options: &Value) -> Completion<bool> {
    match get_v_at(options, site!("alphabet"))? {
        Value::Undefined => Ok(false),
        Value::String(name) if name == *"base64" => Ok(false),
        Value::String(name) if name == *"base64url" => Ok(true),
        other => Err(wrong_option("alphabet", &other)),
    }
}

fn decoding_options(value: &Value) -> Completion<(bool, LastChunk)> {
    let Some(options) = options(value)? else {
        return Ok((false, LastChunk::Loose));
    };
    let is_url = is_url(options)?;
    let last_chunk = match get_v_at(options, site!("lastChunkHandling"))? {
        Value::Undefined => LastChunk::Loose,
        Value::String(name) if name == *"loose" => LastChunk::Loose,
        Value::String(name) if name == *"strict" => LastChunk::Strict,
        Value::String(name) if name == *"stop-before-partial" => LastChunk::StopBeforePartial,
        other => return Err(wrong_option("lastChunkHandling", &other)),
    };
    Ok((is_url, last_chunk))
}

fn new_array(decoded: Decoded) -> Completion {
    match decoded.error {
        Some(message) => Err(invalid(message)),
        None => Ok(typed_array::from_bytes(decoded.bytes).into()),
    }
}

/// Writes what was decoded, also what came before an error (`SetUint8ArrayBytes`).
fn store(array: &Value, decoded: &Decoded) -> Completion {
    let written = decoded.bytes.len();
    with_bytes_mut(array, |bytes| {
        bytes[..written].copy_from_slice(&decoded.bytes);
    });
    if let Some(message) = decoded.error {
        return Err(invalid(message));
    }
    let keys = literal!["read".into(), "written".into()];
    Ok(object_literal(keys, [decoded.read.into(), written.into()]).into())
}

pub(super) fn set_up(constructor: &Object, prototype: &Object) {
    constructor.methods(&[
        ("fromBase64", 1, |call| {
            let text = text(call)?;
            let (is_url, last_chunk) = decoding_options(call.borrowed(1))?;
            let decoder = Decoder {
                text: &text,
                is_url,
                last_chunk,
                room: usize::MAX,
            };
            new_array(decoder.decode())
        }),
        ("fromHex", 1, |call| {
            new_array(decode_hex(&text(call)?, usize::MAX))
        }),
    ]);
    prototype.methods(&[
        ("setFromBase64", 1, |call| {
            let method = "Uint8Array.prototype.setFromBase64";
            let array = this_bytes(call, method)?;
            typed_array::check_writable(array, || method.to_owned())?;
            let text = text(call)?;
            let (is_url, last_chunk) = decoding_options(call.borrowed(1))?;
            let decoder = Decoder {
                text: &text,
                is_url,
                last_chunk,
                room: length_of(array, method)?,
            };
            store(array, &decoder.decode())
        }),
        ("setFromHex", 1, |call| {
            let method = "Uint8Array.prototype.setFromHex";
            let array = this_bytes(call, method)?;
            typed_array::check_writable(array, || method.to_owned())?;
            let text = text(call)?;
            store(array, &decode_hex(&text, length_of(array, method)?))
        }),
        ("toBase64", 0, |call| {
            let method = "Uint8Array.prototype.toBase64";
            let array = this_bytes(call, method)?;
            let (mut digits, mut is_padded) = (DIGITS, true);
            if let Some(options) = options(call.borrowed(0))? {
                if is_url(options)? {
                    digits = URL_DIGITS;
                }
                is_padded = !to_boolean(&get_v_at(options, site!("omitPadding"))?);
            }
            length_of(array, method)?;
            let text = with_bytes(array, |bytes| encode(bytes, digits, is_padded));
            Ok(text.unwrap_or_default().into())
        }),
        ("toHex", 0, |call| {
            let method = "Uint8Array.prototype.toHex";
            let array = this_bytes(call, method)?;
            length_of(array, method)?;
            let text = with_bytes(array, |bytes| {
                let digit = |value: u8| char::from(b"0123456789abcdef"[usize::from(value)]);
                bytes
                    .iter()
                    .flat_map(|byte| [digit(byte >> 4), digit(byte & 15)])
                    .collect::<String>()
            });
            Ok(JsString::from(text.unwrap_or_default().as_str()).into())
        }),
    ]);
}

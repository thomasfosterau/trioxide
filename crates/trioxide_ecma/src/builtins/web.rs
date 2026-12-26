//! The globals of the Encoding and HTML standards that Node programs use most: `TextEncoder`,
//! `TextDecoder`, `atob` and `btoa`.

use std::cell::RefCell;

use crate::{
    Attributes, Call, Completion, JsString, Object, StringBuilder, Throw, Units, Value,
    builtins::{Slots, create_from_constructor, dom_exception, typed_array},
    error, get_v, get_v_at, key, literal, object_literal,
    realm::{Intrinsics, intrinsics},
    site, to_boolean, to_string,
};

/// What a `TextDecoder` was made with, and the bytes of a character that isn't complete yet.
#[derive(Debug)]
pub(crate) struct TextDecoder {
    encoding: Encoding,
    is_fatal: bool,
    ignores_mark: bool,
    pending: RefCell<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

impl Encoding {
    fn from_label(label: &str) -> Option<Self> {
        Some(match label.trim().to_ascii_lowercase().as_str() {
            "utf-8" | "utf8" | "unicode-1-1-utf-8" => Self::Utf8,
            "utf-16le" | "utf-16" | "ucs-2" | "unicode" => Self::Utf16Le,
            "utf-16be" => Self::Utf16Be,
            "latin1" | "iso-8859-1" | "windows-1252" | "ascii" | "us-ascii" | "l1" => {
                Self::Windows1252
            }
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16Le => "utf-16le",
            Self::Utf16Be => "utf-16be",
            Self::Windows1252 => "windows-1252",
        }
    }
}

/// The characters of windows-1252 from 0x80 to 0x9F.
const WINDOWS_1252: [u16; 32] = [
    0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0x8D, 0x017D, 0x8F, 0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
];

/// A string as UTF-8, with U+FFFD for unpaired surrogates.
fn encode(text: &JsString) -> Vec<u8> {
    text.as_ascii().map_or_else(
        || String::from_utf16_lossy(&text.to_units()).into_bytes(),
        |text| text.as_bytes().to_vec(),
    )
}

/// `encodeInto`: as many whole characters as fit.
fn encode_into(call: &Call<'_>) -> Completion {
    let text = to_string(call.borrowed(0))?;
    let target = call.argument(1);
    let array = match target.as_object().map(Object::slots) {
        Some(Slots::TypedArray(array)) if array.is_bytes() => array,
        _ => {
            return Err(error::type_error(
                "The \"dest\" argument must be an instance of Uint8Array.",
            ));
        }
    };
    let room = array.length().unwrap_or(0);
    let mut bytes = Vec::with_capacity(room.min(text.len()));
    if let Units::Latin1(units) = text.units() {
        let ascii = units.iter().take(room).take_while(|unit| unit.is_ascii());
        bytes.extend(ascii);
    }
    let mut read = bytes.len();
    while let Some((point, width)) = text.code_point_at(read) {
        let character = char::from_u32(point).unwrap_or('\u{fffd}');
        if bytes.len() + character.len_utf8() > room {
            break;
        }
        bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
        read += width;
    }
    array.write_bytes(0, &bytes);
    let keys = literal![key!("read"), key!("written")];
    Ok(object_literal(keys, [read.into(), bytes.len().into()]).into())
}

fn invalid_data(encoding: Encoding) -> Throw {
    let error = error::type_error(&format!(
        "The encoded data was not valid for encoding {}",
        encoding.name()
    ));
    if let Value::Object(object) = error.value() {
        object.define(
            key!("code"),
            "ERR_ENCODING_INVALID_ENCODED_DATA".into(),
            Attributes::ALL,
        );
    }
    error
}

impl TextDecoder {
    fn decode(&self, bytes: &[u8], is_stream: bool) -> Completion<JsString> {
        let mut input = self.pending.take();
        input.extend_from_slice(bytes);
        let (text, rest) = match self.encoding {
            Encoding::Utf8 => decode_utf8(&input, is_stream, self.is_fatal)
                .ok_or_else(|| invalid_data(self.encoding))?,
            Encoding::Windows1252 => {
                let units: Vec<u16> = input
                    .iter()
                    .map(|&byte| match byte {
                        0x80..0xA0 => WINDOWS_1252[usize::from(byte - 0x80)],
                        byte => byte.into(),
                    })
                    .collect();
                (JsString::from_utf16(&units), 0)
            }
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let units: Vec<u16> = input
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| {
                        if self.encoding == Encoding::Utf16Le {
                            u16::from_le_bytes([pair[0], pair[1]])
                        } else {
                            u16::from_be_bytes([pair[0], pair[1]])
                        }
                    })
                    .collect();
                let rest = input.len() % 2;
                if self.is_fatal && (rest == 1 && !is_stream || String::from_utf16(&units).is_err())
                {
                    return Err(invalid_data(self.encoding));
                }
                let mut text = String::from_utf16_lossy(&units);
                if rest == 1 && !is_stream {
                    text.push('\u{fffd}');
                }
                (text.into(), rest)
            }
        };
        if is_stream {
            self.pending.replace(input.split_off(input.len() - rest));
        }
        Ok(
            if !self.ignores_mark && text.code_unit_at(0) == Some(0xFEFF) {
                text.substring(1, text.len())
            } else {
                text
            },
        )
    }
}

/// Decodes UTF-8, and says how many bytes at the end may be the start of a character. `None`
/// if the bytes are invalid and `is_fatal`.
fn decode_utf8(mut input: &[u8], is_stream: bool, is_fatal: bool) -> Option<(JsString, usize)> {
    let mut out = StringBuilder::default();
    loop {
        match std::str::from_utf8(input) {
            Ok(text) => {
                out.push_str(text);
                return Some((out.finish(), 0));
            }
            Err(problem) => {
                let (valid, rest) = input.split_at(problem.valid_up_to());
                out.push_str(std::str::from_utf8(valid).unwrap_or_default());
                let Some(length) = problem.error_len() else {
                    if is_stream {
                        return Some((out.finish(), rest.len()));
                    }
                    if is_fatal {
                        return None;
                    }
                    out.push_str("\u{fffd}");
                    return Some((out.finish(), 0));
                };
                if is_fatal {
                    return None;
                }
                out.push_str("\u{fffd}");
                input = &rest[length..];
            }
        }
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn btoa(call: &Call<'_>) -> Completion {
    let text = to_string(call.borrowed(0))?;
    let bytes: Option<Vec<u8>> = text
        .to_units()
        .iter()
        .map(|&unit| u8::try_from(unit).ok())
        .collect();
    let bytes =
        bytes.ok_or_else(|| dom_exception::throw("InvalidCharacterError", "Invalid character"))?;
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let part = |index: usize| u32::from(chunk.get(index).copied().unwrap_or(0));
        let bits = part(0) << 16 | part(1) << 8 | part(2);
        for index in 0..4 {
            out.push(if index <= chunk.len() {
                BASE64[(bits >> (18 - 6 * index) & 63) as usize].into()
            } else {
                '='
            });
        }
    }
    Ok(out.into())
}

fn atob(call: &Call<'_>) -> Completion {
    let error = |message| dom_exception::throw("InvalidCharacterError", message);
    let text = to_string(call.borrowed(0))?.to_string();
    let text: Vec<u8> = text
        .bytes()
        .filter(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\x0c' | b'\r'))
        .collect();
    let padding = text.iter().rev().take_while(|&&byte| byte == b'=').count();
    let is_padded = text.len().is_multiple_of(4);
    let text = &text[..text.len() - padding.min(2)];
    if text.iter().any(|byte| !BASE64.contains(byte)) {
        return Err(error("Invalid character"));
    }
    if text.len() % 4 == 1 {
        return Err(error("The string to be decoded is not correctly encoded."));
    }
    if padding > 0 && !is_padded {
        return Err(error("Invalid character"));
    }
    let mut units = Vec::with_capacity(text.len() * 3 / 4);
    for chunk in text.chunks(4) {
        let mut bits = 0_u32;
        for index in 0..4 {
            let digit = match chunk.get(index) {
                Some(byte) => BASE64.iter().position(|digit| digit == byte).unwrap_or(0),
                None => 0,
            };
            bits = bits << 6 | u32::try_from(digit).unwrap_or(0);
        }
        for index in 0..chunk.len() - 1 {
            units.push(u16::from(bits.to_be_bytes()[index + 1]));
        }
    }
    Ok(JsString::from_utf16(&units).into())
}

pub(super) fn set_up(realm: &Intrinsics) {
    let encoder = &realm.text_encoder_prototype;
    realm.constructor("TextEncoder", 0, encoder, |call| {
        let prototype = &intrinsics().text_encoder_prototype;
        Ok(create_from_constructor(call, "TextEncoder", prototype, Slots::Ordinary)?.into())
    });
    encoder.methods(&[
        ("encode", 0, |call| {
            let text = match call.argument(0) {
                Value::Undefined => JsString::empty(),
                value => to_string(&value)?,
            };
            Ok(typed_array::from_bytes(encode(&text)).into())
        }),
        ("encodeInto", 2, encode_into),
    ]);
    encoder.getter("encoding", |_| Ok("utf-8".into()));
    encoder.enumerate(&["encode", "encodeInto", "encoding"]);
    encoder.to_string_tag("TextEncoder");

    let decoder = &realm.text_decoder_prototype;
    realm.constructor("TextDecoder", 0, decoder, |call| {
        let label = match call.argument(0) {
            Value::Undefined => "utf-8".to_owned(),
            label => to_string(&label)?.to_string(),
        };
        let encoding = Encoding::from_label(&label).ok_or_else(|| {
            error::range_error(&format!("The \"{label}\" encoding is not supported"))
        })?;
        let options = call.argument(1);
        let option = |name: crate::PropertyKey| {
            if options.is_nullish() {
                return Ok(false);
            }
            Ok(to_boolean(&get_v(&options, &name)?))
        };
        let slots = Slots::TextDecoder(Box::new(TextDecoder {
            encoding,
            is_fatal: option(key!("fatal"))?,
            ignores_mark: option(key!("ignoreBOM"))?,
            pending: RefCell::default(),
        }));
        let prototype = &intrinsics().text_decoder_prototype;
        Ok(create_from_constructor(call, "TextDecoder", prototype, slots)?.into())
    });
    decoder.methods(&[("decode", 0, |call| {
        let decoder = this_decoder(call)?;
        let bytes = match call.argument(0) {
            Value::Undefined => Vec::new(),
            value => typed_array::bytes_of(&value).ok_or_else(|| {
                error::type_error(
                    "The \"list\" argument must be an instance of SharedArrayBuffer, \
                     ArrayBuffer or ArrayBufferView.",
                )
            })?,
        };
        let options = call.argument(1);
        let is_stream = !options.is_nullish() && to_boolean(&get_v_at(&options, site!("stream"))?);
        Ok(decoder.decode(&bytes, is_stream)?.into())
    })]);
    decoder.getter("encoding", |call| {
        Ok(this_decoder(call)?.encoding.name().into())
    });
    decoder.getter("fatal", |call| Ok(this_decoder(call)?.is_fatal.into()));
    decoder.getter("ignoreBOM", |call| {
        Ok(this_decoder(call)?.ignores_mark.into())
    });
    decoder.enumerate(&["decode", "encoding", "fatal", "ignoreBOM"]);
    decoder.to_string_tag("TextDecoder");

    realm
        .global
        .methods(&[("atob", 1, atob), ("btoa", 1, btoa)]);
}

fn this_decoder<'v>(call: &Call<'v>) -> Completion<&'v TextDecoder> {
    match call.this.as_object().map(Object::slots) {
        Some(Slots::TextDecoder(decoder)) => Ok(decoder),
        _ => Err(super::incompatible_receiver("TextDecoder", call.this)),
    }
}

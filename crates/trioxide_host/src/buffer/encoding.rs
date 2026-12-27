//! Strings to bytes and back in the encodings of Node.

use trioxide_ecma::{self as js, Call, JsString, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Encoding {
    Utf8,
    Utf16,
    Latin1,
    Ascii,
    Base64,
    Base64Url,
    Hex,
}

impl Encoding {
    fn from_label(label: &str) -> Option<Self> {
        Some(match label.to_ascii_lowercase().as_str() {
            "utf8" | "utf-8" => Self::Utf8,
            "ucs2" | "ucs-2" | "utf16le" | "utf-16le" => Self::Utf16,
            "latin1" | "binary" => Self::Latin1,
            "ascii" => Self::Ascii,
            "base64" => Self::Base64,
            "base64url" => Self::Base64Url,
            "hex" => Self::Hex,
            _ => return None,
        })
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf8",
            Self::Utf16 => "utf16le",
            Self::Latin1 => "latin1",
            Self::Ascii => "ascii",
            Self::Base64 => "base64",
            Self::Base64Url => "base64url",
            Self::Hex => "hex",
        }
    }

    /// The encoding that a value names, if it does.
    #[cfg(feature = "streams")]
    pub(crate) fn of_name(name: &Value) -> Option<Self> {
        match name {
            Value::String(name) => Self::named(name),
            _ => None,
        }
    }

    /// The encoding that a name stands for.
    pub(crate) fn named(name: &JsString) -> Option<Self> {
        Self::from_label(name.as_ascii()?)
    }

    /// An argument's encoding. UTF-8 if there is none.
    pub(crate) fn of(call: &Call<'_>, index: usize) -> Self {
        match call.borrowed(index) {
            Value::String(name) => Self::named(name).unwrap_or(Self::Utf8),
            _ => Self::Utf8,
        }
    }

    /// Whether the bytes of ASCII text in this encoding are the text itself.
    pub(super) fn keeps_ascii(self) -> bool {
        matches!(self, Self::Utf8 | Self::Latin1 | Self::Ascii)
    }
}

pub(crate) const BASE64: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// The bytes of a string.
pub(crate) fn encode(text: &JsString, encoding: Encoding) -> Vec<u8> {
    match encoding {
        encoding if encoding.keeps_ascii() && text.as_ascii().is_some() => {
            text.as_ascii().unwrap_or_default().as_bytes().to_vec()
        }
        Encoding::Utf8 => String::from_utf16_lossy(&text.to_units()).into_bytes(),
        Encoding::Utf16 => text
            .to_units()
            .iter()
            .flat_map(|u| u.to_le_bytes())
            .collect(),
        Encoding::Latin1 | Encoding::Ascii => {
            text.to_units().iter().map(|u| u.to_le_bytes()[0]).collect()
        }
        Encoding::Base64 | Encoding::Base64Url => decode_base64(&text.to_units()),
        Encoding::Hex => text
            .to_units()
            .as_chunks::<2>()
            .0
            .iter()
            .map_while(|pair| {
                let digit = |unit: u16| char::from_u32(unit.into())?.to_digit(16);
                u8::try_from(digit(pair[0])? << 4 | digit(pair[1])?).ok()
            })
            .collect(),
    }
}

/// Reads both alphabets, skips what is in neither, and stops at the padding.
fn decode_base64(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(units.len() / 4 * 3 + 2);
    let (mut bits, mut count) = (0_u32, 0);
    for &unit in units {
        let digit = match u8::try_from(unit) {
            Ok(byte @ b'A'..=b'Z') => byte - b'A',
            Ok(byte @ b'a'..=b'z') => byte - b'a' + 26,
            Ok(byte @ b'0'..=b'9') => byte - b'0' + 52,
            Ok(b'+' | b'-') => 62,
            Ok(b'/' | b'_') => 63,
            Ok(b'=') => break,
            _ => continue,
        };
        bits = bits << 6 | u32::from(digit);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from(bits >> count & 0xff).unwrap_or(0));
        }
    }
    out
}

pub(crate) fn encode_base64(bytes: &[u8], alphabet: &[u8; 64], is_padded: bool) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let part = |index: usize| u32::from(chunk.get(index).copied().unwrap_or(0));
        let bits = part(0) << 16 | part(1) << 8 | part(2);
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(alphabet[(bits >> (18 - 6 * index) & 63) as usize].into());
            } else if is_padded {
                out.push('=');
            }
        }
    }
    out
}

/// Latin-1 text.
pub(crate) fn latin1(bytes: &[u8]) -> JsString {
    match std::str::from_utf8(bytes) {
        Ok(text) if text.is_ascii() => text.into(),
        _ => {
            let units: Vec<u16> = bytes.iter().map(|&byte| byte.into()).collect();
            JsString::from_utf16(&units)
        }
    }
}

/// The text that bytes are.
pub(crate) fn decode(bytes: &[u8], encoding: Encoding) -> JsString {
    match encoding {
        Encoding::Utf8 => match std::str::from_utf8(bytes) {
            Ok(text) => text.into(),
            Err(_) => String::from_utf8_lossy(bytes).as_ref().into(),
        },
        Encoding::Utf16 => {
            let units = bytes.as_chunks::<2>().0.iter();
            let units: Vec<u16> = units.map(|pair| u16::from_le_bytes(*pair)).collect();
            JsString::from_utf16(&units)
        }
        Encoding::Latin1 => latin1(bytes),
        Encoding::Ascii => {
            let bytes: Vec<u8> = bytes.iter().map(|byte| byte & 0x7f).collect();
            latin1(&bytes)
        }
        Encoding::Base64 => encode_base64(bytes, BASE64, true).into(),
        Encoding::Base64Url => encode_base64(bytes, BASE64_URL, false).into(),
        Encoding::Hex => {
            let mut out = String::with_capacity(bytes.len() * 2);
            for byte in bytes {
                for digit in [byte >> 4, byte & 15] {
                    out.push(char::from(b"0123456789abcdef"[usize::from(digit)]));
                }
            }
            out.into()
        }
    }
}

/// The bytes of a string in an encoding, or of a view.
#[cfg(any(feature = "tcp", feature = "udp"))]
pub(crate) fn append(out: &mut Vec<u8>, data: &Value, encoding: &Value) {
    if let Value::String(text) = data {
        let encoding = match encoding {
            Value::String(name) => Encoding::named(name),
            _ => None,
        };
        let encoding = encoding.unwrap_or(Encoding::Utf8);
        match text.as_ascii() {
            Some(text) if encoding.keeps_ascii() => out.extend_from_slice(text.as_bytes()),
            _ => out.extend(encode(text, encoding)),
        }
    } else {
        js::with_bytes(data, |bytes| out.extend_from_slice(bytes));
    }
}

/// How many bytes a string has, for `Buffer.byteLength`.
pub(crate) fn byte_length(text: &JsString, encoding: Encoding) -> usize {
    match encoding {
        Encoding::Latin1 | Encoding::Ascii => text.len(),
        Encoding::Utf16 => text.len() * 2,
        Encoding::Hex => text.len() / 2,
        // From the length alone, as Node does.
        Encoding::Base64 | Encoding::Base64Url => {
            let is_padding = |back: &usize| {
                let index = text.len().checked_sub(*back);
                index.is_some_and(|index| text.code_unit_at(index) == Some(61))
            };
            (text.len() - (1..=2).take_while(is_padding).count()) * 3 / 4
        }
        Encoding::Utf8 => match text.as_ascii() {
            Some(text) => text.len(),
            None => encode(text, encoding).len(),
        },
    }
}

/// Writes a string into `target`, as many whole characters as fit, and returns how many bytes
/// that were.
pub(super) fn write(target: &mut [u8], text: &JsString, encoding: Encoding) -> usize {
    let encoded;
    let bytes = match text.as_ascii() {
        Some(text) if encoding.keeps_ascii() => text.as_bytes(),
        _ => {
            encoded = encode(text, encoding);
            &encoded
        }
    };
    let mut count = bytes.len().min(target.len());
    match encoding {
        Encoding::Utf8 => {
            while bytes.get(count).is_some_and(|byte| byte & 0xc0 == 0x80) {
                count -= 1;
            }
        }
        Encoding::Utf16 => count -= count % 2,
        _ => {}
    }
    target[..count].copy_from_slice(&bytes[..count]);
    count
}

//! `native:buffer`: strings to bytes and back in the encodings of Node.

use std::cell::RefCell;

use trioxide_ecma::{self as js, Call, Completion, JsString, Object, Value};

thread_local! {
    static PROTOTYPE: RefCell<Option<Object>> = const { RefCell::new(None) };
}

/// `set_prototype(prototype)`: what new buffers inherit from.
pub fn set_prototype(call: &Call<'_>) -> Completion {
    PROTOTYPE.replace(call.argument(0).as_object().cloned());
    Ok(Value::Undefined)
}

/// A new `Buffer`.
pub(crate) fn create(bytes: Vec<u8>) -> Value {
    let prototype = PROTOTYPE.with_borrow(Clone::clone);
    js::uint8_array(bytes, prototype.unwrap_or_default()).into()
}

/// Whether a value is a `Buffer`, and not of a class that extends it.
#[cfg(feature = "streams")]
pub(crate) fn is_plain(value: &Value) -> Completion<bool> {
    let prototype = js::object_prototype_of(value)?;
    let is_buffer =
        PROTOTYPE.with_borrow(|own| own.is_some() && prototype.as_object() == own.as_ref());
    Ok(is_buffer && js::with_bytes(value, |_| ()).is_some())
}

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

    /// The encoding with a name, if there is one.
    #[cfg(feature = "streams")]
    pub(crate) fn named(name: &Value) -> Option<Self> {
        match name {
            Value::String(name) => name.as_ascii().and_then(Self::from_label),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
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

    /// An argument's encoding, which `node:buffer` has checked. UTF-8 if there is none.
    pub(crate) fn of(call: &Call<'_>, index: usize) -> Self {
        match call.argument(index) {
            Value::String(name) => {
                Self::from_label(name.as_ascii().unwrap_or_default()).unwrap_or(Self::Utf8)
            }
            _ => Self::Utf8,
        }
    }
}

pub(crate) const BASE64: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub(crate) fn encode(text: &JsString, encoding: Encoding) -> Vec<u8> {
    match encoding {
        Encoding::Utf8 | Encoding::Latin1 | Encoding::Ascii if text.as_ascii().is_some() => {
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
#[cfg(feature = "tcp")]
pub(crate) fn append(out: &mut Vec<u8>, data: &Value, encoding: &Value) {
    if let Value::String(text) = data {
        let encoding = match encoding {
            Value::String(name) => name.as_ascii().and_then(Encoding::from_label),
            _ => None,
        };
        match text.as_ascii() {
            Some(text)
                if !matches!(
                    encoding,
                    Some(Encoding::Utf16 | Encoding::Base64 | Encoding::Base64Url | Encoding::Hex)
                ) =>
            {
                out.extend_from_slice(text.as_bytes());
            }
            _ => out.extend(encode(text, encoding.unwrap_or(Encoding::Utf8))),
        }
    } else {
        js::with_bytes(data, |bytes| out.extend_from_slice(bytes));
    }
}

/// `encoding(name)`: an encoding's usual name, or `undefined`.
pub fn encoding(call: &Call<'_>) -> Completion {
    Ok(match call.argument(0) {
        Value::String(name) => name
            .as_ascii()
            .and_then(Encoding::from_label)
            .map_or(Value::Undefined, |encoding| encoding.name().into()),
        _ => Value::Undefined,
    })
}

/// `alloc(length)`.
pub fn alloc(call: &Call<'_>) -> Completion {
    let length = crate::size(call, 0, 0)?;
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(length).is_err() {
        return Err(js::range_error("Array buffer allocation failed"));
    }
    bytes.resize(length, 0);
    Ok(create(bytes))
}

/// `from_string(text, encoding)`.
pub fn from_string(call: &Call<'_>) -> Completion {
    Ok(create(encode(
        &crate::text(call, 0)?,
        Encoding::of(call, 1),
    )))
}

/// `from_bytes(view)`: a copy.
pub fn from_bytes(call: &Call<'_>) -> Completion {
    let bytes = js::with_bytes(&call.argument(0), <[u8]>::to_vec);
    Ok(create(bytes.unwrap_or_default()))
}

/// `byte_length(text, encoding)`.
pub fn byte_length(call: &Call<'_>) -> Completion {
    let text = crate::text(call, 0)?;
    let encoding = Encoding::of(call, 1);
    Ok(match encoding {
        Encoding::Utf8 | Encoding::Latin1 | Encoding::Ascii if text.as_ascii().is_some() => {
            text.len()
        }
        Encoding::Latin1 | Encoding::Ascii => text.len(),
        Encoding::Utf16 => text.len() * 2,
        Encoding::Hex => text.len() / 2,
        // From the length alone, as Node does.
        Encoding::Base64 | Encoding::Base64Url => {
            let padding = (1..=2)
                .take_while(|&back| {
                    text.len() >= back && text.code_unit_at(text.len() - back) == Some(61)
                })
                .count();
            (text.len() - padding) * 3 / 4
        }
        Encoding::Utf8 => encode(&text, encoding).len(),
    }
    .into())
}

/// `to_string(view, encoding, start, end)`.
pub fn to_string(call: &Call<'_>) -> Completion {
    let start = crate::size(call, 2, 0)?;
    let end = crate::size(call, 3, usize::MAX)?;
    let encoding = Encoding::of(call, 1);
    let text = js::with_bytes(&call.argument(0), |bytes| {
        let end = end.min(bytes.len());
        decode(bytes.get(start..end).unwrap_or(&[]), encoding)
    });
    Ok(text.unwrap_or_else(JsString::empty).into())
}

/// `write(view, text, offset, length, encoding)`: how many bytes fit, in whole characters.
pub fn write(call: &Call<'_>) -> Completion {
    let encoding = Encoding::of(call, 4);
    let bytes = encode(&crate::text(call, 1)?, encoding);
    let offset = crate::size(call, 2, 0)?;
    let length = crate::size(call, 3, usize::MAX)?;
    let written = js::with_bytes_mut(&call.argument(0), |target| {
        let target = target.get_mut(offset..).unwrap_or(&mut []);
        let mut count = bytes.len().min(target.len()).min(length);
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
    });
    Ok(written.unwrap_or(0).into())
}

/// `copy(source, target, targetStart, sourceStart, sourceEnd)`: how many bytes it copied.
pub fn copy(call: &Call<'_>) -> Completion {
    let to = crate::size(call, 2, 0)?;
    let from = crate::size(call, 3, 0)?;
    let end = crate::size(call, 4, usize::MAX)?;
    // Copied first: both may show the same buffer.
    let bytes = js::with_bytes(&call.argument(0), |source| {
        source
            .get(from..end.min(source.len()))
            .unwrap_or(&[])
            .to_vec()
    });
    let bytes = bytes.unwrap_or_default();
    let copied = js::with_bytes_mut(&call.argument(1), |target| {
        let target = target.get_mut(to..).unwrap_or(&mut []);
        let count = bytes.len().min(target.len());
        target[..count].copy_from_slice(&bytes[..count]);
        count
    });
    Ok(copied.unwrap_or(0).into())
}

/// `concat(views, length)`: cut off or filled with zeros to `length`.
pub fn concat(call: &Call<'_>) -> Completion {
    let length = crate::size(call, 1, usize::MAX)?;
    let mut out = Vec::new();
    for part in js::create_list_from_array_like(&call.argument(0))? {
        js::with_bytes(&part, |bytes| out.extend_from_slice(bytes));
    }
    if length != usize::MAX {
        out.resize(length, 0);
    }
    Ok(create(out))
}

/// `compare(a, b)`: -1, 0 or 1.
pub fn compare(call: &Call<'_>) -> Completion {
    let (a, b) = (call.argument(0), call.argument(1));
    let order = js::with_bytes(&a, |a| js::with_bytes(&b, |b| a.cmp(b))).flatten();
    Ok((order.unwrap_or(std::cmp::Ordering::Equal) as i32).into())
}

/// `fill(view, pattern view, start, end)`.
pub fn fill(call: &Call<'_>) -> Completion {
    let start = crate::size(call, 2, 0)?;
    let end = crate::size(call, 3, usize::MAX)?;
    let pattern = js::with_bytes(&call.argument(1), <[u8]>::to_vec).unwrap_or_default();
    js::with_bytes_mut(&call.argument(0), |target| {
        let end = end.min(target.len());
        let target = target.get_mut(start..end).unwrap_or(&mut []);
        for (byte, value) in target.iter_mut().zip(pattern.iter().cycle()) {
            *byte = *value;
        }
    });
    Ok(Value::Undefined)
}

/// `index_of(view, searched view, from, isLast)`, with `from` in range: -1 if it isn't there.
pub fn index_of(call: &Call<'_>) -> Completion {
    let from = crate::size(call, 2, 0)?;
    let is_last = js::to_boolean(&call.argument(3));
    let (own, search) = (call.argument(0), call.argument(1));
    let found = js::with_bytes(&own, |own| {
        js::with_bytes(&search, |search| {
            let last = own.len().checked_sub(search.len())?;
            let matches = |&at: &usize| own[at..].starts_with(search);
            if is_last {
                (0..=last.min(from)).rev().find(matches)
            } else {
                (from..=last).find(matches)
            }
        })
    });
    Ok(match found.flatten().flatten() {
        Some(index) => index.into(),
        None => (-1).into(),
    })
}

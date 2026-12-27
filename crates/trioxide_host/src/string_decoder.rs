//! `node:string_decoder`: bytes that come in chunks as text, without cutting characters.

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Value};

use crate::{
    buffer::{self, Encoding, decode},
    errors,
};

thread_local! {
    /// The property with a decoder's [`State`], as Node has it.
    static STATE: js::Symbol = js::Symbol::new(Some("kNativeDecoder".into()));
}

/// The start of a character whose end is in the next chunk: up to four bytes, how many more it
/// needs, how many there are, and the encoding.
type State = [u8; 7];
const MISSING: usize = 4;
const KEPT: usize = 5;
const ENCODING: usize = 6;

/// The number that Node gives an encoding.
fn number_of(encoding: Encoding) -> u8 {
    match encoding {
        Encoding::Ascii => 0,
        Encoding::Utf8 => 1,
        Encoding::Base64 => 2,
        Encoding::Utf16 => 3,
        Encoding::Latin1 => 4,
        Encoding::Hex => 5,
        Encoding::Base64Url => 7,
    }
}

fn numbered(number: u8) -> Encoding {
    match number {
        0 => Encoding::Ascii,
        2 => Encoding::Base64,
        3 => Encoding::Utf16,
        4 => Encoding::Latin1,
        5 => Encoding::Hex,
        7 => Encoding::Base64Url,
        _ => Encoding::Utf8,
    }
}

/// `StringDecoder(encoding)`, which programs also call on objects of their own.
fn construct(call: &Call<'_>) -> Completion {
    let encoding = match call.borrowed(0) {
        Value::Undefined | Value::Null => Some(Encoding::Utf8),
        Value::String(name) if name.is_empty() => Some(Encoding::Utf8),
        name => Encoding::named(&js::to_string(name)?),
    };
    let Some(encoding) = encoding else {
        let name = js::to_string(call.borrowed(0))?;
        let message = format!("Unknown encoding: {name}");
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_UNKNOWN_ENCODING",
            &message,
        ));
    };
    let made = match (call.new_target, call.this) {
        (None, Value::Object(this)) => this.clone(),
        (None, _) => return Err(js::type_error("Cannot set properties of undefined")),
        (Some(_), _) => {
            let prototype = js::get_v_at(&call.function.into(), js::site!("prototype"))?;
            let default = prototype.as_object().cloned().unwrap_or_default();
            Object::create(Some(js::prototype_for(call, &default)?))
        }
    };
    let mut state: State = [0; 7];
    state[ENCODING] = number_of(encoding);
    made.define_value("encoding", encoding.name(), Attributes::ALL);
    let key = STATE.with(Clone::clone);
    made.define_value(key, buffer::create(state.to_vec()), Attributes::ALL);
    Ok(if call.new_target.is_some() {
        made.into()
    } else {
        Value::Undefined
    })
}

fn state_of(decoder: &Value) -> Completion {
    js::get_v(decoder, &STATE.with(Clone::clone).into())
}

/// Changes the state of a decoder.
fn change<T>(state: &Value, change: impl FnOnce(&mut State) -> T) -> Completion<T> {
    let changed = js::with_bytes_mut(state, |bytes| {
        let state = bytes.first_chunk_mut::<7>()?;
        state[KEPT] = state[KEPT].min(4);
        Some(change(state))
    });
    changed.flatten().ok_or_else(|| {
        js::coded_error(
            ErrorKind::Type,
            "ERR_INVALID_THIS",
            "Value of \"this\" must be of type StringDecoder",
        )
    })
}

/// How many bytes at the end of a chunk are the start of a character, and how many it lacks.
fn cut(bytes: &[u8], encoding: Encoding) -> (u8, u8) {
    let Some(&last) = bytes.last() else {
        return (0, 0);
    };
    match encoding {
        Encoding::Utf8 if last >= 0x80 => {
            for (count, byte) in (1..=4).zip(bytes.iter().rev()) {
                let length = match byte {
                    0x80..0xc0 => continue,
                    0xc0..0xe0 => 2,
                    0xe0..0xf0 => 3,
                    0xf0..0xf8 => 4,
                    _ => 0,
                };
                return if count < length {
                    (count, length - count)
                } else {
                    (0, 0)
                };
            }
            (0, 0)
        }
        Encoding::Utf16 if bytes.len() % 2 == 1 => (1, 1),
        // The first half of a surrogate pair.
        Encoding::Utf16 if last & 0xfc == 0xd8 => (2, 2),
        Encoding::Base64 | Encoding::Base64Url => match bytes.len() % 3 {
            1 => (1, 2),
            2 => (2, 1),
            _ => (0, 0),
        },
        _ => (0, 0),
    }
}

/// Adds the bytes that a kept character lacks, and returns how many there were.
fn complete(state: &mut State, bytes: &[u8]) -> usize {
    let mut count = bytes.len().min(state[MISSING].into());
    if numbered(state[ENCODING]) == Encoding::Utf8
        && let Some(other) = bytes[..count].iter().position(|it| it & 0xc0 != 0x80)
    {
        // Another character begins before this one is complete.
        count = other;
        state[MISSING] = u8::try_from(count).unwrap_or(0);
    }
    for &byte in &bytes[..count] {
        let kept = usize::from(state[KEPT]).min(3);
        state[kept] = byte;
        state[KEPT] += 1;
        state[MISSING] -= 1;
    }
    count
}

/// The text of a kept character, which is forgotten.
fn take(state: &mut State) -> JsString {
    let text = decode(&state[..state[KEPT].into()], numbered(state[ENCODING]));
    state[KEPT] = 0;
    state[MISSING] = 0;
    text
}

fn decode_chunk(state: &mut State, mut bytes: &[u8]) -> (JsString, JsString) {
    let encoding = numbered(state[ENCODING]);
    let mut start = JsString::empty();
    if state[MISSING] > 0 {
        bytes = &bytes[complete(state, bytes)..];
        if state[MISSING] == 0 {
            start = take(state);
        }
    }
    if bytes.is_empty() || state[MISSING] > 0 {
        return (start, JsString::empty());
    }
    let (count, missing) = cut(bytes, encoding);
    let (whole, kept) = bytes.split_at(bytes.len() - usize::from(count));
    state[..kept.len()].copy_from_slice(kept);
    (state[KEPT], state[MISSING]) = (count, missing);
    (start, decode(whole, encoding))
}

fn joined(start: &JsString, end: &JsString) -> Completion {
    if start.is_empty() {
        return Ok(end.clone().into());
    }
    Ok(js::concat(&[js::Part::text(start), js::Part::text(end)])?.into())
}

/// A decoder for the library itself.
#[cfg(feature = "crypto")]
pub(crate) struct Decoder(State);

#[cfg(feature = "crypto")]
impl Decoder {
    pub(crate) fn new(encoding: Encoding) -> Self {
        let mut state: State = [0; 7];
        state[ENCODING] = number_of(encoding);
        Self(state)
    }

    pub(crate) fn encoding(&self) -> Encoding {
        numbered(self.0[ENCODING])
    }

    /// The text of the characters that are complete, or all that is left at the end.
    pub(crate) fn decode(&mut self, bytes: &[u8], is_end: bool) -> Completion {
        let (start, end) = decode_chunk(&mut self.0, bytes);
        let text = joined(&start, &end)?;
        if !is_end {
            return Ok(text);
        }
        joined(&js::to_string(&text)?, &rest_of(&mut self.0))
    }
}

/// What is left at the end.
fn rest_of(state: &mut State) -> JsString {
    // Half of a code unit is nothing.
    if numbered(state[ENCODING]) == Encoding::Utf16 {
        state[KEPT] -= state[KEPT] % 2;
    }
    take(state)
}

/// `write(chunk)`: the text of the characters that are complete.
fn write(call: &Call<'_>) -> Completion {
    let chunk = call.borrowed(0);
    if let Value::String(_) = chunk {
        return Ok(chunk.clone());
    }
    if js::viewed_part(chunk).is_none() {
        return Err(errors::invalid_type(
            "buf",
            "an instance of Buffer, TypedArray, or DataView",
            chunk,
        ));
    }
    let state = state_of(call.this)?;
    // The state is a buffer too, which a chunk could be.
    let mut own = change(&state, |state| *state)?;
    let decoded = js::with_bytes(chunk, |bytes| decode_chunk(&mut own, bytes));
    let (start, end) = decoded.unwrap_or_else(|| (JsString::empty(), JsString::empty()));
    change(&state, |state| *state = own)?;
    joined(&start, &end)
}

/// `end(chunk)`: the same and what is left.
fn end(call: &Call<'_>) -> Completion {
    let text = match call.borrowed(0) {
        Value::Undefined => JsString::empty(),
        chunk => {
            let method = js::Method::member(call.this, js::site!("write"))?;
            js::to_string(&method.call(std::slice::from_ref(chunk), "this.write")?)?
        }
    };
    let rest = change(&state_of(call.this)?, rest_of)?;
    joined(&text, &rest)
}

/// `text(chunk, offset)`, which starts again.
fn text(call: &Call<'_>) -> Completion {
    change(&state_of(call.this)?, |state| {
        state[KEPT] = 0;
        state[MISSING] = 0;
    })?;
    let chunk = js::Method::member(call.borrowed(0), js::site!("slice"))?;
    let rest = chunk.call(&[call.argument(1)], "buf.slice")?;
    js::Method::member(call.this, js::site!("write"))?.call(&[rest], "this.write")
}

fn last_char(call: &Call<'_>) -> Completion {
    let state = state_of(call.this)?;
    js::Method::member(&state, js::site!("subarray"))?.call(&[0.into(), 4.into()], "subarray")
}

/// `new StringDecoder(encoding)`.
#[cfg(any(feature = "readline", feature = "streams"))]
pub(crate) fn decoder(encoding: &Value) -> Completion {
    let exports = crate::exports!(make_exports()?);
    let class = js::get_v_at(&exports.into(), js::site!("StringDecoder"))?;
    js::evaluate_new(&class, std::slice::from_ref(encoding), "StringDecoder")
}

/// The exports of `node:string_decoder`.
pub fn exports(_: &Call<'_>) -> Completion {
    let exports = crate::exports!(make_exports()?);
    Ok(exports.into())
}

fn make_exports() -> Completion<Object> {
    let (class, prototype) = js::native_class("StringDecoder", 1, None, construct)?;
    prototype.define_functions(&[("write", 1, write), ("end", 1, end), ("text", 2, text)]);
    let accessors: [(&str, js::Code); 3] = [
        ("lastChar", last_char),
        ("lastNeed", |call| {
            let missing = change(&state_of(call.this)?, |state| state[MISSING])?;
            Ok(u32::from(missing).into())
        }),
        ("lastTotal", |call| {
            let total = change(&state_of(call.this)?, |state| state[KEPT] + state[MISSING])?;
            Ok(u32::from(total).into())
        }),
    ];
    for (name, get) in accessors {
        prototype.define_accessor(name, get, None, Attributes::ALL);
    }
    let exports = Object::new();
    exports.define_value("StringDecoder", class, Attributes::ALL);
    Ok(exports)
}

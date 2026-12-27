//! What the functions of `node:fs` take, and what is wrong with what they get.

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, JsString, Object, Value};

use super::{
    failure::shown,
    operation::at,
    system::{self, O_APPEND, O_CREAT, O_EXCL, O_RDONLY, O_RDWR, O_SYNC, O_TRUNC, O_WRONLY},
};
use crate::{
    buffer::{self, Encoding},
    errors::{self, check_integer, invalid_type, invalid_value, out_of_range},
    util::types::is_view,
};

pub(super) const MAX_INT32: f64 = 2_147_483_647.0;
pub(super) const MAX_UINT32: f64 = 4_294_967_295.0;

/// How a name of the system's is given to the program.
#[derive(Debug, Clone, Copy)]
pub(super) enum Text {
    Buffer,
    Encoded(Encoding),
}

impl Text {
    pub fn give(self, name: std::ffi::OsString) -> Value {
        match self {
            Self::Buffer => buffer::create(system::bytes(name)),
            Self::Encoded(Encoding::Utf8) => match name.into_string() {
                Ok(name) => name.into(),
                Err(name) => shown(name.as_ref()),
            },
            Self::Encoded(encoding) => buffer::decode(&system::bytes(name), encoding).into(),
        }
    }
}

/// The options that a function got, which may be only an encoding.
#[derive(Debug, Clone, Default)]
pub(super) struct Options {
    /// The object, or `undefined`.
    pub own: Value,
    pub encoding: Value,
    pub signal: Value,
}

impl Options {
    pub fn check(options: &Value) -> Completion<Self> {
        let own = match options {
            Value::Undefined | Value::Null => return Ok(Self::default()),
            Value::String(_) => {
                let own = Self {
                    encoding: options.clone(),
                    ..Self::default()
                };
                own.check_encoding()?;
                return Ok(own);
            }
            Value::Object(object) if object.is_callable() => return Ok(Self::default()),
            Value::Object(_) => options.clone(),
            _ => {
                let expected = "one of type string or object";
                return Err(invalid_type("options", expected, options));
            }
        };
        let own = Self {
            encoding: js::get_v_at(&own, js::site!("encoding"))?,
            signal: js::get_v_at(&own, js::site!("signal"))?,
            own,
        };
        own.check_encoding()?;
        check_signal(&own.signal, false)?;
        Ok(own)
    }

    fn check_encoding(&self) -> Completion<()> {
        let is_known = match &self.encoding {
            Value::String(name) => {
                name.is_empty()
                    || name.as_ascii() == Some("buffer")
                    || Encoding::named(name).is_some()
            }
            encoding => !js::to_boolean(encoding),
        };
        if is_known {
            return Ok(());
        }
        Err(invalid_value(
            "encoding",
            &self.encoding,
            "is invalid encoding",
        ))
    }

    /// An option, or `undefined`.
    pub fn get(&self, name: &str) -> Completion {
        if self.own.is_undefined() {
            return Ok(Value::Undefined);
        }
        js::get_v(&self.own, &name.into())
    }

    /// The encoding for text, which is UTF-8 if there is none.
    pub fn text_encoding(&self) -> Encoding {
        encoding_of(&self.encoding)
    }

    pub fn has_encoding(&self) -> bool {
        js::to_boolean(&self.encoding)
    }

    pub fn is_buffer(&self) -> bool {
        matches!(&self.encoding, Value::String(name) if name.as_ascii() == Some("buffer"))
    }

    pub fn text(&self) -> Text {
        if self.is_buffer() {
            Text::Buffer
        } else {
            Text::Encoded(self.text_encoding())
        }
    }
}

pub(super) fn encoding_of(name: &Value) -> Encoding {
    match name {
        Value::String(name) => Encoding::named(name).unwrap_or(Encoding::Utf8),
        _ => Encoding::Utf8,
    }
}

/// An option that is an `AbortSignal` if it is there.
pub(super) fn check_signal(signal: &Value, may_be_null: bool) -> Completion<()> {
    let is_signal = match signal {
        Value::Undefined => true,
        Value::Null => may_be_null,
        Value::Object(object) => {
            !object.is_callable() && object.has_property(&js::key!("aborted"))?
        }
        _ => false,
    };
    if is_signal {
        return Ok(());
    }
    let expected = "an instance of AbortSignal";
    Err(invalid_type("options.signal", expected, signal))
}

/// `checkOptions(options, otherwise)` for the modules in JavaScript: an object with the options.
pub(super) fn checked_options(call: &Call<'_>) -> Completion {
    let options = call.borrowed(0);
    let checked = Options::check(options)?;
    if !checked.own.is_undefined() {
        return Ok(checked.own);
    }
    let own = Object::new();
    if !call.borrowed(1).is_undefined() {
        js::copy_data_properties(&own, call.borrowed(1), &[])?;
    }
    if !checked.encoding.is_undefined() {
        own.define_value("encoding", checked.encoding, Attributes::ALL);
    }
    Ok(own.into())
}

#[expect(clippy::cast_possible_truncation, reason = "it is checked")]
pub(super) fn descriptor(value: &Value, name: &str) -> Completion<i32> {
    Ok(check_integer(value, name, 0.0, MAX_INT32)? as i32)
}

/// A descriptor where a path would do too.
#[expect(clippy::cast_possible_truncation, reason = "it is checked")]
pub(super) fn as_descriptor(value: &Value) -> Option<i32> {
    let Value::Number(number) = value else {
        return None;
    };
    let number = number.get();
    (js::is_integer(number) && (0.0..=MAX_INT32).contains(&number)).then_some(number as i32)
}

/// Permissions: a number, or text with an octal one.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it is checked"
)]
pub(super) fn mode(value: &Value, name: &str, otherwise: Option<u32>) -> Completion<u32> {
    if let (true, Some(otherwise)) = (value.is_nullish(), otherwise) {
        return Ok(otherwise);
    }
    if let Value::String(text) = value {
        let own = text.to_string();
        let is_octal = !own.is_empty() && own.bytes().all(|digit| (b'0'..=b'7').contains(&digit));
        if !is_octal {
            return Err(invalid_value(
                name,
                value,
                "must be a 32-bit unsigned integer or an octal string",
            ));
        }
        let number = own
            .bytes()
            .fold(0.0, |sum, digit| sum * 8.0 + f64::from(digit - b'0'));
        return Ok(check_integer(&number.into(), name, 0.0, MAX_UINT32)? as u32);
    }
    Ok(check_integer(value, name, 0.0, MAX_UINT32)? as u32)
}

/// The bits of `r+`, `wx` and the others.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "they are bits"
)]
pub(super) fn flags(value: &Value, name: &str) -> Completion<u32> {
    match value {
        Value::Number(_) => {
            let least = -MAX_INT32 - 1.0;
            return Ok(check_integer(value, name, least, MAX_INT32)? as i32 as u32);
        }
        Value::Undefined | Value::Null => return Ok(O_RDONLY),
        _ => {}
    }
    let found = match value {
        Value::String(text) => text.as_ascii().and_then(named_flags),
        _ => None,
    };
    found.ok_or_else(|| invalid_value(name, value, "is invalid"))
}

/// A letter with `x`, `s` and `+`, of which the first two may also be before it.
fn named_flags(name: &str) -> Option<u32> {
    let (name, is_updated) = match name.strip_suffix('+') {
        Some(name) => (name, true),
        None => (name, false),
    };
    let (letter, extra) = match *name.as_bytes() {
        [letter] => (letter, None),
        [letter @ (b'r' | b'w' | b'a'), extra] | [extra, letter] => (letter, Some(extra)),
        _ => return None,
    };
    let own = match letter {
        b'r' => O_RDONLY,
        b'w' => O_TRUNC | O_CREAT | O_WRONLY,
        b'a' => O_APPEND | O_CREAT | O_WRONLY,
        _ => return None,
    };
    let more = match (letter, extra) {
        (_, None) => 0,
        (b'w' | b'a', Some(b'x')) => O_EXCL,
        (b'r' | b'a', Some(b's')) => O_SYNC,
        _ => return None,
    };
    Some(if is_updated {
        (own & !O_WRONLY) | O_RDWR | more
    } else {
        own | more
    })
}

/// A time in seconds since 1970, which `utimes` takes as a number, as text or as a `Date`.
pub(super) fn seconds(value: &Value, name: &str) -> Completion<f64> {
    let number = match value {
        Value::Number(number) => number.get(),
        Value::String(_) => js::to_number(value)?,
        _ => f64::NAN,
    };
    if matches!(value, Value::String(_)) && !number.is_nan() {
        return Ok(number);
    }
    if number.is_finite() {
        return Ok(if number < 0.0 {
            now_in_seconds()?
        } else {
            number
        });
    }
    if crate::common::is_instance(value, "Date")? {
        let time = js::Method::member(value, js::site!("getTime"))?.call(&[], "value.getTime")?;
        return Ok(js::to_number(&time)? / 1000.0);
    }
    let expected = "an instance of Date or an Time in seconds";
    Err(invalid_type(name, expected, value))
}

/// `Date.now()`, which programs may replace.
fn now_in_seconds() -> Completion<f64> {
    let date = js::host_global_at(js::site!("Date"))?;
    let now = js::Method::member(&date, js::site!("now"))?.call(&[], "Date.now")?;
    Ok(js::to_number(&now)? / 1000.0)
}

/// Seconds and nanoseconds, which is to the microsecond as in Node.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
pub(super) fn time(value: &Value, name: &str) -> Completion<(i64, u32)> {
    let time = seconds(value, name)?;
    let seconds = time as i64;
    let rest = ((time - seconds as f64) * 1e9) as i64;
    let rest = rest - rest % 1000;
    Ok(if rest < 0 {
        (seconds - 1, (rest + 1_000_000_000) as u32)
    } else {
        (seconds, rest as u32)
    })
}

/// The number of a user or a group, of which -1 stands for no change.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it is checked"
)]
pub(super) fn owner(value: &Value, name: &str) -> Completion<u32> {
    Ok(check_integer(value, name, -1.0, MAX_UINT32)? as i64 as u32)
}

/// The bits of `access` and `copyFile`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it is checked"
)]
pub(super) fn bits(value: &Value) -> Completion<u32> {
    let number = match value {
        Value::Undefined | Value::Null => return Ok(0),
        Value::Number(number) => number.get(),
        _ => f64::NAN,
    };
    if !js::is_integer(number) {
        return Err(js::coded_error(
            ErrorKind::Type,
            "ERR_INVALID_ARG_TYPE",
            "mode must be int32 or null/undefined",
        ));
    }
    if !(0.0..=7.0).contains(&number) {
        return Err(js::coded_error(
            ErrorKind::Range,
            "ERR_OUT_OF_RANGE",
            "mode is out of range: >= 0 && <= 7",
        ));
    }
    Ok(number as u32)
}

pub(super) fn check_view(value: &Value) -> Completion<()> {
    if is_view(value) {
        return Ok(());
    }
    let expected = "an instance of Buffer, TypedArray, or DataView";
    Err(invalid_type("buffer", expected, value))
}

/// An array of views.
pub(super) fn views(value: &Value) -> Completion<Vec<Value>> {
    if js::is_array(value)? {
        let views = js::create_list_from_array_like(value)?;
        if views.iter().all(is_view) {
            return Ok(views);
        }
    }
    Err(invalid_type("buffers", "an ArrayBufferView[]", value))
}

/// What to write.
#[derive(Debug, Clone)]
pub(super) enum Data {
    View(Value),
    Text(JsString, Encoding),
}

impl Data {
    /// A view, or text in an encoding.
    pub fn check(value: &Value, encoding: &Value, name: &str) -> Completion<Self> {
        match value {
            Value::String(text) => Ok(Self::Text(text.clone(), encoding_of(encoding))),
            _ if is_view(value) => Ok(Self::View(value.clone())),
            _ => {
                let expected = "of type string or an instance of Buffer, TypedArray, or DataView";
                Err(invalid_type(name, expected, value))
            }
        }
    }

    /// Lets something use the bytes, which are of no use to others in that time.
    pub fn with<T>(&self, uses: impl FnOnce(&[u8]) -> T) -> T {
        match self {
            Self::Text(text, Encoding::Utf8) if let Some(text) = text.as_ascii() => {
                uses(text.as_bytes())
            }
            Self::Text(text, encoding) => uses(&buffer::encode(text, *encoding)),
            Self::View(view) => {
                let mut uses = Some(uses);
                let result = js::with_bytes(view, |bytes| uses.take().map(|uses| uses(bytes)));
                match result.flatten() {
                    Some(result) => result,
                    None => match uses {
                        Some(uses) => uses(&[]),
                        None => unreachable!("it was used"),
                    },
                }
            }
        }
    }

    pub fn to_vec(&self) -> Vec<u8> {
        self.with(<[u8]>::to_vec)
    }
}

pub(super) fn length_of(view: &Value) -> usize {
    js::with_bytes(view, <[u8]>::len).unwrap_or(0)
}

/// Where to read or write.
pub(super) struct Place {
    pub offset: usize,
    pub length: usize,
    pub position: Option<u64>,
}

/// An offset, a length and a position that a function was told, or that are in options.
fn place_of(length: usize, given: &[Value]) -> Completion<(Vec<Value>, bool)> {
    let first = at(given, 0);
    if given.len() > 1 || !matches!(first, Value::Null | Value::Object(_)) {
        return Ok((given.to_vec(), given.len() > 1));
    }
    if matches!(first, Value::Object(object) if object.is_callable()) {
        return Ok((given.to_vec(), false));
    }
    if !first.is_nullish() {
        errors::check_object(first, "options")?;
    }
    let get = |name: &str, otherwise: Value| {
        let own = if first.is_nullish() {
            Value::Undefined
        } else {
            js::get_v(first, &name.into())?
        };
        Ok(if own.is_undefined() { otherwise } else { own })
    };
    let offset = get("offset", 0.into())?;
    let rest = js::to_number(&length_value(length)).unwrap_or(0.0) - js::to_number(&offset)?;
    let long = get("length", rest.into())?;
    Ok((vec![offset, long, get("position", Value::Null)?], false))
}

#[expect(clippy::cast_precision_loss, reason = "no buffer is that long")]
fn length_value(length: usize) -> Value {
    (length as f64).into()
}

/// A position, of which there is none to go on from the last one.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it is checked"
)]
fn position_of(position: &Value, length: usize) -> Completion<Option<u64>> {
    match position {
        Value::Undefined | Value::Null => Ok(None),
        Value::BigInt(own) => {
            let most = i64::MAX - i64::try_from(length).unwrap_or(0);
            match own.small() {
                Some(own) if (-1..=i128::from(most)).contains(&i128::from(own)) => {
                    Ok(u64::try_from(own).ok())
                }
                _ => {
                    let range = format!(">= -1 && <= {most}");
                    Err(out_of_range("position", &range, position))
                }
            }
        }
        Value::Number(_) => {
            let own = check_integer(position, "position", -1.0, errors::MAX_SAFE_INTEGER)?;
            Ok((own >= 0.0).then_some(own as u64))
        }
        _ => Err(invalid_type(
            "position",
            "of type bigint or integer",
            position,
        )),
    }
}

/// A position that only counts if it is a number.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
pub(super) fn numeric(position: &Value) -> Option<u64> {
    match position {
        Value::Number(position) => Some(position.get() as u64),
        _ => None,
    }
}

/// Where to read into a view, unless there is nothing to read.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "they are checked"
)]
pub(super) fn reading_place(view: &Value, given: &[Value]) -> Completion<Option<Place>> {
    check_view(view)?;
    let size = length_of(view);
    if let [options] = given
        && !options.is_nullish()
    {
        errors::check_object(options, "options")?;
    }
    let (place, is_told) = place_of(size, given)?;
    let (offset, long) = (at(&place, 0), at(&place, 1));
    let offset = if offset.is_nullish() {
        0
    } else {
        check_integer(offset, "offset", 0.0, errors::MAX_SAFE_INTEGER)? as usize
    };
    let length = if long.is_undefined() && !is_told {
        size as i64 - offset as i64
    } else {
        js::to_int32(long)?.into()
    };
    if length == 0 {
        return Ok(None);
    }
    if size == 0 {
        return Err(invalid_value(
            "buffer",
            view,
            "is empty and cannot be written",
        ));
    }
    let received = Value::from(length as f64);
    if length < 0 {
        return Err(out_of_range("length", ">= 0", &received));
    }
    let left = size as i64 - offset as i64;
    if length > left {
        return Err(out_of_range("length", &format!("<= {left}"), &received));
    }
    let length = length as usize;
    Ok(Some(Place {
        offset,
        length,
        position: position_of(at(&place, 2), length)?,
    }))
}

/// Where to write from a view.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "they are checked"
)]
pub(super) fn writing_place(view: &Value, given: &[Value]) -> Completion<Place> {
    let size = length_of(view) as f64;
    let (place, _) = place_of(length_of(view), given)?;
    let (offset, long) = (at(&place, 0), at(&place, 1));
    let offset = if offset.is_nullish() {
        0.0
    } else {
        check_integer(offset, "offset", 0.0, errors::MAX_SAFE_INTEGER)?
    };
    let length = match long {
        Value::Number(long) => long.get(),
        _ => size - offset,
    };
    if offset > size {
        return Err(out_of_range(
            "offset",
            &format!("<= {size}"),
            &offset.into(),
        ));
    }
    if length > size - offset {
        let range = format!("<= {}", size - offset);
        return Err(out_of_range("length", &range, &length.into()));
    }
    if length < 0.0 {
        return Err(out_of_range("length", ">= 0", &length.into()));
    }
    Ok(Place {
        offset: offset as usize,
        length: length as usize,
        position: numeric(at(&place, 2)),
    })
}

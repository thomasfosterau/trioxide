//! `JSON.stringify` of instances, and `JSON.parse` that makes them.
//!
//! The compiler writes a function for each kind of object that goes through a program's JSON. To
//! read text it goes by the type that the program declares for the result.

use crate::{
    Completion, Throw, Value,
    builtins::json as dynamic,
    error,
    instance::{Instance, Nullable},
    list::{Elements, List, OptionalBoolean, OptionalInteger, OptionalNumber, OptionalString},
    operations::{check_length, is_array, number_to_string},
    string::{JsString, StringBuilder, Units},
};

/// Collects JSON text.
#[derive(Debug)]
pub struct JsonWriter {
    text: StringBuilder,
    /// What each level is indented with, or nothing for text without white space.
    gap: &'static str,
    /// How many levels this is in.
    indent: usize,
}

/// Something with a representation in JSON.
pub trait ToJson {
    /// Whether an object with this as a property has no such property in JSON.
    #[inline]
    fn is_omitted(&self) -> bool {
        false
    }

    /// Adds it. `key` is that of the property it is, or its index in an array.
    fn write(&self, key: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()>;
}

/// A struct with a representation in JSON.
pub trait ToJsonStruct: Sized {
    /// Adds an instance.
    fn write_instance(&self, out: &mut JsonWriter) -> Completion<()>;

    /// Adds what its `toJSON` returns, if it has that method.
    #[inline]
    fn write_converted(this: &Instance<Self>, out: &mut JsonWriter) -> Completion<()> {
        this.write_instance(out)
    }
}

impl JsonWriter {
    /// Starts an object.
    #[inline]
    pub fn open(&mut self) -> usize {
        self.start(0x7b)
    }

    #[inline]
    fn start(&mut self, bracket: u16) -> usize {
        self.indent += 1;
        self.text.push_unit(bracket);
        self.text.len()
    }

    /// Ends an object or array that starts at `start`.
    #[inline]
    fn end(&mut self, start: usize, bracket: u16) {
        self.indent -= 1;
        if self.text.len() > start {
            self.new_line();
        }
        self.text.push_unit(bracket);
    }

    #[inline]
    fn new_line(&mut self) {
        if !self.gap.is_empty() {
            self.text.push_unit(10);
            for _ in 0..self.indent {
                self.text.push_str(self.gap);
            }
        }
    }

    /// Adds a property to the object that starts at `start`. `label` is `,"key":`, in ASCII.
    #[inline]
    pub fn property(
        &mut self,
        start: usize,
        key: &str,
        label: &str,
        value: &impl ToJson,
    ) -> Completion<()> {
        if value.is_omitted() {
            return Ok(());
        }
        let before = self.text.len();
        self.label(start, label);
        self.held(before, &|| key.into(), value)
    }

    /// The same for a property whose name isn't known beforehand.
    pub(crate) fn named_property(
        &mut self,
        start: usize,
        key: &JsString,
        value: &impl ToJson,
    ) -> Completion<()> {
        if value.is_omitted() {
            return Ok(());
        }
        let before = self.text.len();
        if before > start {
            self.text.push_unit(0x2c);
        }
        self.new_line();
        dynamic::quote(key, &mut self.text);
        self.text
            .push_str(if self.gap.is_empty() { ":" } else { ": " });
        self.held(before, &|| key.clone(), value)
    }

    /// Writes `,"key":`, without the comma for the first property.
    #[inline]
    fn label(&mut self, start: usize, label: &str) {
        let label = label.as_bytes();
        let (comma, rest) = label.split_at(1);
        if self.gap.is_empty() {
            let is_first = self.text.len() == start;
            let label = if is_first { rest } else { label };
            self.text.push_bytes(&[label]);
        } else {
            if self.text.len() > start {
                self.text.push_bytes(&[comma]);
            }
            self.new_line();
            self.text.push_bytes(&[rest]);
            self.text.push_unit(0x20);
        }
    }

    /// Writes the value of a property that starts at `before`.
    #[inline]
    fn held(
        &mut self,
        before: usize,
        key: &dyn Fn() -> JsString,
        value: &impl ToJson,
    ) -> Completion<()> {
        let after = self.text.len();
        value.write(key, self)?;
        if self.text.len() == after {
            // A function or symbol.
            self.text.truncate(before);
        }
        Ok(())
    }

    /// Adds what a `toJSON` returned, or nothing for `undefined`.
    #[inline]
    pub fn converted(&mut self, value: &impl ToJson) -> Completion<()> {
        if value.is_omitted() {
            return Ok(());
        }
        value.write(&JsString::empty, self)
    }

    /// Ends an object.
    #[inline]
    pub fn close(&mut self, start: usize) {
        self.end(start, 0x7d);
    }

    fn array<T: ToJson>(&mut self, length: u32, at: impl Fn(u32) -> T) -> Completion<()> {
        let start = self.start(0x5b);
        for index in 0..length {
            if index > 0 {
                self.text.push_unit(0x2c);
            }
            self.item(index, &at(index))?;
        }
        self.end(start, 0x5d);
        Ok(())
    }

    fn item(&mut self, index: u32, value: &impl ToJson) -> Completion<()> {
        self.new_line();
        let before = self.text.len();
        if !value.is_omitted() {
            value.write(&|| index.to_string().into(), self)?;
        }
        if self.text.len() == before {
            self.text.push_str("null");
        }
        check_length(self.text.len())
    }

    /// Starts an array that a tuple stands for.
    #[inline]
    pub fn open_array(&mut self) -> usize {
        self.start(0x5b)
    }

    /// Adds an element to such an array.
    pub fn element(&mut self, index: u32, value: &impl ToJson) -> Completion<()> {
        if index > 0 {
            self.text.push_unit(0x2c);
        }
        self.item(index, value)
    }

    /// Ends such an array.
    #[inline]
    pub fn close_array(&mut self, start: usize) {
        self.end(start, 0x5d);
    }

    fn number(&mut self, number: f64) {
        #[expect(clippy::cast_possible_truncation, reason = "the comparison checks it")]
        let integer = number as i64;
        #[expect(
            clippy::cast_precision_loss,
            clippy::float_cmp,
            reason = "it has to be exactly the same"
        )]
        let is_integer = integer as f64 == number;
        if is_integer && integer.unsigned_abs() < 1 << 53 {
            self.integer(integer);
        } else if number.is_finite() {
            self.text.push(&number_to_string(number));
        } else {
            self.text.push_str("null");
        }
    }

    fn integer(&mut self, integer: i64) {
        let mut digits = [0; 17];
        let mut start = digits.len();
        let mut rest = integer.unsigned_abs();
        loop {
            start -= 1;
            digits[start] = b'0' + u8::try_from(rest % 10).unwrap_or_default();
            rest /= 10;
            if rest == 0 {
                break;
            }
        }
        if integer < 0 {
            start -= 1;
            digits[start] = b'-';
        }
        self.text.push_bytes(&[&digits[start..]]);
    }
}

/// `JSON.stringify(value, null, gap)` of an instance, `null` or `undefined`.
pub fn json_stringify<T: ToJsonStruct>(
    value: &Nullable<T>,
    gap: &'static str,
) -> Completion<OptionalString> {
    if value.is_undefined() {
        return Ok(OptionalString::UNDEFINED);
    }
    let mut out = JsonWriter {
        text: StringBuilder::with_capacity(128),
        gap,
        indent: 0,
    };
    value.write(&JsString::empty, &mut out)?;
    if out.text.len() == 0 {
        return Ok(OptionalString::UNDEFINED);
    }
    Ok(out.text.finish().into())
}

impl ToJson for OptionalNumber {
    #[inline]
    fn is_omitted(&self) -> bool {
        self.is_undefined()
    }

    #[inline]
    fn write(&self, _: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        out.number(self.number());
        Ok(())
    }
}

impl ToJson for OptionalInteger {
    #[inline]
    fn is_omitted(&self) -> bool {
        self.is_undefined()
    }

    #[inline]
    fn write(&self, _: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        out.number(self.number());
        Ok(())
    }
}

impl ToJson for f64 {
    #[inline]
    fn write(&self, _: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        out.number(*self);
        Ok(())
    }
}

impl ToJson for OptionalBoolean {
    #[inline]
    fn is_omitted(&self) -> bool {
        self.is_undefined()
    }

    #[inline]
    fn write(&self, _: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        out.text
            .push_str(if self.is_true() { "true" } else { "false" });
        Ok(())
    }
}

impl ToJson for bool {
    #[inline]
    fn write(&self, key: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        OptionalBoolean::from(*self).write(key, out)
    }
}

impl ToJson for OptionalString {
    #[inline]
    fn is_omitted(&self) -> bool {
        self.is_undefined()
    }

    #[inline]
    fn write(&self, _: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        dynamic::quote(self.known_text(), &mut out.text);
        Ok(())
    }
}

impl ToJson for JsString {
    #[inline]
    fn write(&self, _: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        dynamic::quote(self, &mut out.text);
        Ok(())
    }
}

impl<T: ToJsonStruct> ToJson for Instance<T> {
    #[inline]
    fn write(&self, _: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        T::write_converted(self, out)
    }
}

impl ToJson for Value {
    fn is_omitted(&self) -> bool {
        self.is_undefined()
    }

    fn write(&self, key: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        match self {
            Self::Number(number) => out.number(number.get()),
            Self::Boolean(value) => return value.get().write(key, out),
            Self::String(text) => dynamic::quote(text, &mut out.text),
            Self::Null => out.text.push_str("null"),
            _ => {
                let state = (out.gap, out.indent);
                return dynamic::write_property(self, key, state, &mut out.text);
            }
        }
        Ok(())
    }
}

impl<T: ToJsonStruct> ToJson for Nullable<T> {
    #[inline]
    fn is_omitted(&self) -> bool {
        self.is_undefined()
    }

    #[inline]
    fn write(&self, _: &dyn Fn() -> JsString, out: &mut JsonWriter) -> Completion<()> {
        if let Some(instance) = self.object() {
            return T::write_converted(instance, out);
        }
        out.text.push_str("null");
        Ok(())
    }
}

/// Writes a list. Each that needs this has a [`ToJsonStruct`] of its own, see
/// [`copy_elements`](crate::copy_elements).
pub fn write_elements<L: List<Element: ToJson>>(list: &L, out: &mut JsonWriter) -> Completion<()> {
    let elements = list.elements();
    // `toJSON` of an element can change the list.
    out.array(elements.length(), |index| elements.get(i64::from(index)))
}

/// Where a compiled `JSON.parse` reads from.
///
/// It reads text in one go. If something isn't as expected, it stops and starts over from what
/// `JSON.parse` makes of the text, to throw the right error.
pub trait JsonSource: Sized {
    /// A Number.
    fn number(&mut self) -> Completion<f64>;
    /// A Boolean.
    fn boolean(&mut self) -> Completion<bool>;
    /// A String.
    fn string(&mut self) -> Completion<JsString>;
    /// Any value.
    fn value(&mut self) -> Completion;
    /// Whether `null` is next, which this goes past.
    fn is_null(&mut self) -> bool;
    /// This Boolean. `what` is all that the type allows.
    fn only(&mut self, value: bool, what: &str) -> Completion<bool> {
        if self.boolean()? == value {
            return Ok(value);
        }
        self.expected(what)
    }
    /// What is next.
    fn kind(&mut self) -> JsonKind;
    /// The properties of an object. `read` is called for each with its key, and has to read the
    /// value.
    fn object(&mut self, read: impl FnMut(&mut Self, &[u8]) -> Completion<()>) -> Completion<()>;
    /// The elements of an array.
    fn array<T>(&mut self, read: impl FnMut(&mut Self) -> Completion<T>) -> Completion<Vec<T>>;
    /// Goes past a value.
    fn skip(&mut self) -> Completion<()>;
    /// What a property that the type requires was given.
    fn required<T>(&self, value: Option<T>, key: &str) -> Completion<T>;
    /// The error for something else than what the type allows, which is `what`.
    fn expected<T>(&self, what: &str) -> Completion<T>;
}

/// What a value is, for a type that can be several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonKind {
    /// `null`, or nothing that a value can start with.
    Null,
    /// A Boolean.
    Boolean,
    /// A Number.
    Number,
    /// A String.
    Text,
    /// An array.
    Array,
    /// An object.
    Object,
}

/// A function that reads a value, from any source.
pub trait JsonRead {
    /// What it makes.
    type Output;
    /// Reads a value.
    fn read(json: &mut impl JsonSource) -> Completion<Self::Output>;
}

/// `JSON.parse(text)` for a result that the program declares the type of.
pub fn json_parse<R: JsonRead>(text: &JsString) -> Completion<R::Output> {
    if let Units::Latin1(bytes) = text.units() {
        let mut reader = TextReader {
            bytes,
            position: 0,
            depth: 0,
        };
        if let Ok(value) = R::read(&mut reader)
            && reader.next().is_none()
        {
            return Ok(value);
        }
    }
    let mut reader = ValueReader {
        value: dynamic::parse(text)?,
        path: Vec::new(),
    };
    R::read(&mut reader)
}

struct TextReader<'t> {
    bytes: &'t [u8],
    position: usize,
    depth: u32,
}

/// Something isn't as expected. [`json_parse`] doesn't use the error.
#[cold]
fn other<T>() -> Completion<T> {
    Err(Throw::new(Value::Undefined))
}

impl TextReader<'_> {
    /// The next byte that isn't white space.
    #[inline]
    fn next(&mut self) -> Option<u8> {
        loop {
            let byte = *self.bytes.get(self.position)?;
            if !matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
                return Some(byte);
            }
            self.position += 1;
        }
    }

    #[inline]
    fn expect(&mut self, byte: u8) -> Completion<()> {
        if self.next() != Some(byte) {
            return other();
        }
        self.position += 1;
        Ok(())
    }

    #[inline]
    fn word(&mut self, word: &[u8]) -> bool {
        let is_next = self.next().is_some() && self.bytes[self.position..].starts_with(word);
        if is_next {
            self.position += word.len();
        }
        is_next
    }

    /// A string without escapes.
    #[inline]
    fn plain(&mut self) -> Option<&[u8]> {
        if self.next() != Some(b'"') {
            return None;
        }
        let start = self.position + 1;
        let is_end = |byte: &u8| matches!(byte, 0..0x20 | b'"' | b'\\');
        let length = self.bytes[start..].iter().position(is_end)?;
        if self.bytes[start + length] != b'"' {
            return None;
        }
        self.position = start + length + 1;
        Some(&self.bytes[start..start + length])
    }

    /// The text of the value that is next, which this goes past.
    fn any(&mut self) -> Completion<&[u8]> {
        self.next();
        let start = self.position;
        let mut depth = 0;
        loop {
            match self.bytes.get(self.position) {
                None => break,
                Some(b'"') => {
                    self.position += 1;
                    while let Some(&byte) = self.bytes.get(self.position)
                        && byte != b'"'
                    {
                        self.position += if byte == b'\\' { 2 } else { 1 };
                    }
                }
                Some(b'[' | b'{') => depth += 1,
                Some(b']' | b'}') if depth > 0 => depth -= 1,
                Some(b']' | b'}' | b',') if depth == 0 => break,
                Some(_) => {}
            }
            self.position += 1;
        }
        if depth > 0 || self.position > self.bytes.len() {
            return other();
        }
        Ok(&self.bytes[start..self.position])
    }

    fn nested<T>(&mut self, read: impl FnOnce(&mut Self) -> Completion<T>) -> Completion<T> {
        if self.depth > 1000 {
            return other();
        }
        self.depth += 1;
        let value = read(self)?;
        self.depth -= 1;
        Ok(value)
    }
}

impl JsonSource for TextReader<'_> {
    #[inline]
    fn number(&mut self) -> Completion<f64> {
        self.next();
        let start = self.position;
        let mut integer: u64 = 0;
        while let Some(byte @ b'0'..=b'9') = self.bytes.get(self.position) {
            integer = integer
                .wrapping_mul(10)
                .wrapping_add(u64::from(byte - b'0'));
            self.position += 1;
        }
        let digits = self.position - start;
        let is_long = matches!(
            self.bytes.get(self.position),
            Some(b'.' | b'e' | b'E' | b'-' | b'+')
        );
        if !is_long && (1..=15).contains(&digits) && (digits == 1 || self.bytes[start] != b'0') {
            #[expect(clippy::cast_precision_loss, reason = "15 digits are less than 2^53")]
            return Ok(integer as f64);
        }
        self.position = start;
        let is_part = |byte: &&u8| matches!(byte, b'0'..=b'9' | b'.' | b'e' | b'E' | b'-' | b'+');
        let length = self.bytes[start..].iter().take_while(is_part).count();
        let text = JsString::from_latin1(&[&self.bytes[start..start + length]]);
        self.position += length;
        // It knows which forms are right.
        match dynamic::parse(&text)? {
            Value::Number(number) => Ok(number.get()),
            _ => other(),
        }
    }

    #[inline]
    fn boolean(&mut self) -> Completion<bool> {
        if self.word(b"true") {
            Ok(true)
        } else if self.word(b"false") {
            Ok(false)
        } else {
            other()
        }
    }

    #[inline]
    fn string(&mut self) -> Completion<JsString> {
        if let Some(text) = self.plain() {
            return Ok(JsString::from_latin1(&[text]));
        }
        if self.next() != Some(b'"') {
            return other();
        }
        match self.value()? {
            Value::String(text) => Ok(text),
            _ => other(),
        }
    }

    fn value(&mut self) -> Completion {
        let text = self.any()?;
        dynamic::parse(&JsString::from_latin1(&[text]))
    }

    #[inline]
    fn is_null(&mut self) -> bool {
        self.word(b"null")
    }

    #[inline]
    fn kind(&mut self) -> JsonKind {
        match self.next() {
            Some(b'"') => JsonKind::Text,
            Some(b'{') => JsonKind::Object,
            Some(b'[') => JsonKind::Array,
            Some(b't' | b'f') => JsonKind::Boolean,
            Some(b'-' | b'0'..=b'9') => JsonKind::Number,
            _ => JsonKind::Null,
        }
    }

    #[inline]
    fn object(
        &mut self,
        mut read: impl FnMut(&mut Self, &[u8]) -> Completion<()>,
    ) -> Completion<()> {
        self.nested(|this| {
            this.expect(b'{')?;
            if this.next() == Some(b'}') {
                this.position += 1;
                return Ok(());
            }
            loop {
                let bytes = this.bytes;
                let Some(length) = this.plain().map(<[u8]>::len) else {
                    // One with escapes is left to the other reader.
                    return other();
                };
                let end = this.position - 1;
                this.expect(b':')?;
                read(this, &bytes[end - length..end])?;
                match this.next() {
                    Some(b',') => this.position += 1,
                    _ => return this.expect(b'}'),
                }
            }
        })
    }

    #[inline]
    fn array<T>(&mut self, mut read: impl FnMut(&mut Self) -> Completion<T>) -> Completion<Vec<T>> {
        self.nested(|this| {
            this.expect(b'[')?;
            let mut values = Vec::new();
            if this.next() == Some(b']') {
                this.position += 1;
                return Ok(values);
            }
            loop {
                values.push(read(this)?);
                if this.next() != Some(b',') {
                    this.expect(b']')?;
                    return Ok(values);
                }
                this.position += 1;
            }
        })
    }

    fn skip(&mut self) -> Completion<()> {
        self.value().map(|_| ())
    }

    #[inline]
    fn required<T>(&self, value: Option<T>, _: &str) -> Completion<T> {
        value.map_or_else(other, Ok)
    }

    fn expected<T>(&self, _: &str) -> Completion<T> {
        other()
    }
}

/// Reads what `JSON.parse` made of a text, and says where that differs from the type.
struct ValueReader {
    value: Value,
    /// How the program would write where the value is.
    path: Vec<String>,
}

impl ValueReader {
    fn at<T>(
        &mut self,
        value: Value,
        step: String,
        read: impl FnOnce(&mut Self) -> Completion<T>,
    ) -> Completion<T> {
        let outer = std::mem::replace(&mut self.value, value);
        self.path.push(step);
        let result = read(self)?;
        self.path.pop();
        self.value = outer;
        Ok(result)
    }
}

impl JsonSource for ValueReader {
    fn number(&mut self) -> Completion<f64> {
        match &self.value {
            Value::Number(number) => Ok(number.get()),
            _ => self.expected("a number"),
        }
    }

    fn boolean(&mut self) -> Completion<bool> {
        match &self.value {
            Value::Boolean(value) => Ok(value.get()),
            _ => self.expected("a boolean"),
        }
    }

    fn string(&mut self) -> Completion<JsString> {
        match &self.value {
            Value::String(text) => Ok(text.clone()),
            _ => self.expected("a string"),
        }
    }

    fn value(&mut self) -> Completion {
        Ok(self.value.clone())
    }

    fn is_null(&mut self) -> bool {
        matches!(self.value, Value::Null)
    }

    fn kind(&mut self) -> JsonKind {
        match &self.value {
            Value::Boolean(_) => JsonKind::Boolean,
            Value::Number(_) => JsonKind::Number,
            Value::String(_) => JsonKind::Text,
            Value::Object(_) if matches!(is_array(&self.value), Ok(true)) => JsonKind::Array,
            Value::Object(_) => JsonKind::Object,
            _ => JsonKind::Null,
        }
    }

    fn object(
        &mut self,
        mut read: impl FnMut(&mut Self, &[u8]) -> Completion<()>,
    ) -> Completion<()> {
        let object = match &self.value {
            Value::Object(object) if !is_array(&self.value)? => object.clone(),
            _ => return self.expected("an object"),
        };
        for key in object.own_property_keys()? {
            let value = object.get(&key, &self.value)?;
            let name = key.to_js_string().to_string();
            self.at(value, format!(".{name}"), |this| {
                read(this, name.as_bytes())
            })?;
        }
        Ok(())
    }

    fn array<T>(&mut self, mut read: impl FnMut(&mut Self) -> Completion<T>) -> Completion<Vec<T>> {
        if !is_array(&self.value)? {
            return self.expected("an array");
        }
        let mut values = Vec::new();
        for (index, value) in crate::create_list_from_array_like(&self.value)?
            .into_iter()
            .enumerate()
        {
            values.push(self.at(value, format!("[{index}]"), &mut read)?);
        }
        Ok(values)
    }

    fn skip(&mut self) -> Completion<()> {
        Ok(())
    }

    fn required<T>(&self, value: Option<T>, key: &str) -> Completion<T> {
        if let Some(value) = value {
            return Ok(value);
        }
        let mut path = self.path.concat();
        path.push('.');
        path.push_str(key);
        Err(error::type_error(&format!(
            "JSON.parse found nothing at {}, where the program's types say there is a value",
            path.trim_start_matches('.')
        )))
    }

    fn expected<T>(&self, what: &str) -> Completion<T> {
        let path = self.path.concat();
        let place = if path.is_empty() {
            String::new()
        } else {
            format!(" at {}", path.trim_start_matches('.'))
        };
        let found = match &self.value {
            Value::Undefined => "nothing".to_owned(),
            Value::Object(_) if is_array(&self.value)? => "an array".to_owned(),
            Value::Object(_) => "an object".to_owned(),
            value => error::describe(value),
        };
        Err(error::type_error(&format!(
            "JSON.parse found {found}{place}, where the program's types say {what}"
        )))
    }
}

/// A list of elements that were read.
pub fn json_list<L: List>(elements: Vec<L::Element>) -> Instance<L> {
    Instance::new(L::holding(Elements::new(elements)))
}

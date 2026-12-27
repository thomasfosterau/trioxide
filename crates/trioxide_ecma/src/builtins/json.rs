//! `JSON` (ECMA-262 §25.5).

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Completion, JsString, Object, PropertyKey, PropertyValue, StringBuilder, Throw,
    Value,
    builtins::Slots,
    call, create_array_from_list, error, get_v_at, is_array, key, length_of_array_like,
    operations::{NumberText, check_length},
    realm::Intrinsics,
    same_value, site,
    string::Units,
    to_number, to_string,
};

pub(super) fn set_up(realm: &Intrinsics) {
    let json = Object::create(Some(realm.object_prototype.clone()));
    json.methods(&[
        ("parse", 2, |call| {
            let text = to_string(call.borrowed(0))?;
            let reviver = call.argument(1);
            if reviver.as_callable().is_none() {
                return parse(&text);
            }
            let mut parser = Parser::new(&text);
            parser.keeps_records = true;
            let value = parser.all()?;
            let record = parser.record.take();
            let root = Object::new();
            root.define("", value, Attributes::ALL);
            internalize(&root, &"".into(), &reviver, record.as_ref())
        }),
        ("isRawJSON", 1, |call| {
            Ok(matches!(
                call.argument(0).as_object().map(Object::slots),
                Some(Slots::RawJson)
            )
            .into())
        }),
        ("rawJSON", 1, |call| {
            let text = to_string(call.borrowed(0))?;
            let is_blank = |unit: Option<u16>| matches!(unit, None | Some(9 | 10 | 13 | 32));
            if is_blank(text.code_unit_at(0)) || is_blank(text.code_unit_at(text.len() - 1)) {
                return Err(error::syntax_error("Invalid value for JSON.rawJSON"));
            }
            if matches!(text.code_unit_at(0), Some(0x5B | 0x7B)) {
                return Err(error::syntax_error("Invalid value for JSON.rawJSON"));
            }
            crate::call(
                &get_v_at(call.this, site!("parse"))?,
                call.this,
                &[text.clone().into()],
            )?;
            let raw = Object::with_slots(None, Slots::RawJson);
            raw.define("rawJSON", text.into(), Attributes::ALL);
            crate::set_integrity_level(&raw, true)?;
            Ok(raw.into())
        }),
        ("stringify", 3, |call| {
            stringify(call.borrowed(0), call.borrowed(1), call.borrowed(2))
        }),
    ]);
    json.to_string_tag("JSON");
    realm.define_global("JSON", json.into());
}

/// A `JSON Parse Record`: a value as it was parsed, for a reviver to know what it was in the text.
struct Record {
    value: Value,
    parts: Parts,
}

enum Parts {
    /// The text of a value that isn't an object.
    Source(JsString),
    Elements(Vec<Record>),
    Entries(FxHashMap<PropertyKey, Record>),
}

impl Record {
    fn part(&self, key: &PropertyKey) -> Option<&Self> {
        match (&self.parts, key) {
            (Parts::Elements(elements), PropertyKey::Index(index)) => elements.get(*index as usize),
            (Parts::Entries(entries), _) => entries.get(key),
            _ => None,
        }
    }
}

/// `InternalizeJSONProperty`.
fn internalize(
    holder: &Object,
    key: &PropertyKey,
    reviver: &Value,
    record: Option<&Record>,
) -> Completion {
    let value = holder.get(key, &holder.into())?;
    // The reviver can have changed it since it was parsed.
    let record = record.filter(|record| same_value(&record.value, &value));
    let context = Object::new();
    if let Some(Parts::Source(source)) = record.map(|record| &record.parts) {
        context.define(key!("source"), source.clone().into(), Attributes::ALL);
    }
    if let Value::Object(object) = &value {
        let keys = if is_array(&value)? {
            (0..length_of_array_like(object)?)
                .map(PropertyKey::from_index)
                .collect()
        } else {
            enumerable_keys(object)?
        };
        for key in keys {
            let part = record.and_then(|record| record.part(&key));
            let new = internalize(object, &key, reviver, part)?;
            if new.is_undefined() {
                object.delete(&key)?;
            } else {
                let property = crate::PropertyDescriptor::data(new, Attributes::ALL);
                object.define_own_property(&key, property)?;
            }
        }
    }
    let arguments = [key.to_value(), value, context.into()];
    call(reviver, &holder.into(), &arguments)
}

/// `EnumerableOwnProperties` with kind key.
fn enumerable_keys(object: &Object) -> Completion<Vec<PropertyKey>> {
    let mut keys = Vec::new();
    for key in object.own_property_keys()? {
        if !key.is_symbol()
            && object
                .get_own_property(&key)?
                .is_some_and(|property| property.attributes.enumerable)
        {
            keys.push(key);
        }
    }
    Ok(keys)
}

struct Parser {
    units: Vec<u16>,
    position: usize,
    depth: u32,
    /// Whether to make records, and that of the value parsed last.
    keeps_records: bool,
    record: Option<Record>,
}

/// Parses JSON text (`ParseJSON`).
pub(crate) fn parse(text: &JsString) -> Completion {
    Parser::new(text).all()
}

/// The elements of a long array literal, which the compiler wrote as JSON.
pub fn constants(json: &'static str) -> Vec<Value> {
    let array = parse(&JsString::from(json)).expect("the compiler wrote it");
    let array = array.as_object().expect("it is an array");
    crate::operations::create_list_from_array_like(&array.into()).expect("it is an array")
}

impl Parser {
    fn new(text: &JsString) -> Self {
        Self {
            units: text.to_units(),
            position: 0,
            depth: 0,
            keeps_records: false,
            record: None,
        }
    }

    /// The value that the whole text stands for.
    fn all(&mut self) -> Completion {
        let value = self.value()?;
        self.skip_space();
        if self.position < self.units.len() {
            return Err(self.trailing());
        }
        Ok(value)
    }

    fn peek(&self) -> Option<u8> {
        let unit = *self.units.get(self.position)?;
        Some(u8::try_from(unit).ok().filter(u8::is_ascii).unwrap_or(0xff))
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.position += 1;
        }
    }

    fn source(&self) -> String {
        String::from_utf16_lossy(&self.units)
    }

    fn trailing(&self) -> Throw {
        let (line, column) = self.line_and_column();
        error::syntax_error(&format!(
            "Unexpected non-whitespace character after JSON at position {} \
             (line {line} column {column})",
            self.position
        ))
    }

    fn line_and_column(&self) -> (usize, usize) {
        let before = &self.units[..self.position];
        let line_start = before
            .iter()
            .rposition(|&unit| unit == u16::from(b'\n'))
            .map_or(0, |index| index + 1);
        let line = before
            .iter()
            .filter(|&&unit| unit == u16::from(b'\n'))
            .count()
            + 1;
        (line, self.position - line_start + 1)
    }

    /// A message with its place, as V8 words it.
    fn error_at(&self, message: &str) -> Throw {
        let (line, column) = self.line_and_column();
        error::syntax_error(&format!(
            "{message} in JSON at position {} (line {line} column {column})",
            self.position
        ))
    }

    fn unexpected(&self) -> Throw {
        let Some(&unit) = self.units.get(self.position) else {
            return error::syntax_error("Unexpected end of JSON input");
        };
        let length = self.units.len();
        let token = String::from_utf16_lossy(&[unit]);
        let source = if length <= 20 {
            format!("\"{}\"", self.source())
        } else {
            let start = self.position.saturating_sub(10);
            let end = (self.position + 10).min(length);
            format!(
                "{}\"{}\"{}",
                if self.position >= 10 { "..." } else { "" },
                String::from_utf16_lossy(&self.units[start..end]),
                if end < length { "..." } else { "" }
            )
        };
        error::syntax_error(&format!(
            "Unexpected token '{token}', {source} is not valid JSON"
        ))
    }

    fn value(&mut self) -> Completion {
        self.skip_space();
        let start = self.position;
        let value = match self.peek() {
            Some(b'{') => return self.nested(Self::object),
            Some(b'[') => return self.nested(Self::array),
            Some(b'"') => Ok(self.string()?.into()),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b't') => self.word("true", true.into()),
            Some(b'f') => self.word("false", false.into()),
            Some(b'n') => self.word("null", Value::Null),
            _ => Err(self.unexpected()),
        }?;
        self.keep(&value, |parser| {
            Parts::Source(JsString::from_utf16(&parser.units[start..parser.position]))
        });
        Ok(value)
    }

    /// Makes the record of a value, if anything needs it.
    fn keep(&mut self, value: &Value, parts: impl FnOnce(&Self) -> Parts) {
        if self.keeps_records {
            self.record = Some(Record {
                value: value.clone(),
                parts: parts(self),
            });
        }
    }

    fn nested(&mut self, parse: impl FnOnce(&mut Self) -> Completion) -> Completion {
        self.depth += 1;
        if self.depth > 5000 {
            return Err(error::range_error("Maximum call stack size exceeded"));
        }
        self.position += 1;
        let value = parse(self);
        self.depth -= 1;
        value
    }

    fn word(&mut self, word: &str, value: Value) -> Completion {
        for expected in word.bytes() {
            if self.peek() != Some(expected) {
                return Err(self.unexpected());
            }
            self.position += 1;
        }
        Ok(value)
    }

    fn array(&mut self) -> Completion {
        let mut values = Vec::new();
        let mut records = Vec::new();
        self.skip_space();
        if self.peek() == Some(b']') {
            self.position += 1;
            let array = create_array_from_list(values).into();
            self.keep(&array, |_| Parts::Elements(records));
            return Ok(array);
        }
        loop {
            values.push(self.value()?);
            records.extend(self.record.take());
            self.skip_space();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b']') => {
                    self.position += 1;
                    let array = create_array_from_list(values).into();
                    self.keep(&array, |_| Parts::Elements(records));
                    return Ok(array);
                }
                _ => return Err(self.error_at("Expected ',' or ']' after array element")),
            }
        }
    }

    fn object(&mut self) -> Completion {
        let object = Object::new();
        let mut records = FxHashMap::default();
        self.skip_space();
        if self.peek() == Some(b'}') {
            self.position += 1;
            let object = object.into();
            self.keep(&object, |_| Parts::Entries(records));
            return Ok(object);
        }
        let mut first = true;
        loop {
            self.skip_space();
            match self.peek() {
                Some(b'"') => {}
                _ if first => return Err(self.error_at("Expected property name or '}'")),
                _ => return Err(self.error_at("Expected double-quoted property name")),
            }
            first = false;
            let name = PropertyKey::from(&self.string()?);
            self.skip_space();
            match self.peek() {
                Some(b':') => self.position += 1,
                _ => return Err(self.error_at("Expected ':' after property name")),
            }
            let value = self.value()?;
            object.define(&name, value, Attributes::ALL);
            records.extend(self.record.take().map(|record| (name, record)));
            self.skip_space();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b'}') => {
                    self.position += 1;
                    let object = object.into();
                    self.keep(&object, |_| Parts::Entries(records));
                    return Ok(object);
                }
                _ => return Err(self.error_at("Expected ',' or '}' after property value")),
            }
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.position;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.position += 1;
        }
        self.position - start
    }

    fn number(&mut self) -> Completion {
        let start = self.position;
        if self.peek() == Some(b'-') {
            self.position += 1;
            if !self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                return Err(self.error_at("No number after minus sign"));
            }
        }
        if self.peek() == Some(b'0') {
            self.position += 1;
            if self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                return Err(error::syntax_error(&format!(
                    "Unexpected number in JSON at position {} (line {} column {})",
                    self.position,
                    self.line_and_column().0,
                    self.line_and_column().1
                )));
            }
        } else {
            self.digits();
        }
        if self.peek() == Some(b'.') {
            self.position += 1;
            if self.digits() == 0 {
                return Err(self.error_at("Unterminated fractional number"));
            }
        }
        if let Some(b'e' | b'E') = self.peek() {
            self.position += 1;
            if let Some(b'+' | b'-') = self.peek() {
                self.position += 1;
            }
            if self.digits() == 0 {
                return Err(self.error_at("Exponent part is missing a number"));
            }
        }
        let text = String::from_utf16_lossy(&self.units[start..self.position]);
        Ok(text.parse::<f64>().expect("a decimal literal").into())
    }

    fn string(&mut self) -> Completion<JsString> {
        self.position += 1;
        let start = self.position;
        let mut text: Option<StringBuilder> = None;
        loop {
            let Some(&unit) = self.units.get(self.position) else {
                return Err(self.error_at("Unterminated string"));
            };
            match unit {
                0x22 => {
                    let raw = &self.units[start..self.position];
                    let string = match text {
                        Some(text) => text.finish(),
                        None => JsString::from_utf16(raw),
                    };
                    self.position += 1;
                    return Ok(string);
                }
                0x5c => {
                    let text = text.get_or_insert_with(|| {
                        let mut text = StringBuilder::default();
                        text.push(&JsString::from_utf16(&self.units[start..self.position]));
                        text
                    });
                    self.position += 1;
                    let escaped = self.units.get(self.position).copied();
                    let unit = match escaped.and_then(|unit| u8::try_from(unit).ok()) {
                        Some(byte @ (b'"' | b'\\' | b'/')) => u16::from(byte),
                        Some(b'b') => 8,
                        Some(b'f') => 12,
                        Some(b'n') => 10,
                        Some(b'r') => 13,
                        Some(b't') => 9,
                        Some(b'u') => {
                            let mut unit = 0;
                            for _ in 0..4 {
                                self.position += 1;
                                let digit = self
                                    .peek()
                                    .and_then(|byte| char::from(byte).to_digit(16))
                                    .ok_or_else(|| self.error_at("Bad Unicode escape"))?;
                                unit = unit * 16 + digit;
                            }
                            u16::try_from(unit).expect("four digits")
                        }
                        _ if escaped.is_none() => {
                            return Err(self.error_at("Unterminated string"));
                        }
                        _ => return Err(self.error_at("Bad escaped character")),
                    };
                    text.push_unit(unit);
                    self.position += 1;
                }
                0..0x20 => {
                    return Err(self.error_at("Bad control character in string literal"));
                }
                unit => {
                    if let Some(text) = &mut text {
                        text.push_unit(unit);
                    }
                    self.position += 1;
                }
            }
        }
    }
}

/// The state of `JSON.stringify`.
struct Serializer {
    replacer: Option<Value>,
    /// The only keys to include (`PropertyList`).
    allowed: Option<Vec<PropertyKey>>,
    gap: JsString,
    indent: usize,
    stack: Vec<Object>,
    text: StringBuilder,
}

/// `JSON.stringify`.
pub(crate) fn stringify(value: &Value, replacer: &Value, space: &Value) -> Completion {
    let mut serializer = Serializer {
        replacer: None,
        allowed: None,
        gap: gap(space)?,
        indent: 0,
        stack: Vec::new(),
        text: StringBuilder::default(),
    };
    if replacer.as_callable().is_some() {
        serializer.replacer = Some(replacer.clone());
    } else if let Value::Object(list) = replacer
        && is_array(replacer)?
    {
        let mut keys: Vec<PropertyKey> = Vec::new();
        for index in 0..length_of_array_like(list)? {
            let item = list.get(&PropertyKey::from_index(index), replacer)?;
            let name = match &item {
                Value::String(_) | Value::Number(_) => to_string(&item)?,
                Value::Object(object)
                    if matches!(object.slots(), Slots::String(_) | Slots::Number(_)) =>
                {
                    to_string(&item)?
                }
                _ => continue,
            };
            let key = PropertyKey::from(&name);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        serializer.allowed = Some(keys);
    }
    if let (Value::String(text), None) = (value, &serializer.replacer) {
        quote(text, &mut serializer.text);
        return Ok(serializer.text.finish().into());
    }
    let holder = Object::new();
    if serializer.replacer.is_some() {
        holder.define("", value.clone(), Attributes::ALL);
    }
    let written = serializer.property(&holder, &"".into(), value.clone())?;
    Ok(written.then(|| serializer.text.finish()).into())
}

/// Writes one property's value, or nothing for `undefined`.
pub(crate) fn write_property(
    value: &Value,
    key: &dyn Fn() -> JsString,
    (gap, indent): (&str, usize),
    text: &mut StringBuilder,
) -> Completion<()> {
    let mut serializer = Serializer {
        replacer: None,
        allowed: None,
        gap: gap.into(),
        indent,
        stack: Vec::new(),
        text: std::mem::take(text),
    };
    let key = match value {
        Value::Object(_) | Value::BigInt(_) => PropertyKey::from(&key()),
        _ => PropertyKey::Index(0),
    };
    serializer.property(&Object::new(), &key, value.clone())?;
    *text = serializer.text;
    Ok(())
}

fn gap(space: &Value) -> Completion<JsString> {
    let space = match space {
        Value::Object(object) => match object.slots() {
            Slots::Number(_) => to_number(space)?.into(),
            Slots::String(_) => to_string(space)?.into(),
            _ => Value::Undefined,
        },
        space => space.clone(),
    };
    Ok(match space {
        Value::Number(count) => " "
            .repeat(crate::number_to_index(count.get().clamp(0.0, 10.0)))
            .into(),
        Value::String(text) => text.substring(0, text.len().min(10)),
        _ => JsString::empty(),
    })
}

impl Serializer {
    /// `SerializeJSONProperty`: writes the value, or returns `false` for `undefined`.
    fn property(
        &mut self,
        holder: &Object,
        key: &PropertyKey,
        mut value: Value,
    ) -> Completion<bool> {
        if self.replacer.is_none() && self.primitive(&value) {
            return Ok(true);
        }
        if matches!(value, Value::Object(_) | Value::BigInt(_)) {
            let to_json = get_v_at(&value, site!("toJSON"))?;
            if to_json.as_callable().is_some() {
                value = call(&to_json, &value, &[key.to_js_string().into()])?;
            }
        }
        if let Some(replacer) = &self.replacer {
            value = call(
                replacer,
                &holder.into(),
                &[key.to_js_string().into(), value],
            )?;
        }
        if let Value::Object(object) = &value {
            match object.slots() {
                Slots::Number(_) => value = to_number(&value)?.into(),
                Slots::String(_) => value = to_string(&value)?.into(),
                Slots::Boolean(own) => value = (*own).into(),
                Slots::BigInt(own) => value = Value::BigInt(own.clone()),
                _ => {}
            }
        }
        match &value {
            value if self.primitive(value) => {}
            Value::BigInt(_) => {
                return Err(error::type_error("Do not know how to serialize a BigInt"));
            }
            Value::Object(object) if matches!(object.slots(), Slots::RawJson) => {
                let raw = get_v_at(&value, site!("rawJSON"))?;
                self.text.push(&to_string(&raw)?);
            }
            Value::Object(object) if !object.is_callable() => self.container(object, &value)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Writes a primitive value, and returns whether it is one that JSON has.
    #[inline]
    fn primitive(&mut self, value: &Value) -> bool {
        match value {
            Value::String(value) => quote(value, &mut self.text),
            Value::Number(value) if value.get().is_finite() => {
                let shown = NumberText::new(value.get());
                self.text.push_bytes(&[shown.as_bytes()]);
            }
            Value::Null | Value::Number(_) => self.text.push_bytes(&[b"null"]),
            Value::Boolean(value) => {
                let shown: &[u8] = if value.get() { b"true" } else { b"false" };
                self.text.push_bytes(&[shown]);
            }
            _ => return false,
        }
        true
    }

    #[inline]
    fn new_line(&mut self) {
        if !self.gap.is_empty() {
            self.text.push_unit(10);
            for _ in 0..self.indent {
                self.text.push(&self.gap);
            }
        }
    }

    /// `SerializeJSONObject` and `SerializeJSONArray`.
    fn container(&mut self, object: &Object, value: &Value) -> Completion<()> {
        if self.stack.contains(object) {
            return Err(self.circular(object));
        }
        if self.stack.len() > 4000 {
            return Err(error::range_error("Maximum call stack size exceeded"));
        }
        self.stack.push(object.clone());
        self.indent += 1;
        let is_array = is_array(value)?;
        self.text.push_bytes(&[if is_array { b"[" } else { b"{" }]);
        let mut empty = true;
        if is_array {
            let list = object.as_array();
            for index in 0..length_of_array_like(object)? {
                if !empty {
                    self.text.push_bytes(&[b","]);
                }
                empty = false;
                self.new_line();
                let key = PropertyKey::from_index(index);
                let known = match (list, &key) {
                    (Some(list), PropertyKey::Index(index)) => list.get(*index),
                    _ => None,
                };
                let element = match known {
                    Some(element) => element,
                    None => object.get(&key, value)?,
                };
                if !self.property(object, &key, element)? {
                    self.text.push_bytes(&[b"null"]);
                }
                check_length(self.text.len())?;
            }
        } else if self.allowed.is_none()
            && let Some(shape) = object.plain_shape()
        {
            for (position, (key, attributes)) in shape.entries().iter().enumerate() {
                if !attributes.enumerable || key.is_symbol() {
                    continue;
                }
                let element = match object.value_in_shape(shape, position) {
                    Some(element) => element,
                    // Something that this called changed the object.
                    None => object.get(key, value)?,
                };
                self.member(object, key, element, &mut empty)?;
            }
        } else {
            let keys = match &self.allowed {
                Some(keys) => keys.clone(),
                None => enumerable_keys(object)?,
            };
            for key in keys {
                let element = object.get(&key, value)?;
                self.member(object, &key, element, &mut empty)?;
            }
        }
        self.indent -= 1;
        if !empty {
            self.new_line();
        }
        self.text.push_bytes(&[if is_array { b"]" } else { b"}" }]);
        self.stack.pop();
        Ok(())
    }

    /// One property of an object, with what separates it from others.
    fn member(
        &mut self,
        object: &Object,
        key: &PropertyKey,
        value: Value,
        is_first: &mut bool,
    ) -> Completion<()> {
        if value.is_undefined() && self.replacer.is_none() {
            return Ok(());
        }
        let before = self.text.len();
        let name = key.to_js_string();
        if self.gap.is_empty()
            && let Some(name) = unescaped(&name)
        {
            let start: &[u8] = if *is_first { b"\"" } else { b",\"" };
            if self.replacer.is_none()
                && let Value::String(value) = &value
                && let Some(value) = unescaped(value)
            {
                let all = [start, name, b"\":\"", value, b"\""];
                self.text.push_bytes(&all);
                *is_first = false;
                return Ok(());
            }
            self.text.push_bytes(&[start, name, b"\":"]);
        } else {
            if !*is_first {
                self.text.push_bytes(&[b","]);
            }
            self.new_line();
            quote(&name, &mut self.text);
            self.text
                .push_str(if self.gap.is_empty() { ":" } else { ": " });
        }
        if self.property(object, key, value)? {
            *is_first = false;
        } else {
            self.text.truncate(before);
        }
        Ok(())
    }

    /// The error for a cycle, which names its path as V8 does.
    fn circular(&self, object: &Object) -> Throw {
        let start = self
            .stack
            .iter()
            .position(|own| own == object)
            .expect("the object is on the stack");
        let cycle = &self.stack[start..];
        let name = |object: &Object| {
            crate::inspect::constructor_name(object).unwrap_or_else(|| "Object".into())
        };
        let property = |from: &Object, to: &Object| {
            // Without calling anything: neither traps nor getters.
            let is_plain = !matches!(from.slots(), Slots::Proxy(_));
            let keys = is_plain.then(|| from.own_property_keys().ok()).flatten();
            let value = |key: &PropertyKey| from.get_own_property(key).ok().flatten();
            let is_to = |key: &&PropertyKey| {
                value(key).is_some_and(
                    |it| matches!(it.value, PropertyValue::Data(Value::Object(own)) if own == *to),
                )
            };
            let keys = keys.unwrap_or_default();
            let found = keys.iter().find(is_to);
            let key = found.or_else(|| {
                let mut keys = keys.iter();
                keys.find(|key| {
                    value(key).is_some_and(|it| matches!(it.value, PropertyValue::Accessor(..)))
                })
            });
            match key {
                Some(PropertyKey::Index(index)) => format!("index {index}"),
                Some(key) => format!("property '{}'", key.to_js_string()),
                None => "property".into(),
            }
        };
        let mut message = format!(
            "Converting circular structure to JSON\n    --> starting at object with \
             constructor '{}'",
            name(&cycle[0])
        );
        if cycle.len() > 1 {
            message += &format!(
                "\n    |     {} -> object with constructor '{}'",
                property(&cycle[0], &cycle[1]),
                name(&cycle[1])
            );
        }
        if cycle.len() > 3 {
            message += "\n    |     ...";
        }
        if cycle.len() > 2 {
            message += &format!(
                "\n    |     {} -> object with constructor '{}'",
                property(&cycle[cycle.len() - 2], &cycle[cycle.len() - 1]),
                name(&cycle[cycle.len() - 1])
            );
        }
        message += &format!(
            "\n    --- {} closes the circle",
            property(&cycle[cycle.len() - 1], &cycle[0])
        );
        error::type_error(&message)
    }
}

/// Whether JSON has an escape sequence for one of these code units.
#[inline]
fn has_special(units: &[u8]) -> bool {
    /// Not 0 if one of eight is special.
    fn special_in(units: u64) -> u64 {
        const EACH: u64 = 0x0101_0101_0101_0101;
        let below = |units: u64, end: u8| units.wrapping_sub(EACH * u64::from(end)) & !units;
        let is = |unit: u8| below(units ^ (EACH * u64::from(unit)), 1);
        (below(units, 0x20) | is(b'"') | is(b'\\')) & (EACH << 7)
    }
    if let (Some(first), Some(last)) = (units.first_chunk(), units.last_chunk())
        && units.len() < 32
    {
        // The last ones may overlap those before.
        let (all, _) = units.as_chunks::<8>();
        let special = all[1..]
            .iter()
            .map(|it| special_in(u64::from_le_bytes(*it)));
        let ends = special_in(u64::from_le_bytes(*first)) | special_in(u64::from_le_bytes(*last));
        return special.fold(ends, |all, it| all | it) != 0;
    }
    if let (Some(first), Some(last)) = (units.first_chunk(), units.last_chunk())
        && units.len() < 8
    {
        let (first, last) = (u32::from_le_bytes(*first), u32::from_le_bytes(*last));
        return special_in((u64::from(first) << 32) | u64::from(last)) != 0;
    }
    // Without an early end, which the compiler makes faster code of.
    let special = units.iter().fold(0, |special, &unit| {
        let is_special = [unit < 0x20, unit == b'"', unit == b'\\'];
        is_special
            .map(u8::from)
            .into_iter()
            .fold(special, |all, it| all | it)
    });
    special != 0
}

/// The code units of a string that is the same in JSON between its quotes.
#[inline]
fn unescaped(text: &JsString) -> Option<&[u8]> {
    match text.units() {
        Units::Latin1(units) if !has_special(units) => Some(units),
        _ => None,
    }
}

/// `QuoteJSONString`.
pub(crate) fn quote(text: &JsString, output: &mut StringBuilder) {
    if let Some(units) = unescaped(text) {
        return output.push_bytes(&[b"\"", units, b"\""]);
    }
    if let Units::Latin1(units) = text.units() {
        output.push_unit(0x22);
        let mut rest = units;
        while let Some(index) = rest
            .iter()
            .position(|unit| matches!(unit, 0..0x20 | b'"' | b'\\'))
        {
            output.push_units(Units::Latin1(&rest[..index]));
            push_escaped(rest[index].into(), output);
            rest = &rest[index + 1..];
        }
        output.push_units(Units::Latin1(rest));
        output.push_unit(0x22);
        return;
    }
    output.push_unit(0x22);
    let units = text.to_units();
    let is_low = |unit: Option<&u16>| unit.is_some_and(|unit| (0xdc00..0xe000).contains(unit));
    let is_high = |unit: Option<&u16>| unit.is_some_and(|unit| (0xd800..0xdc00).contains(unit));
    // Whether it is half of a surrogate pair.
    let in_pair = |index: usize| {
        (is_high(units.get(index)) && is_low(units.get(index + 1)))
            || (index > 0 && is_low(units.get(index)) && is_high(units.get(index - 1)))
    };
    for (index, &unit) in units.iter().enumerate() {
        match unit {
            0..0x20 | 0x22 | 0x5c => push_escaped(unit, output),
            0xd800..0xe000 if !in_pair(index) => push_escaped(unit, output),
            unit => output.push_unit(unit),
        }
    }
    output.push_unit(0x22);
}

/// Appends the escape sequence of a code unit in a JSON string.
fn push_escaped(unit: u16, output: &mut StringBuilder) {
    output.push_str(match unit {
        8 => "\\b",
        9 => "\\t",
        10 => "\\n",
        12 => "\\f",
        13 => "\\r",
        0x22 => "\\\"",
        0x5c => "\\\\",
        _ => return output.push_str(&format!("\\u{unit:04x}")),
    });
}

#[cfg(test)]
mod tests {
    use super::has_special;

    #[test]
    fn special_units_are_found_at_any_place() {
        let others = [
            b' ', b'!', b'#', b'[', b']', 0x7f, 0x80, 0xa0, 0xa2, 0xdc, 0xff,
        ];
        for length in 0..70 {
            for other in others {
                assert!(!has_special(&vec![other; length]), "{other} {length}");
            }
            for index in 0..length {
                for special in [0, 0x1f, b'"', b'\\'] {
                    let mut units = vec![0xa2; length];
                    units[index] = special;
                    assert!(has_special(&units), "{special} at {index} of {length}");
                }
            }
        }
    }
}

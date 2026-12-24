//! Showing values the way Node's `util.inspect` and `console.log` do.
//!
//! Follows Node's `lib/internal/util/inspect.js`, so that compiled programs print what they
//! print in Node. Colours and `sorted` aren't supported.

use crate::{
    Attributes, Completion, JsString, Object, Property, PropertyKey, PropertyValue, Symbol, Value,
    builtins::Slots, function::FunctionKind, get_v, get_v_at, key, number_to_string,
    promise::State, realm::intrinsics, site,
};

/// The options of `util.inspect` that are supported.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Options {
    /// How deep to look; `None` for no limit.
    pub(crate) depth: Option<i32>,
    pub(crate) break_length: usize,
    /// How many inner levels may share a line.
    pub(crate) compact: usize,
    pub(crate) max_array_length: usize,
    /// Whether to show properties that aren't enumerable.
    pub(crate) show_hidden: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            depth: Some(2),
            break_length: 80,
            compact: 3,
            max_array_length: MAX_ARRAY_LENGTH,
            show_hidden: false,
        }
    }
}

impl Options {
    /// Reads the options a program passes to `console.dir`.
    pub(crate) fn from_object(options: &Value) -> Completion<Self> {
        let mut result = Self::default();
        if !matches!(options, Value::Object(_)) {
            return Ok(result);
        }
        let limit = |name: &str| -> Completion<Option<Option<f64>>> {
            Ok(match get_v(options, &name.into())? {
                Value::Undefined => None,
                Value::Null => Some(None),
                value => Some(Some(crate::to_number(&value)?)),
            })
        };
        #[expect(clippy::cast_possible_truncation, reason = "it saturates")]
        if let Some(depth) = limit("depth")? {
            result.depth = depth
                .filter(|depth| depth.is_finite())
                .map(|depth| depth as i32);
        }
        if let Some(length) = limit("breakLength")? {
            result.break_length = length.map_or(usize::MAX, crate::number_to_index);
        }
        if let Some(length) = limit("maxArrayLength")? {
            result.max_array_length = length.map_or(usize::MAX, crate::number_to_index);
        }
        result.show_hidden = crate::to_boolean(&get_v_at(options, site!("showHidden"))?);
        Ok(result)
    }
}

/// Longer arrays are cut.
const MAX_ARRAY_LENGTH: usize = 100;
const MAX_STRING_LENGTH: usize = 10_000;
const MIN_LINE_LENGTH: usize = 16;

/// `util.inspect(value)`.
pub fn inspect(value: &Value) -> String {
    inspect_with(value, Options::default())
}

/// `util.inspect(value, options)`.
pub fn inspect_with_options(value: &Value, options: &Value) -> Completion<String> {
    Ok(match options {
        Value::Object(_) => inspect_with(value, Options::from_object(options)?),
        _ => inspect(value),
    })
}

pub(crate) fn inspect_with(value: &Value, options: Options) -> String {
    Inspector {
        options,
        seen: Vec::new(),
        circular: Vec::new(),
        indentation: 0,
        current_depth: 0,
    }
    .value(value, 0)
}

/// The name of the constructor an object was made with, if one can be found.
pub(crate) fn constructor_name(object: &Object) -> Option<String> {
    let mut current = Some(object.clone());
    while let Some(own) = current {
        if let Ok(Some(Property {
            value: PropertyValue::Data(constructor @ Value::Object(function)),
            ..
        })) = &own.get_own_property(&key!("constructor"))
            && function.is_callable()
        {
            let name = crate::function::function_name(function);
            if !name.is_empty()
                && matches!(
                    crate::ordinary_has_instance(constructor, &object.into()),
                    Ok(true)
                )
            {
                return Some(name);
            }
        }
        current = own.get_prototype_of().ok()?;
    }
    None
}

/// The keys of an object's enumerable properties, with or without those of elements.
pub(crate) fn enumerable_keys(object: &Object, indices: bool) -> Vec<PropertyKey> {
    let keys = object.own_property_keys().unwrap_or_default();
    keys.into_iter()
        .filter(|key| indices || !matches!(key, PropertyKey::Index(_)))
        .filter(|key| {
            matches!(object.get_own_property(key), Ok(Some(own)) if own.attributes.enumerable)
        })
        .collect()
}

/// The parts of an object's text.
struct Parts {
    base: String,
    open: String,
    close: &'static str,
    is_array: bool,
    keys: Vec<PropertyKey>,
}

struct Inspector {
    options: Options,
    seen: Vec<Object>,
    /// Objects found inside themselves.
    circular: Vec<Object>,
    indentation: usize,
    current_depth: usize,
}

fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The columns a text takes in a terminal.
pub(crate) fn width(text: &str) -> usize {
    if text.is_ascii() {
        return text.len();
    }
    text.chars()
        .map(|c| match u32::from(c) {
            0x300..0x370 | 0x200b..=0x200f | 0x20d0..0x2100 | 0xfe00..0xfe10 | 0xfe20..0xfe30 => 0,
            0x1100..0x1160
            | 0x2e80..0x303f
            | 0x3041..0xa4d0
            | 0xac00..0xd7a4
            | 0xf900..0xfb00
            | 0xfe30..0xfe70
            | 0xff01..0xff61
            | 0xffe0..0xffe7
            | 0x1f300..0x1f650
            | 0x1f900..0x1fa00
            | 0x20000..0x3fffe => 2,
            _ => 1,
        })
        .sum()
}

fn remaining_text(remaining: usize) -> String {
    let plural = if remaining > 1 { "s" } else { "" };
    format!("... {remaining} more item{plural}")
}

fn empty_items(count: usize) -> String {
    let plural = if count > 1 { "s" } else { "" };
    format!("<{count} empty item{plural}>")
}

/// `strEscape`: a string in quotes, preferably single ones.
fn quote(units: &[u16]) -> String {
    let has = |c: u8| units.contains(&u16::from(c));
    let mark = if !has(b'\'') {
        '\''
    } else if !has(b'"') {
        '"'
    } else if !has(b'`') && !units.windows(2).any(|pair| pair == [0x24, 0x7b]) {
        '`'
    } else {
        '\''
    };
    format!("{mark}{}{mark}", escape(units, mark == '\''))
}

fn escape(units: &[u16], single_quotes: bool) -> String {
    let mut text = String::new();
    for c in char::decode_utf16(units.iter().copied()) {
        match c {
            Err(lone) => text += &format!("\\u{:X}", lone.unpaired_surrogate()),
            Ok('\'') if single_quotes => text += "\\'",
            Ok('\\') => text += "\\\\",
            Ok('\u{8}') => text += "\\b",
            Ok('\t') => text += "\\t",
            Ok('\n') => text += "\\n",
            Ok('\u{c}') => text += "\\f",
            Ok('\r') => text += "\\r",
            Ok(c) if c < ' ' || ('\u{7f}'..'\u{a0}').contains(&c) => {
                text += &format!("\\x{:02X}", u32::from(c));
            }
            Ok(c) => text.push(c),
        }
    }
    text
}

pub(crate) fn format_number(number: f64) -> String {
    if number == 0.0 && number.is_sign_negative() {
        "-0".into()
    } else {
        number_to_string(number).to_string()
    }
}

/// `getPrefix`.
fn prefix(constructor: Option<&str>, tag: &str, fallback: &str, size: &str) -> String {
    let Some(constructor) = constructor else {
        return if !tag.is_empty() && fallback != tag {
            format!("[{fallback}{size}: null prototype] [{tag}] ")
        } else {
            format!("[{fallback}{size}: null prototype] ")
        };
    };
    let mut result = format!("{constructor}{size} ");
    if !tag.is_empty() {
        let shown = constructor.find(tag).is_some_and(|start| {
            constructor[start + tag.len()..]
                .chars()
                .next()
                .is_none_or(|next| !next.to_lowercase().eq([next]))
        });
        if !shown {
            result += &format!("[{tag}] ");
        }
    }
    result
}

impl Inspector {
    fn primitive(&self, value: &Value) -> String {
        match value {
            Value::String(text) => self.string(text),
            Value::Number(number) => format_number(*number),
            Value::BigInt(value) => format!("{value}n"),
            Value::Symbol(symbol) => symbol.descriptive_string(),
            Value::Boolean(value) => value.to_string(),
            Value::Null => "null".into(),
            _ => "undefined".into(),
        }
    }

    fn string(&self, text: &JsString) -> String {
        let mut units = text.to_units();
        let mut trailer = String::new();
        if units.len() > MAX_STRING_LENGTH {
            let remaining = units.len() - MAX_STRING_LENGTH;
            let plural = if remaining > 1 { "s" } else { "" };
            trailer = format!("... {remaining} more character{plural}");
            units.truncate(MAX_STRING_LENGTH);
        }
        if units.len() > MIN_LINE_LENGTH
            && units.len() + self.indentation + 4 > self.options.break_length
        {
            let lines: Vec<String> = units
                .split_inclusive(|&unit| unit == 10)
                .map(quote)
                .collect();
            let separator = format!(" +\n{}", " ".repeat(self.indentation + 2));
            return lines.join(&separator) + &trailer;
        }
        quote(&units) + &trailer
    }

    /// `formatValue`.
    fn value(&mut self, value: &Value, level: usize) -> String {
        let Value::Object(object) = value else {
            return self.primitive(value);
        };
        let mut object = object.clone();
        while let Slots::Proxy(proxy) = object.slots() {
            let Some(target) = proxy.target() else {
                return "<Revoked Proxy>".into();
            };
            object = target;
        }
        if let Some(text) = self.custom(&object, value, level) {
            return text;
        }
        if self.seen.contains(&object) {
            let index = self.circular.iter().position(|own| *own == object);
            let index = index.unwrap_or_else(|| {
                self.circular.push(object);
                self.circular.len() - 1
            });
            return format!("[Circular *{}]", index + 1);
        }
        self.raw(&object, level)
    }

    /// Calls the object's own `[nodejs.util.inspect.custom]`.
    fn custom(&mut self, object: &Object, context: &Value, level: usize) -> Option<String> {
        let symbol = crate::builtins::symbol_for(&"nodejs.util.inspect.custom".into());
        let method = get_v(&object.into(), &symbol.into()).ok()?;
        method.as_callable()?;
        if let Ok(Some(Property {
            value: PropertyValue::Data(constructor),
            ..
        })) = object.get_own_property(&key!("constructor"))
            && let Ok(Value::Object(prototype)) = get_v_at(&constructor, site!("prototype"))
            && prototype == *object
        {
            return None;
        }
        let depth = match self.options.depth {
            Some(depth) => f64::from(depth) - crate::value::length_to_number(level),
            None => f64::INFINITY,
        };
        let options = Object::new();
        let full = self.options.depth.map_or(f64::INFINITY, f64::from);
        options.define("depth", full.into(), Attributes::ALL);
        let inspector = crate::function::builtin("inspect", 2, |call| {
            let options = Options::from_object(call.borrowed(1))?;
            Ok(inspect_with(call.borrowed(0), options).into())
        });
        let shown = crate::call(
            &method,
            context,
            &[depth.into(), options.into(), inspector.into()],
        );
        match shown.ok()? {
            Value::String(text) => {
                let indentation = format!("\n{}", " ".repeat(self.indentation));
                Some(text.to_string().replace('\n', &indentation))
            }
            Value::Object(own) if own == *object => None,
            other => Some(self.value(&other, level)),
        }
    }

    /// The constructor's name, or the text for an object without one in its prototype chain.
    fn constructor(&mut self, object: &Object, level: usize) -> Option<String> {
        if let Some(name) = constructor_name(object) {
            return Some(name);
        }
        let first = object.get_prototype_of().ok()??;
        if self
            .options
            .depth
            .is_some_and(|depth| i32::try_from(level).is_ok_and(|level| level > depth))
        {
            return Some("Object <Complex prototype>".into());
        }
        Some(if let Some(name) = self.constructor(&first, level + 1) {
            format!("Object <{name}>")
        } else {
            let mut options = self.options;
            options.depth = Some(0);
            let shown = Inspector {
                options,
                seen: Vec::new(),
                circular: Vec::new(),
                indentation: 0,
                current_depth: 0,
            }
            .raw(&first, 1);
            format!("Object <{shown}>")
        })
    }

    /// `getKeys`, or `getOwnNonIndexProperties` for arrays: the enumerable properties.
    fn keys(&self, object: &Object, indices: bool) -> Vec<PropertyKey> {
        if self.options.show_hidden {
            let mut keys = object.own_property_keys().unwrap_or_default();
            keys.retain(|key| indices || !matches!(key, PropertyKey::Index(_)));
            return keys;
        }
        enumerable_keys(object, indices)
    }

    /// `formatRaw`.
    fn raw(&mut self, object: &Object, level: usize) -> String {
        let constructor = self.constructor(object, level);
        let constructor = constructor.as_deref();
        let tag = Self::tag(object);
        let is_deep = self
            .options
            .depth
            .is_some_and(|depth| i32::try_from(level).is_ok_and(|level| level > depth));
        let prefixed = |fallback: &str| prefix(constructor, &tag, fallback, "");
        let sized =
            |fallback: &str, size: usize| prefix(constructor, &tag, fallback, &format!("({size})"));
        let mut parts = Parts {
            base: String::new(),
            open: "{".into(),
            close: "}",
            is_array: false,
            keys: Vec::new(),
        };
        match object.slots() {
            Slots::Array(array) => {
                let length = array.length() as usize;
                parts.keys = self.keys(object, false);
                parts.is_array = true;
                parts.close = "]";
                parts.open = if constructor == Some("Array") && tag.is_empty() {
                    "[".into()
                } else {
                    format!("{}[", sized("Array", length))
                };
                if length == 0 && parts.keys.is_empty() {
                    return format!("{}]", parts.open);
                }
            }
            Slots::TypedArray(array) => {
                let length = array.length().unwrap_or(0);
                parts.keys = self.keys(object, false);
                parts.is_array = true;
                parts.close = "]";
                parts.open = format!("{}[", sized(array.element.name(), length));
                if length == 0 && parts.keys.is_empty() {
                    return format!("{}]", parts.open);
                }
            }
            slots => {
                parts.keys = self.keys(object, true);
                let is_empty = parts.keys.is_empty();
                match slots {
                    Slots::Set(table) | Slots::Map(table) => {
                        let name = if matches!(slots, Slots::Set(_)) {
                            "Set"
                        } else {
                            "Map"
                        };
                        parts.open = format!("{}{{", sized(name, table.len()));
                        if table.len() == 0 && is_empty {
                            return format!("{}}}", parts.open);
                        }
                    }
                    Slots::Iterator(iterator)
                        if let Some((name, is_entries, _)) = iterator.preview() =>
                    {
                        let kind = format!("{name} Iterator");
                        let shown = if tag == kind {
                            kind
                        } else {
                            format!("{tag}] [{kind}")
                        };
                        let shown = if is_entries {
                            shown.replace(" Iterator", " Entries")
                        } else {
                            shown
                        };
                        parts.open = format!("[{shown}] {{");
                    }
                    Slots::Function(_) | Slots::BoundFunction(_) => {
                        parts.base = Self::function(object, constructor, &tag);
                        if is_empty {
                            return parts.base;
                        }
                    }
                    Slots::Arguments => {
                        parts.open = "[Arguments] {".into();
                        if is_empty {
                            return "[Arguments] {}".into();
                        }
                    }
                    Slots::Date(_) | Slots::RegExp(_) => {
                        let (name, text) = match slots {
                            Slots::Date(time) => (
                                "Date",
                                crate::builtins::date::iso_string(time.get())
                                    .unwrap_or_else(|| "Invalid Date".into()),
                            ),
                            _ => (
                                "RegExp",
                                crate::builtins::regexp::literal(object).unwrap_or_default(),
                            ),
                        };
                        let prefix = prefix(constructor, &tag, name, "");
                        parts.base = if prefix == format!("{name} ") {
                            text
                        } else {
                            format!("{prefix}{text}")
                        };
                        if is_empty {
                            return parts.base;
                        }
                    }
                    Slots::Error => {
                        parts.base = self.error(object, constructor, &tag, &mut parts.keys);
                        if parts.keys.is_empty() {
                            return parts.base;
                        }
                    }
                    Slots::ArrayBuffer(buffer) => {
                        let name = if buffer.is_shared() {
                            "SharedArrayBuffer"
                        } else {
                            "ArrayBuffer"
                        };
                        parts.open = format!("{}{{", prefixed(name));
                    }
                    Slots::DataView(_) => parts.open = format!("{}{{", prefixed("DataView")),
                    Slots::Promise(_) => parts.open = format!("{}{{", prefixed("Promise")),
                    Slots::WeakSet(_) => parts.open = format!("{}{{", prefixed("WeakSet")),
                    Slots::WeakMap(_) => parts.open = format!("{}{{", prefixed("WeakMap")),
                    Slots::WeakRef(_) => parts.open = format!("{}{{", prefixed("WeakRef")),
                    Slots::Namespace(_) => {
                        parts.open = format!("{}{{", prefix(constructor, &tag, "Module", ""));
                    }
                    Slots::Number(_)
                    | Slots::String(_)
                    | Slots::Boolean(_)
                    | Slots::BigInt(_)
                    | Slots::Symbol(_) => {
                        parts.base = self.boxed(object, constructor, &tag);
                        if let Slots::String(text) = slots {
                            parts.keys.drain(..text.len());
                        }
                        if parts.keys.is_empty() {
                            return parts.base;
                        }
                    }
                    _ => {
                        if constructor != Some("Object") || !tag.is_empty() {
                            parts.open = format!("{}{{", prefixed("Object"));
                        }
                        if is_empty {
                            return format!("{}}}", parts.open);
                        }
                    }
                }
            }
        }
        if is_deep {
            let fallback = prefix(constructor, &tag, "Object", "");
            let name = if matches!(object.slots(), Slots::Array(_)) && tag.is_empty() {
                constructor.map_or(fallback.clone(), |name| format!("{name} "))
            } else {
                fallback
            };
            let name = name.trim_end_matches(' ');
            return if constructor.is_some() {
                format!("[{name}]")
            } else {
                name.into()
            };
        }
        let level = level + 1;
        self.seen.push(object.clone());
        self.current_depth = level;
        let mut output = self.contents(object, level);
        for key in std::mem::take(&mut parts.keys) {
            if let Ok(Some(property)) = object.get_own_property(&key) {
                output.push(self.property(&key, &property, level));
            }
        }
        if let Some(index) = self.circular.iter().position(|own| own == object) {
            let reference = format!("<ref *{}>", index + 1);
            parts.base = if parts.base.is_empty() {
                reference
            } else {
                format!("{reference} {}", parts.base)
            };
        }
        self.seen.pop();
        self.single_string(output, &parts, level, Some(object))
    }

    fn tag(object: &Object) -> String {
        let key = PropertyKey::from(Symbol::to_string_tag());
        let own = object.get_own_property(&key);
        if matches!(own, Ok(Some(own)) if own.attributes.enumerable) {
            return String::new();
        }
        match get_v(&object.into(), &key) {
            Ok(Value::String(tag)) => tag.to_string(),
            _ => String::new(),
        }
    }

    /// `getFunctionBase` and `getClassBase`.
    fn function(object: &Object, constructor: Option<&str>, tag: &str) -> String {
        let name = match get_v_at(&object.into(), site!("name")) {
            Ok(Value::String(name)) => name.to_string(),
            _ => String::new(),
        };
        let kind = match object.slots() {
            Slots::Function(function) => function.kind(),
            _ => None,
        };
        if let Some(FunctionKind::Class | FunctionKind::DerivedClass) = kind {
            let own = object.get_own_property(&key!("name"));
            let name = if matches!(own, Ok(Some(_))) && !name.is_empty() {
                name
            } else {
                "(anonymous)".into()
            };
            let mut base = format!("class {name}");
            match constructor {
                Some(constructor) => {
                    if constructor != "Function" {
                        base += &format!(" [{constructor}]");
                    }
                    if !tag.is_empty() && constructor != tag {
                        base += &format!(" [{tag}]");
                    }
                    if let Ok(Some(parent)) = object.get_prototype_of()
                        && let Ok(Value::String(parent)) =
                            get_v_at(&(&parent).into(), site!("name"))
                        && !parent.is_empty()
                    {
                        base += &format!(" extends {parent}");
                    }
                }
                None => base += " extends [null prototype]",
            }
            return format!("[{base}]");
        }
        let kind = match kind {
            Some(FunctionKind::Async) => "AsyncFunction",
            Some(FunctionKind::Generator) => "GeneratorFunction",
            Some(FunctionKind::AsyncGenerator) => "AsyncGeneratorFunction",
            _ => "Function",
        };
        let mut base = format!("[{kind}");
        if constructor.is_none() {
            base += " (null prototype)";
        }
        if name.is_empty() {
            base += " (anonymous)";
        } else {
            base += &format!(": {name}");
        }
        base += "]";
        if let Some(constructor) = constructor
            && constructor != kind
        {
            base += &format!(" {constructor}");
        }
        if !tag.is_empty() && constructor != Some(tag) {
            base += &format!(" [{tag}]");
        }
        base
    }

    fn boxed(&self, object: &Object, constructor: Option<&str>, tag: &str) -> String {
        let (kind, value): (_, Value) = match object.slots() {
            Slots::Number(value) => ("Number", (*value).into()),
            Slots::String(value) => ("String", value.clone().into()),
            Slots::Boolean(value) => ("Boolean", (*value).into()),
            Slots::BigInt(value) => ("BigInt", Value::BigInt(value.clone())),
            Slots::Symbol(value) => ("Symbol", value.clone().into()),
            _ => unreachable!("only called for boxed primitives"),
        };
        let mut base = format!("[{kind}");
        if constructor != Some(kind) {
            base += &constructor.map_or(" (null prototype)".into(), |name| format!(" ({name})"));
        }
        base += &format!(": {}]", self.primitive(&value));
        if !tag.is_empty() && Some(tag) != constructor {
            base += &format!(" [{tag}]");
        }
        base
    }

    /// `formatError`.
    fn error(
        &mut self,
        object: &Object,
        constructor: Option<&str>,
        tag: &str,
        keys: &mut Vec<PropertyKey>,
    ) -> String {
        let this = Value::from(object);
        let text = |key: PropertyKey| match get_v(&this, &key) {
            Ok(Value::String(text)) => Some(text.to_string()),
            _ => None,
        };
        let message = text(key!("message"));
        let name = text(key!("name"));
        let mut stack = match get_v_at(&this, site!("stack")) {
            Ok(Value::String(stack)) if !stack.is_empty() => stack.to_string(),
            _ => {
                let name = name.clone().unwrap_or_else(|| "Error".into());
                match &message {
                    Some(message) if !message.is_empty() => format!("{name}: {message}"),
                    _ => name,
                }
            }
        };
        keys.retain(|key| {
            let hidden =
                |text: &Option<String>| text.as_ref().is_none_or(|text| stack.contains(text));
            !(*key == key!("stack")
                || *key == key!("message") && hidden(&message)
                || *key == key!("name") && hidden(&name))
        });
        for key in [key!("cause"), key!("errors")] {
            let own = matches!(object.get_own_property(&key), Ok(Some(_)));
            let shown = key != key!("errors")
                || matches!(get_v(&this, &key), Ok(Value::Object(list)) if list.as_array().is_some());
            if own && shown && !keys.contains(&key) {
                keys.push(key);
            }
        }
        // improveStack.
        let name = name.unwrap_or_else(|| "Error".into());
        if constructor.is_none()
            || name.ends_with("Error")
                && stack.strip_prefix(&name).is_some_and(|rest| {
                    rest.is_empty() || rest.starts_with(':') || rest.starts_with('\n')
                })
        {
            let prefix = prefix(constructor, tag, "Error", "");
            let prefix = prefix.trim_end_matches(' ');
            if name != prefix {
                let rest = stack[name.len().min(stack.len())..].to_string();
                stack = if prefix.contains(&name) {
                    format!("{prefix}{rest}")
                } else {
                    format!("{prefix} [{name}]{rest}")
                };
            }
        }
        // An error without a stack trace is wrapped in brackets.
        let from = message
            .filter(|message| !message.is_empty())
            .and_then(|message| stack.find(&message).map(|start| start + message.len()))
            .unwrap_or(0);
        if !stack[from..].contains("\n    at") {
            stack = format!("[{stack}]");
        }
        if self.indentation > 0 {
            stack = stack.replace('\n', &format!("\n{}", " ".repeat(self.indentation)));
        }
        stack
    }

    /// What `formatter` gives in `formatRaw`: everything but the properties.
    fn contents(&mut self, object: &Object, level: usize) -> Vec<String> {
        match object.slots() {
            Slots::Array(array) => self.array(object, array.length() as usize, level),
            Slots::TypedArray(array) => {
                let length = array.length().unwrap_or(0);
                let shown = length.min(self.options.max_array_length);
                let mut output: Vec<_> = (0..shown)
                    .filter_map(|index| array.get(index))
                    .map(|value| self.primitive(&value))
                    .collect();
                if length > shown {
                    output.push(remaining_text(length - shown));
                }
                output
            }
            Slots::Set(table) => self.indented(|own| {
                own.items(table.entries(), |own, (value, _)| own.value(&value, level))
            }),
            Slots::Map(table) => self.indented(|own| {
                own.items(table.entries(), |own, (key, value)| {
                    let key = own.value(&key, level);
                    format!("{key} => {}", own.value(&value, level))
                })
            }),
            Slots::Iterator(iterator) if let Some((_, _, values)) = iterator.preview() => {
                self.indented(|own| own.items(values, |own, value| own.value(&value, level)))
            }
            Slots::Promise(promise) => vec![match &*promise.state.borrow() {
                State::Pending(_) => "<pending>".into(),
                State::Fulfilled(value) => self.indented(|own| own.value(value, level)),
                State::Rejected(reason) => {
                    format!(
                        "<rejected> {}",
                        self.indented(|own| own.value(reason, level))
                    )
                }
            }],
            Slots::WeakSet(_) | Slots::WeakMap(_) => vec!["<items unknown>".into()],
            Slots::WeakRef(target) => {
                let target = target.get();
                vec![self.indented(|own| own.value(&target, level))]
            }
            Slots::ArrayBuffer(buffer) => {
                let Some(length) = buffer.len() else {
                    return vec!["(detached)".into(), "[byteLength]: 0".into()];
                };
                let shown = length.min(self.options.max_array_length);
                let bytes: Vec<_> = buffer.to_vec()[..shown]
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                let mut bytes = bytes.join(" ");
                if length > shown {
                    let remaining = length - shown;
                    let plural = if remaining > 1 { "s" } else { "" };
                    bytes += &format!(" ... {remaining} more byte{plural}");
                }
                vec![
                    format!("[Uint8Contents]: <{bytes}>"),
                    format!("[byteLength]: {length}"),
                ]
            }
            Slots::DataView(_) => ["byteLength", "byteOffset", "buffer"]
                .map(|name| {
                    let value = get_v(&object.into(), &name.into()).unwrap_or_default();
                    format!(
                        "[{name}]: {}",
                        self.indented(|own| own.value(&value, level))
                    )
                })
                .into(),
            _ => Vec::new(),
        }
    }

    fn indented<T>(&mut self, format: impl FnOnce(&mut Self) -> T) -> T {
        self.indentation += 2;
        let result = format(self);
        self.indentation -= 2;
        result
    }

    fn items<T>(
        &mut self,
        entries: Vec<T>,
        mut format: impl FnMut(&mut Self, T) -> String,
    ) -> Vec<String> {
        let remaining = entries.len().saturating_sub(self.options.max_array_length);
        let mut output: Vec<_> = entries
            .into_iter()
            .take(self.options.max_array_length)
            .map(|entry| format(self, entry))
            .collect();
        if remaining > 0 {
            output.push(remaining_text(remaining));
        }
        output
    }

    /// `formatArray` and `formatSpecialArray`.
    fn array(&mut self, object: &Object, length: usize, level: usize) -> Vec<String> {
        let mut output = Vec::new();
        let mut index = 0;
        while index < length && output.len() < self.options.max_array_length {
            if let Ok(Some(property)) = object.get_own_property(&PropertyKey::from_index(index)) {
                output.push(self.property_value(&property, level));
                index += 1;
            } else {
                let next = next_element(object, index, length);
                output.push(empty_items(next - index));
                index = next;
            }
        }
        if index < length {
            output.push(remaining_text(length - index));
        }
        output
    }

    fn property_value(&mut self, property: &Property, level: usize) -> String {
        match &property.value {
            PropertyValue::Data(value) => self.indented(|own| own.value(value, level)),
            PropertyValue::Accessor(Value::Undefined, Value::Undefined) => "undefined".into(),
            PropertyValue::Accessor(_, Value::Undefined) => "[Getter]".into(),
            PropertyValue::Accessor(Value::Undefined, _) => "[Setter]".into(),
            PropertyValue::Accessor(..) => "[Getter/Setter]".into(),
        }
    }

    /// `formatProperty`.
    fn property(&mut self, key: &PropertyKey, property: &Property, level: usize) -> String {
        let value = self.property_value(property, level);
        let name = match key {
            PropertyKey::Symbol(symbol) => {
                let text = JsString::from(symbol.descriptive_string());
                format!("[{}]", escape(&text.to_units(), true))
            }
            key => {
                let text = key.to_js_string();
                let shown = text.to_string();
                let is_identifier = shown.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && shown.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
                if shown == "__proto__" {
                    "['__proto__']".into()
                } else if !property.attributes.enumerable {
                    format!("[{}]", escape(&text.to_units(), true))
                } else if is_identifier {
                    shown
                } else {
                    quote(&text.to_units())
                }
            }
        };
        format!("{name}: {value}")
    }

    /// `reduceToSingleString`.
    fn single_string(
        &self,
        output: Vec<String>,
        parts: &Parts,
        level: usize,
        value: Option<&Object>,
    ) -> String {
        let entries = output.len();
        let output = if parts.is_array && entries > 6 {
            self.group(output, value)
        } else {
            output
        };
        let base = if parts.base.is_empty() {
            String::new()
        } else {
            format!("{} ", parts.base)
        };
        if self.current_depth - level < self.options.compact && entries == output.len() {
            let start =
                output.len() + self.indentation + length(&parts.open) + length(&parts.base) + 10;
            let total =
                output.iter().map(|entry| length(entry)).sum::<usize>() + output.len() + start;
            if total <= self.options.break_length
                && start + 2 * output.len() <= self.options.break_length
                && !parts.base.contains('\n')
                && !output.iter().any(|entry| entry.contains('\n'))
            {
                return format!("{base}{} {} {}", parts.open, output.join(", "), parts.close);
            }
        }
        let indentation = format!("\n{}", " ".repeat(self.indentation));
        format!(
            "{base}{}{indentation}  {}{indentation}{}",
            parts.open,
            output.join(&format!(",{indentation}  ")),
            parts.close
        )
    }

    /// `groupArrayElements`: arranges short entries in columns.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small numbers"
    )]
    fn group(&self, mut output: Vec<String>, value: Option<&Object>) -> Vec<String> {
        let extra = (output.len() > self.options.max_array_length)
            .then(|| output.pop())
            .flatten();
        let total_entries = output.len() + usize::from(extra.is_some());
        let widths: Vec<usize> = output.iter().map(|entry| width(entry)).collect();
        let max_width = widths.iter().copied().max().unwrap_or(0);
        let total: usize = widths.iter().map(|width| width + 2).sum();
        let actual_max = max_width + 2;
        let break_length = self.options.break_length;
        let restore = |mut output: Vec<String>, extra: Option<String>| {
            output.extend(extra);
            output
        };
        if actual_max * 3 + self.indentation >= break_length
            || !(total as f64 / actual_max as f64 > 5.0 || max_width <= 6)
        {
            return restore(output, extra);
        }
        let average_bias = (actual_max as f64 - total as f64 / total_entries as f64).sqrt();
        let biased_max = (actual_max as f64 - 3.0 - average_bias).max(1.0);
        let columns =
            ((2.5 * biased_max * output.len() as f64).sqrt() / biased_max + 0.5).floor() as usize;
        let columns = columns
            .min((break_length - self.indentation) / actual_max)
            .min(self.options.compact * 4)
            .min(15);
        if columns <= 1 {
            return restore(output, extra);
        }
        let line_widths: Vec<usize> = (0..columns)
            .map(|column| {
                widths
                    .iter()
                    .skip(column)
                    .step_by(columns)
                    .max()
                    .unwrap_or(&0)
                    + 2
            })
            .collect();
        let pad_start = value.is_some_and(|object| {
            (0..total_entries).all(|index| {
                matches!(
                    object.get(&PropertyKey::from_index(index), &object.into()),
                    Ok(Value::Number(_) | Value::BigInt(_))
                )
            })
        });
        let mut lines = Vec::new();
        for (line, line_entries) in output.chunks(columns).enumerate() {
            let mut text = String::new();
            for (column, entry) in line_entries.iter().enumerate() {
                let is_last = column + 1 == line_entries.len();
                let entry_width = widths[line * columns + column] + if is_last { 0 } else { 2 };
                let target = line_widths[column] - if is_last { 2 } else { 0 };
                let padding = " ".repeat(target.saturating_sub(entry_width));
                if pad_start {
                    text += &padding;
                }
                text += entry;
                if !is_last {
                    text += ", ";
                    if !pad_start {
                        text += &padding;
                    }
                }
            }
            lines.push(text);
        }
        restore(lines, extra)
    }
}

/// The index of the first element at or after `index`, or the length.
fn next_element(object: &Object, index: usize, length: usize) -> usize {
    object
        .own_property_keys()
        .unwrap_or_default()
        .iter()
        .filter_map(|key| match key {
            PropertyKey::Index(own) => Some(*own as usize),
            _ => None,
        })
        .find(|&own| own >= index)
        .unwrap_or(length)
}

/// `util.format`, as `console.log` uses it.
pub fn format(arguments: &[Value]) -> Completion<String> {
    let mut text = String::new();
    let mut rest = arguments;
    if let [Value::String(first), others @ ..] = arguments {
        rest = others;
        let first = first.to_string();
        if others.is_empty() {
            return Ok(first);
        }
        let mut characters = first.chars().peekable();
        while let Some(c) = characters.next() {
            let Some(&directive) = characters.peek().filter(|_| c == '%') else {
                text.push(c);
                continue;
            };
            if directive == '%' {
                characters.next();
                text.push('%');
                continue;
            }
            let Some((argument, others)) = rest.split_first() else {
                text.push(c);
                continue;
            };
            let formatted = match directive {
                's' => format_string(argument)?,
                'd' => format_as_number(argument, crate::to_number)?,
                'i' => format_as_number(argument, |value| parse_number("parseInt", value))?,
                'f' => format_as_number(argument, |value| parse_number("parseFloat", value))?,
                'j' => {
                    let json = crate::builtins::json_stringify(argument)?;
                    crate::to_string(&json)?.to_string()
                }
                'O' => inspect(argument),
                'o' => inspect_with(
                    argument,
                    Options {
                        depth: Some(4),
                        show_hidden: true,
                        ..Options::default()
                    },
                ),
                'c' => String::new(),
                _ => {
                    text.push(c);
                    continue;
                }
            };
            characters.next();
            rest = others;
            text += &formatted;
        }
        if !rest.is_empty() {
            text.push(' ');
        }
    }
    let shown: Vec<_> = rest
        .iter()
        .map(|value| match value {
            Value::String(text) => text.to_string(),
            value => inspect(value),
        })
        .collect();
    Ok(text + &shown.join(" "))
}

fn parse_number(name: &str, value: &Value) -> Completion<f64> {
    let global = &intrinsics().global;
    let function = global.get(&name.into(), &global.into())?;
    crate::to_number(&crate::call(
        &function,
        &Value::Undefined,
        std::slice::from_ref(value),
    )?)
}

fn format_as_number(
    value: &Value,
    convert: impl Fn(&Value) -> Completion<f64>,
) -> Completion<String> {
    Ok(match value {
        Value::BigInt(value) => format!("{value}n"),
        Value::Symbol(_) => "NaN".into(),
        value => format_number(convert(value)?),
    })
}

/// `%s`.
fn format_string(value: &Value) -> Completion<String> {
    Ok(match value {
        Value::Number(number) => format_number(*number),
        Value::BigInt(value) => format!("{value}n"),
        Value::Symbol(symbol) => symbol.descriptive_string(),
        Value::Object(object) if !object.is_callable() && has_builtin_to_string(object) => {
            inspect_with(
                value,
                Options {
                    depth: Some(0),
                    ..Options::default()
                },
            )
        }
        value => crate::to_string(value)?.to_string(),
    })
}

fn has_builtin_to_string(object: &Object) -> bool {
    let method = get_v_at(&object.into(), site!("toString")).unwrap_or_default();
    match method.as_callable().map(Object::slots) {
        Some(Slots::Function(function)) => {
            function.kind().is_none() && !matches!(object.slots(), Slots::Error)
        }
        _ => true,
    }
}

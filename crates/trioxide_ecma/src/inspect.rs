//! Showing values the way Node's `util.inspect` and `console.log` do.
//!
//! Follows Node's `lib/internal/util/inspect.js`, so that compiled programs print what they
//! print in Node. The styles of colours can't be changed.

use std::cell::RefCell;

use crate::{
    Attributes, Boolean, Completion, JsString, Object, Property, PropertyKey, PropertyValue,
    Symbol, Value, builtins::Slots, function::FunctionKind, get_v, get_v_at, key, number_to_string,
    promise::State, realm::intrinsics, site,
};

/// The options of `util.inspect`.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "they are options of `util.inspect`"
)]
pub(crate) struct Options {
    /// How deep to look; `None` for no limit.
    pub(crate) depth: Option<i32>,
    pub(crate) break_length: usize,
    pub(crate) compact: Compact,
    pub(crate) max_array_length: usize,
    pub(crate) max_string_length: usize,
    /// Whether to show properties that aren't enumerable.
    pub(crate) show_hidden: bool,
    pub(crate) show_proxy: bool,
    pub(crate) colors: bool,
    pub(crate) custom_inspect: bool,
    pub(crate) numeric_separator: bool,
    pub(crate) sorted: Sorted,
    pub(crate) getters: Getters,
    /// The options as the program gave them, for its own inspecting methods.
    pub(crate) user: Option<Object>,
}

/// The `compact` option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Compact {
    /// `true`: as much on a line as fits.
    Lines,
    /// How many inner levels may share a line; 0 for `false`.
    Levels(usize),
}

/// The `sorted` option.
#[derive(Debug, Clone)]
pub(crate) enum Sorted {
    No,
    Yes,
    By(Value),
}

/// The `getters` option: which getters are called to show their values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Getters {
    None,
    All,
    WithoutSetter,
    WithSetter,
}

thread_local! {
    /// `util.inspect.defaultOptions`, once a program has asked for it.
    static DEFAULTS: RefCell<Option<Object>> = const { RefCell::new(None) };
    /// `util.inspect`, once a program has it.
    static INSPECT: RefCell<Option<Object>> = const { RefCell::new(None) };
}

/// Makes an object the options that apply where a program gives none.
pub fn set_inspect_defaults(options: &Object) {
    DEFAULTS.with(|defaults| *defaults.borrow_mut() = Some(options.clone()));
}

/// Makes a function the one that values' own inspecting methods get.
pub fn set_inspect_function(function: &Object) {
    INSPECT.with(|inspect| *inspect.borrow_mut() = Some(function.clone()));
}

const PLAIN: Options = Options {
    depth: Some(2),
    break_length: 80,
    compact: Compact::Levels(3),
    max_array_length: MAX_ARRAY_LENGTH,
    max_string_length: MAX_STRING_LENGTH,
    show_hidden: false,
    show_proxy: false,
    colors: false,
    custom_inspect: true,
    numeric_separator: false,
    sorted: Sorted::No,
    getters: Getters::None,
    user: None,
};

impl Default for Options {
    fn default() -> Self {
        let defaults = DEFAULTS.with(|defaults| defaults.borrow().clone());
        defaults
            .and_then(|defaults| PLAIN.with(&defaults).ok())
            .unwrap_or(PLAIN)
    }
}

impl Options {
    /// Reads the options a program passes to `util.inspect` or `console.dir`.
    pub(crate) fn from_object(options: &Value) -> Completion<Self> {
        Self::default().with_object(options)
    }

    pub(crate) fn with_object(self, options: &Value) -> Completion<Self> {
        match options {
            Value::Object(options) => {
                let mut result = self.with(options)?;
                result.user = Some(options.clone());
                Ok(result)
            }
            _ => Ok(self),
        }
    }

    fn with(mut self, options: &Object) -> Completion<Self> {
        let get = |name: &str| -> Completion<Option<Value>> {
            let key = PropertyKey::from(name);
            if options.get_own_property(&key)?.is_some() {
                Ok(Some(get_v(&options.into(), &key)?))
            } else {
                Ok(None)
            }
        };
        let limit = |value: &Value| -> Completion<usize> {
            Ok(match value {
                Value::Null | Value::Undefined => usize::MAX,
                value => crate::number_to_index(crate::to_number(value)?),
            })
        };
        #[expect(clippy::cast_possible_truncation, reason = "it saturates")]
        if let Some(depth) = get("depth")? {
            self.depth = match depth {
                Value::Null | Value::Undefined => None,
                depth => Some(crate::to_number(&depth)?)
                    .filter(|depth| depth.is_finite())
                    .map(|depth| depth as i32),
            };
        }
        if let Some(length) = get("breakLength")? {
            self.break_length = limit(&length)?;
        }
        if let Some(length) = get("maxArrayLength")? {
            self.max_array_length = limit(&length)?;
        }
        if let Some(length) = get("maxStringLength")? {
            self.max_string_length = limit(&length)?;
        }
        if let Some(compact) = get("compact")? {
            self.compact = match compact {
                Value::Boolean(Boolean::True) => Compact::Lines,
                Value::Number(levels) => Compact::Levels(crate::number_to_index(levels.get())),
                _ => Compact::Levels(0),
            };
        }
        for (name, flag) in [
            ("showHidden", &mut self.show_hidden),
            ("showProxy", &mut self.show_proxy),
            ("colors", &mut self.colors),
            ("customInspect", &mut self.custom_inspect),
            ("numericSeparator", &mut self.numeric_separator),
        ] {
            if let Some(value) = get(name)? {
                *flag = crate::to_boolean(&value);
            }
        }
        if let Some(sorted) = get("sorted")? {
            self.sorted = if sorted.as_callable().is_some() {
                Sorted::By(sorted)
            } else if crate::to_boolean(&sorted) {
                Sorted::Yes
            } else {
                Sorted::No
            };
        }
        if let Some(getters) = get("getters")? {
            self.getters = match getters {
                Value::Boolean(Boolean::True) => Getters::All,
                Value::String(kind) if kind.to_string() == "get" => Getters::WithoutSetter,
                Value::String(kind) if kind.to_string() == "set" => Getters::WithSetter,
                _ => Getters::None,
            };
        }
        Ok(self)
    }

    /// `getUserOptions`: what a program's own inspecting method is given.
    fn to_object(&self) -> Object {
        let options = Object::new();
        let set = |name: &str, value: Value| {
            options.define(name, value, Attributes::ALL);
        };
        let limit = |limit: usize| match limit {
            usize::MAX => f64::INFINITY,
            limit => crate::value::length_to_number(limit),
        };
        let stylize = if self.colors {
            crate::function::builtin("stylize", 2, |call| {
                let text = crate::to_string(&call.argument(0))?.to_string();
                Ok(match call.argument(1) {
                    Value::String(name) if let Some(style) = Style::named(&name.to_string()) => {
                        style.apply(&text).into()
                    }
                    _ => text.into(),
                })
            })
        } else {
            crate::function::builtin("stylize", 2, |call| {
                Ok(crate::to_string(&call.argument(0))?.into())
            })
        };
        set("stylize", stylize.into());
        set("showHidden", self.show_hidden.into());
        set("depth", self.depth.map_or(f64::INFINITY, f64::from).into());
        set("colors", self.colors.into());
        set("customInspect", self.custom_inspect.into());
        set("showProxy", self.show_proxy.into());
        set("maxArrayLength", limit(self.max_array_length).into());
        set("maxStringLength", limit(self.max_string_length).into());
        set("breakLength", limit(self.break_length).into());
        set(
            "compact",
            match self.compact {
                Compact::Lines => true.into(),
                Compact::Levels(0) => false.into(),
                Compact::Levels(levels) => limit(levels).into(),
            },
        );
        set(
            "sorted",
            match &self.sorted {
                Sorted::No => false.into(),
                Sorted::Yes => true.into(),
                Sorted::By(comparator) => comparator.clone(),
            },
        );
        set(
            "getters",
            match self.getters {
                Getters::None => false.into(),
                Getters::All => true.into(),
                Getters::WithoutSetter => "get".into(),
                Getters::WithSetter => "set".into(),
            },
        );
        set("numericSeparator", self.numeric_separator.into());
        // What the program gave besides, as it gave it.
        if let Some(user) = &self.user {
            for key in enumerable_keys(user, true) {
                let is_known = matches!(options.get_own_property(&key), Ok(Some(_)));
                if !is_known && let Ok(value) = get_v(&user.into(), &key) {
                    options.define(key, value, Attributes::ALL);
                }
            }
        }
        options
    }
}

/// `inspect.styles`, with the colours of `inspect.colors`.
#[derive(Debug, Clone, Copy)]
enum Style {
    Special,
    Number,
    Undefined,
    Null,
    String,
    Date,
    RegExp,
    Module,
}

impl Style {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "special" => Self::Special,
            "number" | "bigint" | "boolean" => Self::Number,
            "undefined" => Self::Undefined,
            "null" => Self::Null,
            "string" | "symbol" => Self::String,
            "date" => Self::Date,
            "regexp" => Self::RegExp,
            "module" => Self::Module,
            _ => return None,
        })
    }

    fn apply(self, text: &str) -> String {
        let (start, end) = match self {
            Self::Special => (36, 39),
            Self::Number => (33, 39),
            Self::Undefined => (90, 39),
            Self::Null => (1, 22),
            Self::String => (32, 39),
            Self::Date => (35, 39),
            Self::RegExp => (31, 39),
            Self::Module => (4, 24),
        };
        format!("\u{1b}[{start}m{text}\u{1b}[{end}m")
    }
}

/// A text without the codes that colour it.
fn without_colors(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("\u{1b}[") {
        let code = &rest[start + 2..];
        let end = code.find(|c: char| !c.is_ascii_digit() && c != ';');
        result += &rest[..start];
        let Some(end) = end else { return result };
        if !code[end..].starts_with('m') {
            result += &rest[start..start + 2 + end];
        }
        rest = code[end..].strip_prefix('m').unwrap_or(&code[end..]);
    }
    result + rest
}

/// `addNumericSeparator` for the digits before the point, and `addNumericSeparatorEnd`.
fn separate_digits(number: &str) -> String {
    if number.contains(['e', 'N', 'I']) {
        return number.into();
    }
    let (sign, digits) = number
        .strip_prefix('-')
        .map_or(("", number), |digits| ("-", digits));
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let mut result = String::from(sign);
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            result.push('_');
        }
        result.push(digit);
    }
    for (index, digit) in fraction.chars().enumerate() {
        result.push_str(match index {
            0 => ".",
            index if index.is_multiple_of(3) => "_",
            _ => "",
        });
        result.push(digit);
    }
    result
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
    Ok(inspect_with(value, Options::from_object(options)?))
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

/// What kind of object a value is by its internal slots, which a prototype can't fake.
pub fn object_kind(value: &Value) -> Option<&'static str> {
    let Value::Object(object) = value else {
        return None;
    };
    Some(match object.slots() {
        Slots::Arguments(_) => "Arguments",
        Slots::Array(_) => "Array",
        Slots::ArrayBuffer(buffer) if buffer.is_shared() => "SharedArrayBuffer",
        Slots::ArrayBuffer(_) => "ArrayBuffer",
        Slots::AsyncGenerator(_) | Slots::Generator(_) => "Generator",
        Slots::BigInt(_) => "BigInt",
        Slots::Boolean(_) => "Boolean",
        Slots::DataView(_) => "DataView",
        Slots::Date(_) => "Date",
        _ if object.is_error() => "Error",
        Slots::Function(function) => match function.kind() {
            Some(FunctionKind::Async) => "AsyncFunction",
            Some(FunctionKind::Generator) => "GeneratorFunction",
            Some(FunctionKind::AsyncGenerator) => "AsyncGeneratorFunction",
            _ => "Function",
        },
        Slots::Iterator(iterator) => match iterator.preview() {
            Some(("Map", ..)) => "Map Iterator",
            Some(("Set", ..)) => "Set Iterator",
            _ => "Object",
        },
        Slots::Map(_) => "Map",
        Slots::Namespace(_) => "Module",
        Slots::Number(_) => "Number",
        Slots::Promise(_) => "Promise",
        Slots::Proxy(_) => "Proxy",
        Slots::RegExp(..) => "RegExp",
        Slots::Set(_) => "Set",
        Slots::String(_) => "String",
        Slots::Symbol(_) => "Symbol",
        Slots::TypedArray(array) => array.element.name(),
        Slots::WeakMap(_) => "WeakMap",
        Slots::WeakSet(_) => "WeakSet",
        _ => "Object",
    })
}

/// Whether an object is the prototype of something the language or its environment defines.
fn is_builtin_prototype(prototype: &Object) -> bool {
    let Ok(Some(Property {
        value: PropertyValue::Data(Value::Object(constructor)),
        ..
    })) = prototype.get_own_property(&key!("constructor"))
    else {
        return false;
    };
    let name = crate::function::function_name(&constructor);
    constructor.is_callable()
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && matches!(
            intrinsics()
                .host_global()
                .get_own_property(&name.as_str().into()),
            Ok(Some(_))
        )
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
pub fn string_width(text: &str) -> usize {
    if text.bytes().all(|byte| matches!(byte, 0x20..0x7f)) {
        return text.len();
    }
    // The codes of colours take none.
    if let Some((before, rest)) = text.split_once("\x1b[") {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == ';');
        return string_width(before) + string_width(rest.strip_prefix('m').unwrap_or(rest));
    }
    text.chars()
        .map(|c| match u32::from(c) {
            0..0x20
            | 0x7f..0xa0
            | 0x300..0x370
            | 0x200b..=0x200f
            | 0x20d0..0x2100
            | 0xfe00..0xfe10
            | 0xfe20..0xfe30 => 0,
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
            Err(lone) => text += &format!("\\u{:x}", lone.unpaired_surrogate()),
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
    fn stylize(&self, text: impl Into<String>, style: Style) -> String {
        let text = text.into();
        if self.options.colors {
            style.apply(&text)
        } else {
            text
        }
    }

    fn is_too_deep(&self, level: usize) -> bool {
        self.options
            .depth
            .is_some_and(|depth| i32::try_from(level).is_ok_and(|level| level > depth))
    }

    fn primitive(&self, value: &Value) -> String {
        match value {
            Value::String(text) => self.string(text),
            Value::Number(_) | Value::BigInt(_) => {
                self.stylize(plain_number(value, &self.options), Style::Number)
            }
            Value::Symbol(symbol) => self.stylize(symbol.descriptive_string(), Style::String),
            Value::Boolean(value) => self.stylize(value.get().to_string(), Style::Number),
            Value::Null => self.stylize("null", Style::Null),
            _ => self.stylize("undefined", Style::Undefined),
        }
    }

    fn string(&self, text: &JsString) -> String {
        let mut units = text.to_units();
        let mut trailer = String::new();
        let limit = self.options.max_string_length;
        if units.len() > limit {
            let remaining = units.len() - limit;
            let plural = if remaining > 1 { "s" } else { "" };
            trailer = format!("... {remaining} more character{plural}");
            units.truncate(limit);
        }
        if self.options.compact != Compact::Lines
            && units.len() > MIN_LINE_LENGTH
            && units.len() + self.indentation + 4 > self.options.break_length
        {
            let lines: Vec<String> = units
                .split_inclusive(|&unit| unit == 10)
                .map(|line| self.stylize(quote(line), Style::String))
                .collect();
            let separator = format!(" +\n{}", " ".repeat(self.indentation + 2));
            return lines.join(&separator) + &trailer;
        }
        self.stylize(quote(&units), Style::String) + &trailer
    }

    /// `formatValue`.
    fn value(&mut self, value: &Value, level: usize) -> String {
        let Value::Object(object) = value else {
            return self.primitive(value);
        };
        let mut object = object.clone();
        while let Slots::Proxy(proxy) = object.slots() {
            let Some(target) = proxy.target() else {
                return self.stylize("<Revoked Proxy>", Style::Special);
            };
            if self.options.show_proxy {
                let handler = proxy.handler();
                return self.proxy(&target, handler.as_ref(), level);
            }
            object = target;
        }
        if self.options.custom_inspect
            && let Some(text) = self.custom(&object, value, level)
        {
            return text;
        }
        if self.seen.contains(&object) {
            let index = self.circular.iter().position(|own| *own == object);
            let index = index.unwrap_or_else(|| {
                self.circular.push(object);
                self.circular.len() - 1
            });
            return self.stylize(format!("[Circular *{}]", index + 1), Style::Special);
        }
        self.raw(&object, level)
    }

    /// `formatProxy`.
    fn proxy(&mut self, target: &Object, handler: Option<&Object>, level: usize) -> String {
        if self.is_too_deep(level) {
            return self.stylize("Proxy [Array]", Style::Special);
        }
        let level = level + 1;
        let output = self.indented(|own| {
            let handler = handler.map_or(Value::Null, Value::from);
            vec![own.value(&target.into(), level), own.value(&handler, level)]
        });
        let parts = Parts {
            base: String::new(),
            open: "Proxy [".into(),
            close: "]",
            is_array: true,
            keys: Vec::new(),
        };
        self.single_string(output, &parts, level, None)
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
        let options = self.options.to_object();
        let own = INSPECT.with(|inspect| inspect.borrow().clone());
        let inspector = own.unwrap_or_else(|| {
            crate::function::builtin("inspect", 2, |call| {
                let options = Options::from_object(call.borrowed(1))?;
                Ok(inspect_with(call.borrowed(0), options).into())
            })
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
        if self.is_too_deep(level) {
            return Some("Object <Complex prototype>".into());
        }
        Some(if let Some(name) = self.constructor(&first, level + 1) {
            format!("Object <{name}>")
        } else {
            let mut options = self.options.clone();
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

    /// `addPrototypeProperties`: what `showHidden` shows of up to three prototypes that aren't the
    /// language's own.
    fn inherited(&mut self, object: &Object, level: usize) -> Vec<String> {
        let mut output = Vec::new();
        let mut shown = object.own_property_keys().unwrap_or_default();
        shown.push(key!("constructor"));
        let mut current = object.get_prototype_of().ok().flatten();
        self.seen.push(object.clone());
        for _ in 0..3 {
            let Some(prototype) = current.filter(|prototype| !is_builtin_prototype(prototype))
            else {
                break;
            };
            let keys = prototype.own_property_keys().unwrap_or_default();
            for key in keys {
                if shown.contains(&key) {
                    continue;
                }
                if let Ok(Some(property)) = prototype.get_own_property(&key)
                    && !matches!(&property.value, PropertyValue::Data(value) if value.as_callable().is_some())
                {
                    let text = self.property(object, &key, &property, level);
                    output.push(if self.options.colors {
                        format!("\u{1b}[2m{text}\u{1b}[22m")
                    } else {
                        text
                    });
                }
                shown.push(key);
            }
            current = prototype.get_prototype_of().ok().flatten();
        }
        self.seen.pop();
        output
    }

    /// `formatRaw`.
    fn raw(&mut self, object: &Object, level: usize) -> String {
        let constructor = self.constructor(object, level);
        let constructor = constructor.as_deref();
        let tag = Self::tag(object);
        let is_deep = self.is_too_deep(level);
        let inherited = if self.options.show_hidden && !is_deep {
            self.inherited(object, level)
        } else {
            Vec::new()
        };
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
                if length == 0 && parts.keys.is_empty() && inherited.is_empty() {
                    return format!("{}]", parts.open);
                }
            }
            Slots::TypedArray(array) => {
                let length = array.length().unwrap_or(0);
                parts.keys = self.keys(object, false);
                parts.is_array = true;
                parts.close = "]";
                parts.open = format!("{}[", sized(array.element.name(), length));
                if length == 0 && parts.keys.is_empty() && inherited.is_empty() {
                    return format!("{}]", parts.open);
                }
            }
            slots => {
                parts.keys = self.keys(object, true);
                let is_empty = parts.keys.is_empty() && inherited.is_empty();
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
                            return self.stylize(parts.base, Style::Special);
                        }
                    }
                    Slots::Arguments(_) => {
                        parts.open = "[Arguments] {".into();
                        if is_empty {
                            return "[Arguments] {}".into();
                        }
                    }
                    Slots::Date(_) | Slots::RegExp(..) => {
                        let (name, text) = match slots {
                            Slots::Date(time) => (
                                "Date",
                                crate::builtins::date::iso_string(time.get())
                                    .map_or_else(|| "Invalid Date".into(), |it| it.to_string()),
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
                            let style = match slots {
                                Slots::Date(_) => Style::Date,
                                _ => Style::RegExp,
                            };
                            return self.stylize(parts.base, style);
                        }
                    }
                    #[cfg(feature = "temporal")]
                    Slots::Temporal(it) => {
                        let (name, text) = it.describe();
                        parts.base = format!("{name} {text}");
                        if is_empty {
                            return self.stylize(parts.base, Style::Date);
                        }
                    }
                    _ if object.is_error() => {
                        parts.base = self.error(object, constructor, &tag, &mut parts.keys);
                        if parts.keys.is_empty() && inherited.is_empty() {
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
                        if parts.keys.is_empty() && inherited.is_empty() {
                            let style = match slots {
                                Slots::String(_) | Slots::Symbol(_) => Style::String,
                                _ => Style::Number,
                            };
                            return self.stylize(parts.base, style);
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
            let name = if constructor.is_some() {
                format!("[{name}]")
            } else {
                name.into()
            };
            return self.stylize(name, Style::Special);
        }
        let level = level + 1;
        self.seen.push(object.clone());
        self.current_depth = level;
        let mut output = self.contents(object, level);
        let keys = std::mem::take(&mut parts.keys);
        let key_count = keys.len();
        for key in keys {
            if let Ok(Some(property)) = object.get_own_property(&key) {
                output.push(self.property(object, &key, &property, level));
            }
        }
        output.extend(inherited);
        if let Some(index) = self.circular.iter().position(|own| own == object) {
            let reference = self.stylize(format!("<ref *{}>", index + 1), Style::Special);
            if self.options.compact == Compact::Lines {
                parts.open = format!("{reference} {}", parts.open);
            } else if parts.base.is_empty() {
                parts.base = reference;
            } else {
                parts.base = format!("{reference} {}", parts.base);
            }
        }
        self.seen.pop();
        let sorted_from = if parts.is_array {
            output.len().saturating_sub(key_count)
        } else {
            0
        };
        self.sort(&mut output[sorted_from..]);
        self.single_string(output, &parts, level, Some(object))
    }

    fn sort(&self, output: &mut [String]) {
        match &self.options.sorted {
            Sorted::No => {}
            Sorted::Yes => output.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16())),
            Sorted::By(comparator) => output.sort_by(|a, b| {
                let arguments = [a.as_str().into(), b.as_str().into()];
                crate::call(comparator, &Value::Undefined, &arguments)
                    .and_then(|order| crate::to_number(&order))
                    .ok()
                    .and_then(|order| order.partial_cmp(&0.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
        }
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
        let shown = match &value {
            Value::Number(_) | Value::BigInt(_) => plain_number(&value, &self.options),
            value => without_colors(&self.primitive(value)),
        };
        base += &format!(": {shown}]");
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
            // The prototype doesn't have it.
            Ok(Value::Undefined)
                if !matches!(object.get_own_property(&key!("stack")), Ok(Some(_)))
                    && let Some(stack) = crate::error::stack_of(object) =>
            {
                stack.to_string()
            }
            _ => {
                let name = name.clone().unwrap_or_else(|| "Error".into());
                match &message {
                    Some(message) if !message.is_empty() => format!("{name}: {message}"),
                    _ => name,
                }
            }
        };
        let show_hidden = self.options.show_hidden;
        keys.retain(|key| {
            let hidden =
                |text: &Option<String>| text.as_ref().is_none_or(|text| stack.contains(text));
            show_hidden
                || !(*key == key!("stack")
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
                if self.options.show_hidden {
                    for name in ["BYTES_PER_ELEMENT", "length", "byteLength", "byteOffset"] {
                        output.push(self.extra(object, name, level));
                    }
                    let name = self.stylize("[buffer]", Style::String);
                    let buffer = get_v(&object.into(), &key!("buffer")).unwrap_or_default();
                    let length = get_v(&buffer, &key!("byteLength")).unwrap_or_default();
                    let length = self.primitive(&length);
                    output.push(format!("{name}: ArrayBuffer {{ [byteLength]: {length} }}"));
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
                State::Pending(_) => self.stylize("<pending>", Style::Special),
                State::Fulfilled(value) => self.indented(|own| own.value(value, level)),
                State::Rejected(reason) => {
                    let rejected = self.stylize("<rejected>", Style::Special);
                    let reason = self.indented(|own| own.value(reason, level));
                    format!("{rejected} {reason}")
                }
            }],
            Slots::WeakSet(_) | Slots::WeakMap(_) => {
                vec![self.stylize("<items unknown>", Style::Special)]
            }
            Slots::WeakRef(target) => {
                let target = target.get();
                vec![self.indented(|own| own.value(&target, level))]
            }
            Slots::ArrayBuffer(buffer) => {
                let Some(length) = buffer.len() else {
                    return vec![
                        self.stylize("(detached)", Style::Special),
                        self.extra(object, "byteLength", level),
                    ];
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
                    format!(
                        "{}: <{bytes}>",
                        self.stylize("[Uint8Contents]", Style::Special)
                    ),
                    self.extra(object, "byteLength", level),
                ]
            }
            Slots::DataView(_) => ["byteLength", "byteOffset", "buffer"]
                .map(|name| self.extra(object, name, level))
                .into(),
            _ => Vec::new(),
        }
    }

    /// `formatExtraProperties`: a getter of the prototype that is worth showing.
    fn extra(&mut self, object: &Object, name: &str, level: usize) -> String {
        let value = get_v(&object.into(), &name.into()).unwrap_or_default();
        let value = self.indented(|own| own.value(&value, level));
        format!(
            "{}: {value}",
            self.stylize(format!("[{name}]"), Style::String)
        )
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
                output.push(self.property_value(object, &property, level));
                index += 1;
            } else {
                let next = next_element(object, index, length);
                output.push(self.stylize(empty_items(next - index), Style::Undefined));
                index = next;
            }
        }
        if index < length {
            output.push(remaining_text(length - index));
        }
        output
    }

    fn property_value(&mut self, object: &Object, property: &Property, level: usize) -> String {
        let (getter, label) = match &property.value {
            PropertyValue::Data(value) => return self.indented(|own| own.value(value, level)),
            PropertyValue::Accessor(Value::Undefined, Value::Undefined) => {
                return self.stylize("undefined", Style::Undefined);
            }
            PropertyValue::Accessor(Value::Undefined, _) => {
                return self.stylize("[Setter]", Style::Special);
            }
            PropertyValue::Accessor(getter, Value::Undefined) => (getter, "Getter"),
            PropertyValue::Accessor(getter, _) => (getter, "Getter/Setter"),
        };
        let is_called = match self.options.getters {
            Getters::None => false,
            Getters::All => true,
            Getters::WithoutSetter => label == "Getter",
            Getters::WithSetter => label != "Getter",
        };
        if !is_called {
            return self.stylize(format!("[{label}]"), Style::Special);
        }
        let shown = match crate::call(getter, &object.into(), &[]) {
            Ok(value @ Value::Object(_)) => {
                let label = self.stylize(format!("[{label}]"), Style::Special);
                let value = self.indented(|own| own.value(&value, level));
                return format!("{label} {value}");
            }
            Ok(value) => self.indented(|own| own.primitive(&value)),
            Err(error) => {
                let message = get_v(error.value(), &key!("message")).unwrap_or_default();
                let message = crate::to_string(&message).map(|text| text.to_string());
                let message = message.unwrap_or_default();
                format!("<Inspection threw ({message})>")
            }
        };
        let open = self.stylize(format!("[{label}:"), Style::Special);
        format!("{open} {shown}{}", self.stylize("]", Style::Special))
    }

    /// `formatProperty`.
    fn property(
        &mut self,
        object: &Object,
        key: &PropertyKey,
        property: &Property,
        level: usize,
    ) -> String {
        // In the most compact form a long value starts on a line of its own.
        let is_compact = self.options.compact == Compact::Lines
            && !matches!(object.slots(), Slots::Array(_) | Slots::TypedArray(_))
            && matches!(property.value, PropertyValue::Data(_));
        self.indentation += usize::from(is_compact);
        let mut value = self.property_value(object, property, level);
        self.indentation -= usize::from(is_compact);
        if is_compact && self.options.break_length < string_width(&without_colors(&value)) {
            value = format!("\n{}{value}", " ".repeat(self.indentation + 3));
        } else {
            value.insert(0, ' ');
        }
        let name = match key {
            PropertyKey::Symbol(symbol) => {
                let text = JsString::from(symbol.descriptive_string());
                let text = escape(&text.to_units(), true);
                format!("[{}]", self.stylize(text, Style::String))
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
                    self.stylize(quote(&text.to_units()), Style::String)
                }
            }
        };
        format!("{name}:{value}")
    }

    /// `reduceToSingleString`.
    fn single_string(
        &self,
        output: Vec<String>,
        parts: &Parts,
        level: usize,
        value: Option<&Object>,
    ) -> String {
        let Compact::Levels(levels) = self.options.compact else {
            return self.compact_string(&output, parts);
        };
        let entries = output.len();
        let output = if levels > 0 && parts.is_array && entries > 6 {
            self.group(output, value, levels)
        } else {
            output
        };
        let base = if parts.base.is_empty() {
            String::new()
        } else {
            format!("{} ", parts.base)
        };
        if self.current_depth - level < levels && entries == output.len() {
            let start =
                output.len() + self.indentation + length(&parts.open) + length(&parts.base) + 10;
            if self.is_below_break_length(&output, start, &parts.base)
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

    fn is_below_break_length(&self, output: &[String], start: usize, base: &str) -> bool {
        let shown_length = |entry: &String| {
            if self.options.colors {
                length(&without_colors(entry))
            } else {
                length(entry)
            }
        };
        let limit = self.options.break_length;
        let start = start + output.len();
        start + output.len() <= limit
            && start + output.iter().map(shown_length).sum::<usize>() <= limit
            && !base.contains('\n')
    }

    /// The end of `reduceToSingleString`, for `compact: true`.
    fn compact_string(&self, output: &[String], parts: &Parts) -> String {
        let (open, close) = (&parts.open, parts.close);
        let base = match parts.base.as_str() {
            "" => String::new(),
            base => format!(" {base}"),
        };
        if self.is_below_break_length(output, 0, &parts.base) {
            return format!("{open}{base} {} {close}", output.join(", "));
        }
        let line = format!("\n{}  ", " ".repeat(self.indentation));
        let start = if base.is_empty() && open.len() == 1 {
            " "
        } else {
            &line
        };
        let entries = output.join(&format!(",{line}"));
        format!("{open}{base}{start}{entries} {close}")
    }

    /// `groupArrayElements`: arranges short entries in columns.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "small numbers"
    )]
    fn group(&self, mut output: Vec<String>, value: Option<&Object>, levels: usize) -> Vec<String> {
        let extra = (output.len() > self.options.max_array_length)
            .then(|| output.pop())
            .flatten();
        let total_entries = output.len() + usize::from(extra.is_some());
        let widths: Vec<usize> = output
            .iter()
            .map(|entry| {
                if self.options.colors {
                    string_width(&without_colors(entry))
                } else {
                    string_width(entry)
                }
            })
            .collect();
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
            .min(levels.saturating_mul(4))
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
    format_with(&Options::default(), arguments)
}

/// `util.formatWithOptions`.
pub fn format_with_options(options: &Value, arguments: &[Value]) -> Completion<String> {
    format_with(&Options::from_object(options)?, arguments)
}

/// A number or bigint without its colour.
fn plain_number(value: &Value, options: &Options) -> String {
    let text = match value {
        Value::Number(number) => format_number(number.get()),
        Value::BigInt(value) => value.to_string(),
        _ => return String::new(),
    };
    let text = if options.numeric_separator {
        separate_digits(&text)
    } else {
        text
    };
    match value {
        Value::BigInt(_) => text + "n",
        _ => text,
    }
}

pub(crate) fn format_with(options: &Options, arguments: &[Value]) -> Completion<String> {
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
                's' => format_string(argument, options)?,
                'd' => format_as_number(argument, options, crate::to_number)?,
                'i' => {
                    format_as_number(argument, options, |value| parse_number("parseInt", value))?
                }
                'f' => {
                    format_as_number(argument, options, |value| parse_number("parseFloat", value))?
                }
                'j' => format_json(argument)?,
                'O' => inspect_with(argument, options.clone()),
                'o' => inspect_with(
                    argument,
                    Options {
                        depth: Some(4),
                        show_hidden: true,
                        show_proxy: true,
                        ..options.clone()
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
            value => inspect_with(value, options.clone()),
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
    options: &Options,
    convert: impl Fn(&Value) -> Completion<f64>,
) -> Completion<String> {
    Ok(match value {
        Value::BigInt(_) => plain_number(value, options),
        Value::Symbol(_) => "NaN".into(),
        value => plain_number(&convert(value)?.into(), options),
    })
}

/// `%j`.
fn format_json(value: &Value) -> Completion<String> {
    match crate::builtins::json_stringify(value) {
        Ok(json) => Ok(crate::to_string(&json)?.to_string()),
        Err(error) => match get_v(error.value(), &key!("message")) {
            Ok(Value::String(message))
                if message
                    .to_string()
                    .starts_with("Converting circular structure to JSON") =>
            {
                Ok("[Circular]".into())
            }
            _ => Err(error),
        },
    }
}

/// `%s`.
fn format_string(value: &Value, options: &Options) -> Completion<String> {
    Ok(match value {
        Value::Number(_) | Value::BigInt(_) => plain_number(value, options),
        Value::Symbol(symbol) => symbol.descriptive_string(),
        Value::Object(object) if !object.is_callable() && has_builtin_to_string(object) => {
            inspect_with(
                value,
                Options {
                    depth: Some(0),
                    compact: Compact::Levels(3),
                    colors: false,
                    ..options.clone()
                },
            )
        }
        value => crate::to_string(value)?.to_string(),
    })
}

fn has_builtin_to_string(object: &Object) -> bool {
    let method = get_v_at(&object.into(), site!("toString")).unwrap_or_default();
    match method.as_callable().map(Object::slots) {
        Some(Slots::Function(function)) => function.kind().is_none() && !object.is_error(),
        _ => true,
    }
}

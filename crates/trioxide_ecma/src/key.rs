//! Property keys (ECMA-262 §6.1.7) and the properties objects keep under them.

use std::{
    cell::RefCell,
    hash::{Hash, Hasher},
    rc::Rc,
};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    JsString, Symbol, Value,
    trace::{Trace, Tracer},
};

/// A property key: a String or a Symbol. Array indices are kept as integers, and other strings
/// are interned, so comparing keys never compares text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PropertyKey {
    /// A String that is an array index: an integer below 2^32 - 1.
    Index(u32),
    /// Any other String.
    String(Atom),
    /// A Symbol.
    Symbol(Symbol),
}

/// An interned string.
#[derive(Debug, Clone)]
pub struct Atom(Rc<JsString>);

impl PartialEq for Atom {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Atom {}

impl Hash for Atom {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(Rc::as_ptr(&self.0).addr());
    }
}

impl Hash for Symbol {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.address());
    }
}

/// The interner's table, by content.
struct ByContent(Rc<JsString>);

impl PartialEq for ByContent {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for ByContent {}

impl Hash for ByContent {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl std::borrow::Borrow<JsString> for ByContent {
    fn borrow(&self) -> &JsString {
        &self.0
    }
}

#[derive(Default)]
struct Interner {
    atoms: FxHashSet<ByContent>,
    /// Unused atoms are dropped when the table grows to this.
    sweep_at: usize,
}

thread_local!(static INTERNER: RefCell<Interner> = RefCell::default());

fn intern(text: &JsString) -> Atom {
    INTERNER.with_borrow_mut(|interner| {
        if let Some(atom) = interner.atoms.get(text) {
            return Atom(Rc::clone(&atom.0));
        }
        if interner.atoms.len() >= interner.sweep_at.max(1024) {
            interner.atoms.retain(|atom| Rc::strong_count(&atom.0) > 1);
            interner.sweep_at = interner.atoms.len() * 2;
        }
        let atom = Rc::new(text.clone());
        interner.atoms.insert(ByContent(Rc::clone(&atom)));
        Atom(atom)
    })
}

/// The array index `text` is the canonical form of.
fn array_index(text: &JsString) -> Option<u32> {
    if !(1..=10).contains(&text.len()) {
        return None;
    }
    let first = text.code_unit_at(0)?;
    if !(0x30..=0x39).contains(&first) || first == 0x30 && text.len() > 1 {
        return None;
    }
    let digits = text.as_ascii()?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|&index| index != u32::MAX)
}

impl PropertyKey {
    /// The key for an integer index, which may be past the array indices.
    pub fn from_index(index: usize) -> Self {
        match u32::try_from(index) {
            Ok(index) if index != u32::MAX => Self::Index(index),
            _ => Self::String(intern(&index.to_string().into())),
        }
    }

    /// The key as a language value.
    pub fn to_value(&self) -> Value {
        match self {
            Self::Symbol(symbol) => Value::Symbol(symbol.clone()),
            _ => Value::String(self.to_js_string()),
        }
    }

    /// The key's text; for a Symbol, its descriptive string.
    pub fn to_js_string(&self) -> JsString {
        match self {
            Self::Index(index) => index.to_string().into(),
            Self::String(atom) => (*atom.0).clone(),
            Self::Symbol(symbol) => symbol.descriptive_string().into(),
        }
    }

    /// `SetFunctionName`'s name with a prefix: `get x`.
    #[must_use]
    pub fn prefixed(&self, prefix: &str) -> Self {
        let name = match self {
            Self::Symbol(symbol) => symbol
                .description()
                .map_or_else(String::new, |text| format!("[{text}]")),
            key => key.to_js_string().to_string(),
        };
        Self::from(&*format!("{prefix} {name}"))
    }

    /// Whether the key is a Symbol.
    pub fn is_symbol(&self) -> bool {
        matches!(self, Self::Symbol(_))
    }
}

impl From<&JsString> for PropertyKey {
    fn from(text: &JsString) -> Self {
        array_index(text).map_or_else(|| Self::String(intern(text)), Self::Index)
    }
}

impl From<&str> for PropertyKey {
    fn from(text: &str) -> Self {
        Self::from(&JsString::from(text))
    }
}

impl From<Symbol> for PropertyKey {
    fn from(symbol: Symbol) -> Self {
        Self::Symbol(symbol)
    }
}

impl From<&PropertyKey> for PropertyKey {
    fn from(key: &PropertyKey) -> Self {
        key.clone()
    }
}

/// The [`PropertyKey`](crate::PropertyKey) of a string literal, made once per use.
#[macro_export]
macro_rules! key {
    ($text:literal) => {{
        ::std::thread_local!(static KEY: $crate::PropertyKey = $crate::PropertyKey::from($text));
        KEY.with(::std::clone::Clone::clone)
    }};
}

/// The String value of a literal, made once per use.
#[macro_export]
macro_rules! string {
    ($text:literal) => {{
        ::std::thread_local!(static STRING: $crate::JsString = $crate::JsString::from($text));
        $crate::Value::String(STRING.with(::std::clone::Clone::clone))
    }};
}

/// The `BigInt` of a literal, given its decimal digits.
#[macro_export]
macro_rules! bigint {
    ($digits:literal) => {{
        ::std::thread_local!(static BIGINT: $crate::Value = $crate::bigint_literal($digits));
        BIGINT.with(::std::clone::Clone::clone)
    }};
}

/// A built-in function written in Rust, made once per use.
#[macro_export]
macro_rules! native {
    ($name:literal, $code:path) => {{
        ::std::thread_local!(
            static FUNCTION: $crate::Value = $crate::native_function($name, $code)
        );
        FUNCTION.with(::std::clone::Clone::clone)
    }};
}

/// `GetTemplateObject`: the strings of a tagged template, made once per use.
#[macro_export]
macro_rules! template_object {
    ($($part:tt)*) => {{
        ::std::thread_local!(
            static TEMPLATE: $crate::Value = $crate::template_object(&[$($part)*])
        );
        TEMPLATE.with(::std::clone::Clone::clone)
    }};
}

/// The attributes `{ [[Writable]], [[Enumerable]], [[Configurable]] }` of a property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attributes {
    /// `[[Writable]]`; false for accessor properties.
    pub writable: bool,
    /// `[[Enumerable]]`.
    pub enumerable: bool,
    /// `[[Configurable]]`.
    pub configurable: bool,
}

impl Attributes {
    /// All true: what assignment and literals create.
    pub const ALL: Self = Self {
        writable: true,
        enumerable: true,
        configurable: true,
    };
    /// Writable and configurable: what built-in methods have.
    pub const HIDDEN: Self = Self {
        enumerable: false,
        ..Self::ALL
    };
    /// Configurable only.
    pub const CONFIGURABLE: Self = Self {
        writable: false,
        ..Self::HIDDEN
    };
    /// All false.
    pub const NONE: Self = Self {
        writable: false,
        enumerable: false,
        configurable: false,
    };
}

/// An own property: a Property Descriptor with every field.
#[derive(Debug, Clone)]
pub struct Property {
    /// Its value or accessors.
    pub value: PropertyValue,
    /// Its attributes.
    pub attributes: Attributes,
}

/// What a property holds.
#[derive(Debug, Clone)]
pub enum PropertyValue {
    /// A data property's `[[Value]]`.
    Data(Value),
    /// An accessor property's `[[Get]]` and `[[Set]]`: each a function or `undefined`.
    Accessor(Value, Value),
}

impl Property {
    /// A data property.
    pub fn data(value: Value, attributes: Attributes) -> Self {
        Self {
            value: PropertyValue::Data(value),
            attributes,
        }
    }
}

/// An object's own properties in creation order.
#[derive(Debug, Default)]
pub(crate) struct PropertyMap {
    entries: Vec<(PropertyKey, Property)>,
    /// Positions in `entries`, once there are too many to search.
    index: Option<FxHashMap<PropertyKey, usize>>,
}

const MAX_SEARCH: usize = 8;

impl Trace for PropertyMap {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        for (_, property) in &self.entries {
            property.trace(tracer);
        }
    }
}

impl PropertyMap {
    fn position(&self, key: &PropertyKey) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(key).copied(),
            None => self.entries.iter().position(|(own, _)| own == key),
        }
    }

    pub(crate) fn contains(&self, key: &PropertyKey) -> bool {
        self.position(key).is_some()
    }

    pub(crate) fn get(&self, key: &PropertyKey) -> Option<&Property> {
        self.position(key).map(|i| &self.entries[i].1)
    }

    pub(crate) fn get_mut(&mut self, key: &PropertyKey) -> Option<&mut Property> {
        self.position(key).map(|i| &mut self.entries[i].1)
    }

    pub(crate) fn insert(&mut self, key: PropertyKey, property: Property) {
        if let Some(own) = self.get_mut(&key) {
            *own = property;
            return;
        }
        if let Some(index) = &mut self.index {
            index.insert(key.clone(), self.entries.len());
        }
        self.entries.push((key, property));
        if self.index.is_none() && self.entries.len() > MAX_SEARCH {
            self.reindex();
        }
    }

    fn reindex(&mut self) {
        self.index = Some(
            self.entries
                .iter()
                .enumerate()
                .map(|(i, (key, _))| (key.clone(), i))
                .collect(),
        );
    }

    pub(crate) fn remove(&mut self, key: &PropertyKey) {
        let Some(position) = self.position(key) else {
            return;
        };
        self.entries.remove(position);
        if let Some(index) = &mut self.index {
            index.remove(key);
            if position < self.entries.len() {
                for at in index.values_mut().filter(|at| **at > position) {
                    *at -= 1;
                }
            }
        }
    }

    /// `OrdinaryOwnPropertyKeys`: array indices ascending, then strings and then symbols in
    /// creation order.
    pub(crate) fn keys(&self) -> Vec<PropertyKey> {
        let mut keys: Vec<PropertyKey> = self.entries.iter().map(|(key, _)| key.clone()).collect();
        // Stable, so creation order stays where the ranks are equal.
        keys.sort_by_key(|key| match key {
            PropertyKey::Index(index) => (0, *index),
            PropertyKey::String(_) => (1, 0),
            PropertyKey::Symbol(_) => (2, 0),
        });
        keys
    }
}

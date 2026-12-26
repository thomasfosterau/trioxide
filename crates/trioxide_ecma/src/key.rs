//! Property keys (ECMA-262 §6.1.7) and the properties objects keep under them.

use std::{
    cell::RefCell,
    hash::{Hash, Hasher},
    mem::ManuallyDrop,
    ptr,
};

use rustc_hash::FxHashSet;

use crate::{JsString, Symbol, Value};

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

/// An interned string: the only one with its code units that is marked as such.
#[derive(Debug, Clone)]
pub struct Atom(JsString);

impl PartialEq for Atom {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0.is_same(&other.0)
    }
}

impl Eq for Atom {}

impl Hash for Atom {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.0.address());
    }
}

impl Hash for Symbol {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.address());
    }
}

/// The interner's table, by content.
struct ByContent(JsString);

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

/// How many atoms that were used lately can be found without searching the table.
const RECENT: usize = 256;

/// Longer ones aren't kept for that, as they would stay in memory.
const MAX_RECENT: usize = 64;

#[derive(Default)]
struct Interner {
    /// Atoms that were used lately, each at the place that its hash gives.
    recent: Vec<Option<Atom>>,
    atoms: FxHashSet<ByContent>,
    /// Unused atoms are dropped when the table grows to this.
    sweep_at: usize,
}

thread_local!(static INTERNER: RefCell<Interner> = RefCell::default());

/// The place of a text in [`Interner::recent`].
#[inline]
fn place(text: &JsString) -> usize {
    text.content_hash() as usize % RECENT
}

/// The atom with the text, if it was used lately.
#[inline]
fn recent(text: &JsString) -> Option<Atom> {
    let place = place(text);
    INTERNER.with_borrow(|interner| {
        let atom = interner.recent.get(place)?.as_ref();
        atom.filter(|atom| atom.0 == *text).cloned()
    })
}

/// The atom with the text, which [`recent`] finds from now on.
fn intern(text: &JsString) -> Atom {
    let atom = find_or_add(text);
    if text.len() <= MAX_RECENT {
        INTERNER.with_borrow_mut(|interner| {
            interner.recent.resize(RECENT, None);
            interner.recent[place(text)] = Some(atom.clone());
        });
    }
    atom
}

fn find_or_add(text: &JsString) -> Atom {
    INTERNER.with_borrow_mut(|interner| {
        if let Some(atom) = interner.atoms.get(text) {
            return Atom(atom.0.clone());
        }
        if interner.atoms.len() >= interner.sweep_at.max(1024) {
            interner.recent.clear();
            interner.atoms.retain(|atom| !atom.0.is_unique());
            interner.sweep_at = interner.atoms.len() * 2;
        }
        let atom = text.to_interned();
        interner.atoms.insert(ByContent(atom.clone()));
        Atom(atom)
    })
}

/// The array index `text` is the canonical form of.
pub(crate) fn array_index(text: &JsString) -> Option<u32> {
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
    /// Lends the key of a String. That of an interned one is made without counting.
    #[inline]
    pub(crate) fn lend<T>(text: &JsString, read: impl FnOnce(&Self) -> T) -> T {
        if !text.is_interned() {
            return read(&Self::from(text));
        }
        // SAFETY: the copy is never dropped, and `text` outlives it.
        let atom = Atom(unsafe { ptr::read(text) });
        read(&ManuallyDrop::new(Self::String(atom)))
    }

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

    /// [`to_value`](Self::to_value) of a key that nothing else needs.
    pub(crate) fn into_value(self) -> Value {
        match self {
            Self::String(atom) => Value::String(atom.0),
            key => key.to_value(),
        }
    }

    /// Whether it is `"length"`.
    #[inline]
    pub(crate) fn is_length(&self) -> bool {
        thread_local!(static LENGTH: PropertyKey = PropertyKey::from("length"));
        matches!(self, Self::String(_)) && LENGTH.with(|length| self == length)
    }

    /// The key's text; for a Symbol, its descriptive string.
    pub fn to_js_string(&self) -> JsString {
        match self {
            Self::Index(index) => index.to_string().into(),
            Self::String(atom) => atom.0.clone(),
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
    #[inline]
    fn from(text: &JsString) -> Self {
        // Array indices never are.
        if text.is_interned() {
            return Self::String(Atom(text.clone()));
        }
        Self::of_other(text)
    }
}

impl PropertyKey {
    /// The key of a String that isn't interned.
    #[inline(never)]
    fn of_other(text: &JsString) -> Self {
        if let Some(atom) = recent(text) {
            return Self::String(atom);
        }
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

/// The String value of a literal.
#[macro_export]
macro_rules! string {
    ($text:literal) => {{ $crate::Value::String($crate::text!($text)) }};
}

/// The `JsString` of a literal.
#[macro_export]
macro_rules! text {
    ($text:literal) => {{
        const IS_ASCII: bool = $text.is_ascii();
        if IS_ASCII {
            static TEXT: $crate::StaticText = $crate::StaticText::new($text);
            $crate::JsString::literal(&TEXT)
        } else {
            ::std::thread_local!(static TEXT: $crate::JsString = $crate::JsString::from($text));
            TEXT.with(::std::clone::Clone::clone)
        }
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    /// Enumerable only, as the constants of the web's interfaces are.
    pub const ENUMERABLE: Self = Self {
        writable: false,
        enumerable: true,
        configurable: false,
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

#[cfg(test)]
mod tests {
    use super::PropertyKey;
    use crate::JsString;

    #[test]
    fn keys_of_the_same_text_are_the_same() {
        let literal = crate::text!("name");
        let made = JsString::from("name".to_owned().as_str());
        let key = PropertyKey::from(&literal);
        assert_eq!(key, PropertyKey::from(&made));
        // The text of a key leads to the key directly.
        assert!(key.to_js_string().is_interned() && !literal.is_interned());
        assert!(PropertyKey::lend(&made, |lent| *lent == key));
        assert!(PropertyKey::lend(&key.to_js_string(), |lent| *lent == key));

        // So many keys that unused ones are dropped, but not this one.
        for index in 0..5000 {
            let _ = PropertyKey::from(format!("key {index}").as_str());
        }
        assert_eq!(key, PropertyKey::from(&made));
        assert_eq!(PropertyKey::from("12"), PropertyKey::Index(12));
        assert_ne!(PropertyKey::from("012"), PropertyKey::Index(12));
    }
}

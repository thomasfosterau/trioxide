//! ECMAScript language values (ECMA-262 §6.1).

use std::{fmt, rc::Rc};

use crate::{BigInt, JsString, Object, name::Name};

/// A language value: one variant per language type.
///
/// What each variant holds is one integer or pointer of 8 bytes. Only so does the compiler treat a
/// value as two registers, its variant and that, rather than as 16 bytes of memory. A `bool` or an
/// `f64` in a variant would undo it, so those are [`Boolean`] and [`Number`].
#[derive(Default)]
pub enum Value {
    /// The Undefined type.
    #[default]
    Undefined,
    /// The Null type.
    Null,
    /// The Boolean type.
    Boolean(Boolean),
    /// The Number type.
    Number(Number),
    /// The String type.
    String(JsString),
    /// The Symbol type.
    Symbol(Symbol),
    /// The `BigInt` type.
    BigInt(BigInt),
    /// The Object type.
    Object(Object),
}

/// A Boolean value as a [`Value`] holds it.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum Boolean {
    /// `false`.
    False,
    /// `true`.
    True,
}

impl Boolean {
    /// The value.
    #[inline]
    #[must_use]
    pub const fn get(self) -> bool {
        matches!(self, Self::True)
    }
}

/// A Number value as a [`Value`] holds it: its bits.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Number(u64);

impl Number {
    /// `value`, as its bits.
    #[inline]
    #[must_use]
    pub const fn new(value: f64) -> Self {
        Self(value.to_bits())
    }

    /// The value.
    #[inline]
    #[must_use]
    pub const fn get(self) -> f64 {
        f64::from_bits(self.0)
    }
}

/// Counts a reference, if the value is one, and copies the value as it is, which is much less code
/// than one way to copy for each variant.
impl Clone for Value {
    #[inline]
    fn clone(&self) -> Self {
        match self {
            Self::Undefined | Self::Null | Self::Boolean(_) | Self::Number(_) => {}
            Self::String(text) => {
                let copy = text.clone();
                if !copy.is_same(text) {
                    // It was only there for a while, so the copy is another string.
                    return Self::String(copy);
                }
                std::mem::forget(copy);
            }
            Self::Symbol(symbol) => std::mem::forget(symbol.clone()),
            Self::BigInt(number) => std::mem::forget(number.clone()),
            Self::Object(object) => std::mem::forget(object.clone()),
        }
        // SAFETY: the copy owns the reference that was counted above and not given back.
        unsafe { std::ptr::read(self) }
    }
}

impl Value {
    /// A Number value.
    #[inline]
    #[must_use]
    pub const fn number(value: f64) -> Self {
        Self::Number(Number::new(value))
    }

    /// A Boolean value.
    #[inline]
    #[must_use]
    pub const fn boolean(value: bool) -> Self {
        Self::Boolean(if value { Boolean::True } else { Boolean::False })
    }

    /// Whether the value is `undefined` or `null`.
    pub fn is_nullish(&self) -> bool {
        matches!(self, Self::Undefined | Self::Null)
    }

    /// Whether the value is `null`.
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Whether the value is `undefined`.
    pub fn is_undefined(&self) -> bool {
        matches!(self, Self::Undefined)
    }

    /// The object, if the value is one.
    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Self::Object(object) => Some(object),
            _ => None,
        }
    }

    /// `IsCallable`: the value, as an object with a `[[Call]]` internal method.
    pub fn as_callable(&self) -> Option<&Object> {
        self.as_object().filter(|object| object.is_callable())
    }

    /// `IsConstructor`: the value, as an object with a `[[Construct]]` internal method.
    pub fn as_constructor(&self) -> Option<&Object> {
        self.as_object().filter(|object| object.is_constructor())
    }
}

/// Debugging output for the runtime's own errors, not what JavaScript prints.
impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undefined => f.write_str("undefined"),
            Self::Null => f.write_str("null"),
            Self::Boolean(value) => fmt::Display::fmt(&value.get(), f),
            Self::Number(value) => fmt::Display::fmt(&value.get(), f),
            Self::String(value) => fmt::Debug::fmt(value, f),
            Self::Symbol(value) => fmt::Debug::fmt(value, f),
            Self::BigInt(value) => fmt::Debug::fmt(value, f),
            Self::Object(_) => f.write_str("[object]"),
        }
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::boolean(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::number(value)
    }
}

impl From<u32> for Value {
    fn from(value: u32) -> Self {
        Self::number(f64::from(value))
    }
}

impl From<i32> for Value {
    fn from(value: i32) -> Self {
        Self::number(f64::from(value))
    }
}

/// A length or an index, all far below 2^53.
impl From<usize> for Value {
    fn from(value: usize) -> Self {
        Self::number(length_to_number(value))
    }
}

/// A length or an index as a Number.
#[expect(clippy::cast_precision_loss, reason = "lengths are at most 2^53 - 1")]
pub(crate) fn length_to_number(length: usize) -> f64 {
    length as f64
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::String(value.into())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::String(value.into())
    }
}

impl From<JsString> for Value {
    fn from(value: JsString) -> Self {
        Self::String(value)
    }
}

impl From<Symbol> for Value {
    fn from(value: Symbol) -> Self {
        Self::Symbol(value)
    }
}

impl From<BigInt> for Value {
    fn from(value: BigInt) -> Self {
        Self::BigInt(value)
    }
}

impl From<Object> for Value {
    fn from(value: Object) -> Self {
        Self::Object(value)
    }
}

impl From<&Object> for Value {
    fn from(value: &Object) -> Self {
        Self::Object(value.clone())
    }
}

/// `undefined` for `None`.
impl<T: Into<Self>> From<Option<T>> for Value {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Undefined, Into::into)
    }
}

/// A Symbol value: equal only to itself.
#[derive(Clone)]
pub struct Symbol(Rc<SymbolData>);

struct SymbolData {
    description: Option<JsString>,
    name: Name,
}

impl Symbol {
    /// A new symbol.
    pub fn new(description: Option<JsString>) -> Self {
        Self(Rc::new(SymbolData {
            description,
            name: Name::default(),
        }))
    }

    /// Its `[[Description]]`.
    pub fn description(&self) -> Option<&JsString> {
        self.0.description.as_ref()
    }

    /// What is known of it as a name of properties.
    #[inline]
    pub(crate) fn name(&self) -> &Name {
        &self.0.name
    }

    /// `SymbolDescriptiveString`.
    pub fn descriptive_string(&self) -> String {
        format!(
            "Symbol({})",
            self.description()
                .map(ToString::to_string)
                .unwrap_or_default()
        )
    }

    pub(crate) fn address(&self) -> usize {
        Rc::as_ptr(&self.0).addr()
    }
}

impl PartialEq for Symbol {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Symbol {}

impl fmt::Debug for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.descriptive_string())
    }
}

/// Declares the well-known symbols, one per thread.
macro_rules! well_known_symbols {
    ($($name:ident = $text:literal,)*) => {
        impl Symbol {
            $(
                #[doc = concat!("The well-known symbol `", $text, "`.")]
                pub fn $name() -> Self {
                    thread_local!(static SYMBOL: Symbol = Symbol::new(Some($text.into())));
                    SYMBOL.with(Clone::clone)
                }
            )*

            /// Every well-known symbol, with its name in `Symbol`.
            pub fn well_known() -> Vec<(&'static str, Self)> {
                vec![$(($text.trim_start_matches("Symbol."), Self::$name())),*]
            }
        }
    };
}

well_known_symbols! {
    async_dispose = "Symbol.asyncDispose",
    async_iterator = "Symbol.asyncIterator",
    dispose = "Symbol.dispose",
    has_instance = "Symbol.hasInstance",
    is_concat_spreadable = "Symbol.isConcatSpreadable",
    iterator = "Symbol.iterator",
    match_ = "Symbol.match",
    match_all = "Symbol.matchAll",
    metadata = "Symbol.metadata",
    replace = "Symbol.replace",
    search = "Symbol.search",
    species = "Symbol.species",
    split = "Symbol.split",
    to_primitive = "Symbol.toPrimitive",
    to_string_tag = "Symbol.toStringTag",
    unscopables = "Symbol.unscopables",
}

/// The value of a BigInt literal's decimal digits.
#[doc(hidden)]
pub fn bigint_literal(digits: &str) -> Value {
    Value::from(
        digits
            .parse::<num_bigint::BigInt>()
            .map(BigInt::from)
            .expect("the compiler writes decimal digits"),
    )
}

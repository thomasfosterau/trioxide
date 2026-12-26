//! Calls of methods that Strings have, and some that arrays have too, on values whose type the
//! compiler doesn't know, such as `text.charCodeAt(index)`.
//!
//! Most such calls get a String and arguments of the usual types. While nothing changed
//! `String.prototype`, these neither look for the method nor call a function object.

use crate::{
    Completion, JsString, Method, Object, Site, Value, array::Elements,
    array::create_array_from_literal, is_strictly_equal, realm::intrinsics, relative_index,
    same_value_zero,
};

/// The function of such a call.
#[derive(Debug)]
pub enum CommonMethod<'v> {
    /// The built-in one of a String.
    Text(BuiltIn<'v, JsString>),
    /// The built-in one of an array.
    Array(BuiltIn<'v, Object>),
    /// Any other function.
    Other(Method<'v>),
}

/// What a built-in method is called on.
#[derive(Debug)]
pub struct BuiltIn<'v, T> {
    of: &'v T,
    /// The same as a value.
    value: &'v Value,
    /// Where the program reads the method.
    site: &'static Site,
}

/// Makes methods of [`CommonMethod`] that call one of a String if the arguments are as here, and
/// that of any other object otherwise.
macro_rules! texts {
    ($($(#[$doc:meta])* $name:ident($text:ident, $($arguments:pat => $result:expr),+))+) => {$(
        $(#[$doc])*
        #[inline]
        pub fn $name(&self, arguments: &[Value], source: &str) -> Completion {
            if let Self::Text(BuiltIn { of: $text, .. }) = self {
                match arguments {
                    $($arguments => return Ok($result.into()),)+
                    _ => {}
                }
            }
            self.call(arguments, source)
        }
    )+};
}

impl<'v> CommonMethod<'v> {
    /// `value.key`, where `site` is the access to a method that Strings have, and arrays don't.
    #[inline]
    pub fn of_text(value: &'v Value, site: &'static Site) -> Completion<Self> {
        if let Value::String(of) = value
            && intrinsics().string_prototype.is_as_set_up()
        {
            return Ok(Self::Text(BuiltIn { of, value, site }));
        }
        Method::member(value, site).map(Self::Other)
    }

    /// The same for one that arrays have.
    #[inline]
    pub fn of_either(value: &'v Value, site: &'static Site) -> Completion<Self> {
        if let Value::Object(of) = value
            && of.as_array().is_some()
            && of.has_only_inherited(&intrinsics().array_prototype)
        {
            return Ok(Self::Array(BuiltIn { of, value, site }));
        }
        Self::of_text(value, site)
    }

    /// Calls the function in the usual way.
    #[inline(never)]
    fn call(&self, arguments: &[Value], source: &str) -> Completion {
        match self {
            Self::Text(BuiltIn { value, site, .. }) | Self::Array(BuiltIn { value, site, .. }) => {
                Method::member(value, site)?.call(arguments, source)
            }
            Self::Other(method) => method.call(arguments, source),
        }
    }

    texts! {
        /// `text.charAt(position)`.
        char_at(text, [Value::Number(at)] => text.char_at(at.get()))
        /// `text.charCodeAt(position)`.
        char_code_at(text, [Value::Number(at)] => text.char_code_at(at.get()))
        /// `text.codePointAt(position)`.
        code_point_at(text, [Value::Number(at)] => text.point_at(at.get()).value())
        /// `text.startsWith(search)`.
        starts_with(text, [Value::String(search)] => text.starts_with(search, None))
        /// `text.endsWith(search)`.
        ends_with(text, [Value::String(search)] => text.ends_with(search, None))
        /// `text.substring(start, end)`.
        substring(
            text,
            [Value::Number(start)] => text.between(Some(start.get()), None),
            [Value::Number(start), Value::Number(end)] => {
                text.between(Some(start.get()), Some(end.get()))
            }
        )
        /// `text.toLowerCase()`.
        to_lower_case(text, [] => text.to_lower_case())
        /// `text.toUpperCase()`.
        to_upper_case(text, [] => text.to_upper_case())
        /// `text.trim()`.
        trim(text, [] => text.trim())
        /// `text.trimStart()`.
        trim_start(text, [] => text.trim_start())
        /// `text.trimEnd()`.
        trim_end(text, [] => text.trim_end())
    }

    /// `value.slice(start, end)`.
    #[inline]
    pub fn slice(&self, arguments: &[Value], source: &str) -> Completion {
        let range = match arguments {
            [] => Some((None, None)),
            [Value::Number(start)] => Some((Some(start.get()), None)),
            [Value::Number(start), Value::Number(end)] => {
                Some((Some(start.get()), Some(end.get())))
            }
            _ => None,
        };
        match (self, range) {
            (Self::Text(BuiltIn { of, .. }), Some((start, end))) => Ok(of.slice(start, end).into()),
            (Self::Array(BuiltIn { of, .. }), Some(_))
                if let Some(part) = sliced(of, arguments)? =>
            {
                Ok(part.into())
            }
            _ => self.call(arguments, source),
        }
    }

    /// `value.indexOf(search, start)`.
    #[inline]
    pub fn index_of(&self, arguments: &[Value], source: &str) -> Completion {
        match (self, arguments) {
            (Self::Text(BuiltIn { of, .. }), [Value::String(search)]) => {
                Ok(of.first_index(search, None).into())
            }
            (Self::Text(BuiltIn { of, .. }), [Value::String(search), Value::Number(start)]) => {
                Ok(of.first_index(search, Some(start.get())).into())
            }
            (Self::Array(BuiltIn { of, .. }), [search])
                if let Some(found) = place_in(of, search) =>
            {
                Ok(found)
            }
            _ => self.call(arguments, source),
        }
    }

    /// `value.includes(search)`.
    #[inline]
    pub fn includes(&self, arguments: &[Value], source: &str) -> Completion {
        match (self, arguments) {
            (Self::Text(BuiltIn { of, .. }), [Value::String(search)]) => {
                Ok(of.includes(search, None).into())
            }
            (Self::Array(BuiltIn { of, .. }), [search]) if let Some(is_in) = is_in(of, search) => {
                Ok(is_in.into())
            }
            _ => self.call(arguments, source),
        }
    }
}

/// A part of an array that has only what all arrays start with, if its elements are side by side.
fn sliced(array: &Object, arguments: &[Value]) -> Completion<Option<Object>> {
    let length = array.as_array().map_or(0, |it| it.length() as usize);
    let bound = |index: usize| arguments.get(index).unwrap_or(&Value::Undefined);
    let start = relative_index(bound(0), length, 0)?;
    let end = relative_index(bound(1), length, length)?.max(start);
    Ok(array.dense_range(start..end).map(create_array_from_literal))
}

/// What `indexOf` returns, if the array's elements are side by side and there are no holes before
/// the one that it finds.
fn place_in(array: &Object, search: &Value) -> Option<Value> {
    let Elements::Dense(elements) = &*array.as_array()?.elements.borrow() else {
        return None;
    };
    for (index, element) in elements.iter().enumerate() {
        if is_strictly_equal(element.as_ref()?, search) {
            return Some(index.into());
        }
    }
    Some((-1).into())
}

/// Whether an array has an element that is `search`, if its elements are side by side and there
/// are no holes before it.
fn is_in(array: &Object, search: &Value) -> Option<bool> {
    let Elements::Dense(elements) = &*array.as_array()?.elements.borrow() else {
        return None;
    };
    for element in elements {
        if same_value_zero(element.as_ref()?, search) {
            return Some(true);
        }
    }
    Some(false)
}

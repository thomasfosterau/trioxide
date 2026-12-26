//! Methods of arrays, maps and sets that call a function which is written in their call:
//! `items.map((item) => …)`.
//!
//! Only the method ever has such a function. If it is the language's own, it calls the function's
//! code without there being an object, with what the function captured still in the caller.

use crate::{
    Binding, Completion, FunctionKind, Method, Object, PropertyKey, Value,
    array::{Array, create_array_from_literal},
    closure::Kept,
    error,
    function::{Call, Code, Depth, Lent, function_for},
    operations::{is_array, length_of_array_like, to_boolean},
    realm::intrinsics,
    site::Site,
};

use super::{Slots, array};

/// A function that needs no object as long as only methods of the language call it.
#[derive(Debug)]
pub struct Visitor<'f> {
    /// Which kind of function it is.
    pub kind: FunctionKind,
    /// The name.
    pub name: &'f PropertyKey,
    /// The `length`.
    pub length: u32,
    /// The bindings it captures.
    pub captures: &'f [Binding],
    /// The variables it captures whose values don't change.
    pub values: &'f [Value],
    /// The same for instances.
    pub instances: &'f [Kept],
    /// What it does.
    pub code: Code,
}

impl Visitor<'_> {
    #[inline]
    fn call(&self, arguments: &[Value]) -> Completion {
        let _depth = Depth::enter()?;
        (self.code)(&Call {
            // Code that needs its function has an object.
            function: &intrinsics().function_prototype,
            this: &Value::Undefined,
            arguments,
            new_target: None,
            visitor: Some(self),
        })
    }

    /// The object that anything but the language's own methods gets.
    fn object(&self) -> Object {
        function_for(self)
    }
}

/// An array whose methods are the language's own.
#[derive(Debug)]
pub struct VisitedArray<'v> {
    value: &'v Value,
    object: &'v Object,
    array: &'v Array,
}

impl VisitedArray<'_> {
    /// Whether the function's result for any element, as a boolean, is `wanted`.
    fn any(&self, visitor: &Visitor<'_>, wanted: bool) -> Completion<bool> {
        for index in 0..self.length() {
            if let Some(value) = self.present(index)?
                && to_boolean(&self.visit(visitor, &value, index)?) == wanted
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The first of the elements at `indexes`, holes too, that the function returns `true` for.
    fn first(
        &self,
        visitor: &Visitor<'_>,
        indexes: impl Iterator<Item = usize>,
    ) -> Completion<Option<(usize, Value)>> {
        for index in indexes {
            let value = self.present(index)?.unwrap_or_default();
            if to_boolean(&self.visit(visitor, &value, index)?) {
                return Ok(Some((index, value)));
            }
        }
        Ok(None)
    }

    fn reduce(
        &self,
        visitor: &Visitor<'_>,
        initial: Option<Value>,
        indexes: impl Iterator<Item = usize>,
    ) -> Completion {
        let mut accumulator = initial;
        for index in indexes {
            let Some(value) = self.present(index)? else {
                continue;
            };
            accumulator = Some(match &accumulator {
                None => value,
                Some(before) => {
                    visitor.call(&Lent::new([before, &value, &index.into(), self.value]))?
                }
            });
        }
        accumulator.ok_or_else(|| error::type_error("Reduce of empty array with no initial value"))
    }

    #[inline]
    fn length(&self) -> usize {
        self.array.length() as usize
    }

    /// The element at `index`, if there is one.
    #[inline]
    fn present(&self, index: usize) -> Completion<Option<Value>> {
        match u32::try_from(index).ok().and_then(|it| self.array.get(it)) {
            Some(value) => Ok(Some(value)),
            None => array::present(self.object, index),
        }
    }

    #[inline]
    fn visit(&self, visitor: &Visitor<'_>, value: &Value, index: usize) -> Completion {
        visitor.call(&Lent::new([value, &index.into(), self.value]))
    }
}

/// The function of a `value.method(…)` that gets a [`Visitor`].
#[derive(Debug)]
pub enum Visited<'v> {
    /// An array whose methods are the language's own.
    Array(VisitedArray<'v>),
    /// Any other value.
    Method(Method<'v>),
}

/// Whether a method that `object` inherits from `prototype` is the language's own, and nothing in
/// the program can ask which functions run.
#[inline]
fn is_own(object: &Object, prototype: &Object) -> bool {
    !cfg!(feature = "callers") && object.has_only_inherited(prototype)
}

impl<'v> Visited<'v> {
    /// `value.method`, where `site` is that access.
    #[inline]
    pub fn of(value: &'v Value, site: &'static Site) -> Completion<Self> {
        if let Value::Object(object) = value
            && let Some(array) = object.as_array()
            && is_own(object, &intrinsics().array_prototype)
        {
            return Ok(Self::Array(VisitedArray {
                value,
                object,
                array,
            }));
        }
        Method::member(value, site).map(Self::Method)
    }

    /// Any other method, or that of any other object.
    #[cold]
    fn method(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        match self {
            Self::Method(method) => method.call(&[visitor.object().into()], source),
            Self::Array(..) => unreachable!("arrays have the method"),
        }
    }

    /// `value.map(visitor)`.
    pub fn map(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, source);
        };
        let length = array.length();
        let mut mapped = Vec::with_capacity(length);
        for index in 0..length {
            mapped.push(match array.present(index)? {
                Some(value) => Some(array.visit(visitor, &value, index)?),
                None => None,
            });
        }
        Ok(create_array_from_literal(mapped).into())
    }

    /// `value.filter(visitor)`.
    pub fn filter(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, source);
        };
        let mut left = Vec::new();
        for index in 0..array.length() {
            if let Some(value) = array.present(index)?
                && to_boolean(&array.visit(visitor, &value, index)?)
            {
                left.push(Some(value));
            }
        }
        Ok(create_array_from_literal(left).into())
    }

    /// `value.flatMap(visitor)`.
    pub fn flat_map(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, source);
        };
        let mut all = Vec::new();
        for index in 0..array.length() {
            let Some(value) = array.present(index)? else {
                continue;
            };
            let mapped = array.visit(visitor, &value, index)?;
            if let Value::Object(inner) = &mapped
                && is_array(&mapped)?
            {
                let length = length_of_array_like(inner)?;
                array::for_each_present(inner, length, |_, value| {
                    all.push(Some(value));
                    Ok(())
                })?;
            } else {
                all.push(Some(mapped));
            }
        }
        Ok(create_array_from_literal(all).into())
    }

    /// `value.forEach(visitor)`.
    pub fn for_each(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        match self {
            Self::Array(array) => {
                for index in 0..array.length() {
                    if let Some(value) = array.present(index)? {
                        array.visit(visitor, &value, index)?;
                    }
                }
            }
            Self::Method(method) => {
                let this = method.this();
                let Value::Object(object) = this else {
                    return self.method(visitor, source);
                };
                let intrinsics = intrinsics();
                let (table, is_set, prototype) = match object.slots() {
                    Slots::Map(table) => (table, false, &intrinsics.map_prototype),
                    Slots::Set(table) => (table, true, &intrinsics.set_prototype),
                    _ => return self.method(visitor, source),
                };
                if !is_own(object, prototype) {
                    return self.method(visitor, source);
                }
                let mut cursor = table.cursor();
                while let Some((key, value)) = cursor.next() {
                    let value = if is_set { &key } else { &value };
                    visitor.call(&Lent::new([value, &key, this]))?;
                }
            }
        }
        Ok(Value::Undefined)
    }

    /// `value.some(visitor)`.
    pub fn some(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, source);
        };
        Ok(array.any(visitor, true)?.into())
    }

    /// `value.every(visitor)`.
    pub fn every(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, source);
        };
        Ok((!array.any(visitor, false)?).into())
    }

    /// `value.find(visitor)`.
    pub fn find(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, source);
        };
        let found = array.first(visitor, 0..array.length())?;
        Ok(found.map(|(_, value)| value).into())
    }

    /// `value.findIndex(visitor)`.
    pub fn find_index(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, source);
        };
        array::index_or_minus_one(array.first(visitor, 0..array.length())?)
    }

    /// `value.findLast(visitor)`.
    pub fn find_last(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, source);
        };
        let found = array.first(visitor, (0..array.length()).rev())?;
        Ok(found.map(|(_, value)| value).into())
    }

    /// `value.findLastIndex(visitor)`.
    pub fn find_last_index(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, source);
        };
        array::index_or_minus_one(array.first(visitor, (0..array.length()).rev())?)
    }

    /// `value.sort(visitor)`.
    pub fn sort(&self, visitor: &Visitor<'_>, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, source);
        };
        let length = array.length();
        if length > 1 {
            array::sort_elements(array.object, length, |values| {
                array::sort_with(values, |pair| visitor.call(pair))
            })?;
        }
        Ok(array.value.clone())
    }

    /// `value.reduce(visitor, initial)`.
    pub fn reduce(
        &self,
        visitor: &Visitor<'_>,
        initial: Option<Value>,
        source: &str,
    ) -> Completion {
        match self {
            Self::Array(array) => array.reduce(visitor, initial, 0..array.length()),
            Self::Method(method) => reduce_with(method, visitor, initial, source),
        }
    }

    /// `value.reduceRight(visitor, initial)`.
    pub fn reduce_right(
        &self,
        visitor: &Visitor<'_>,
        initial: Option<Value>,
        source: &str,
    ) -> Completion {
        match self {
            Self::Array(array) => array.reduce(visitor, initial, (0..array.length()).rev()),
            Self::Method(method) => reduce_with(method, visitor, initial, source),
        }
    }
}

#[cold]
fn reduce_with(
    method: &Method<'_>,
    visitor: &Visitor<'_>,
    initial: Option<Value>,
    source: &str,
) -> Completion {
    let function = Value::from(visitor.object());
    match initial {
        Some(initial) => method.call(&[function, initial], source),
        None => method.call(&[function], source),
    }
}

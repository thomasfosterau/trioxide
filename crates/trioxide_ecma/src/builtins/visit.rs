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
    function::{Call, Code, Depth, Lent, function_for, passing},
    operations::{is_array, length_of_array_like, to_boolean},
    realm::intrinsics,
    site::Site,
};

use super::{Slots, array};

/// Room for as many elements is made at once for what a test leaves.
const FEW: usize = 16;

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
}

/// What a [`Visitor`] does. This is the closure that compiled code has for it, and not a pointer to
/// that, so that the compiler can put it into the loop that calls it.
pub trait VisitorCode: Fn(&Call<'_>) -> Completion + Copy + 'static {
    /// The same as a pointer.
    fn pointer(self) -> Code;
}

impl<C: Fn(&Call<'_>) -> Completion + Copy + 'static> VisitorCode for C {
    #[inline]
    fn pointer(self) -> Code {
        const {
            assert!(
                size_of::<C>() == 0,
                "the code of functions captures nothing"
            );
        }
        |call| {
            // SAFETY: a value without a size is anywhere, and `self` shows that there is one, which
            // can be copied.
            let code = unsafe { std::ptr::NonNull::<C>::dangling().read() };
            code(call)
        }
    }
}

/// A [`Visitor`] and what it does.
struct Visiting<'f, C> {
    visitor: &'f Visitor<'f>,
    code: C,
}

impl<C: Fn(&Call<'_>) -> Completion> Visiting<'_, C> {
    #[inline]
    fn call(&self, arguments: &[Value]) -> Completion {
        let _depth = Depth::enter()?;
        (self.code)(&Call {
            // Code that needs its function has an object.
            function: &intrinsics().function_prototype,
            this: &Value::Undefined,
            arguments,
            new_target: None,
            visitor: Some(self.visitor),
        })
    }
}

/// An array whose methods are the language's own.
#[derive(Debug)]
pub struct VisitedArray<'v> {
    value: &'v Value,
    object: &'v Object,
    array: &'v Array,
}

/// The arguments of a function that an array method calls: some that the method has, an element, its
/// index and the array.
///
/// They stay where they are from one call to the next. What was just stored as two halves takes
/// long to read as a whole, which moving a value to another place does.
struct Arguments<const N: usize>([Value; N]);

impl Arguments<3> {
    fn new(array: &Value) -> Self {
        Self([Value::Undefined, Value::Undefined, array.clone()])
    }
}

impl<const N: usize> Arguments<N> {
    #[inline]
    fn set(&mut self, index: usize, value: Value) {
        passing(std::mem::replace(&mut self.0[index], value));
    }

    #[inline]
    fn set_element(&mut self, value: Value, index: usize) {
        self.set(N - 3, value);
        self.set(N - 2, index.into());
    }

    #[inline]
    fn take(&mut self, index: usize) -> Value {
        std::mem::take(&mut self.0[index])
    }
}

impl VisitedArray<'_> {
    /// Whether the function's result for any element, as a boolean, is `wanted`.
    fn any<C: Fn(&Call<'_>) -> Completion>(
        &self,
        visitor: &Visiting<'_, C>,
        wanted: bool,
    ) -> Completion<bool> {
        let mut arguments = Arguments::new(self.value);
        for index in 0..self.length() {
            if let Some(value) = self.present(index)? {
                arguments.set_element(value, index);
                if to_boolean(&passing(visitor.call(&arguments.0)?)) == wanted {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// The first of the elements at `indexes`, holes too, that the function returns `true` for.
    fn first<C: Fn(&Call<'_>) -> Completion>(
        &self,
        visitor: &Visiting<'_, C>,
        indexes: impl Iterator<Item = usize>,
    ) -> Completion<Option<(usize, Value)>> {
        let mut arguments = Arguments::new(self.value);
        for index in indexes {
            arguments.set_element(self.present(index)?.unwrap_or_default(), index);
            if to_boolean(&passing(visitor.call(&arguments.0)?)) {
                return Ok(Some((index, arguments.take(0))));
            }
        }
        Ok(None)
    }

    fn reduce<C: Fn(&Call<'_>) -> Completion>(
        &self,
        visitor: &Visiting<'_, C>,
        initial: Option<Value>,
        mut indexes: impl Iterator<Item = usize>,
    ) -> Completion {
        let first = match initial {
            Some(initial) => initial,
            None => loop {
                let Some(index) = indexes.next() else {
                    return Err(error::type_error(
                        "Reduce of empty array with no initial value",
                    ));
                };
                if let Some(value) = self.present(index)? {
                    break value;
                }
            },
        };
        let array = self.value.clone();
        let mut arguments = Arguments([first, Value::Undefined, Value::Undefined, array]);
        for index in indexes {
            if let Some(value) = self.present(index)? {
                arguments.set_element(value, index);
                let result = visitor.call(&arguments.0)?;
                arguments.set(0, result);
            }
        }
        Ok(arguments.take(0))
    }

    #[inline]
    fn length(&self) -> usize {
        self.array.length() as usize
    }

    /// The element at `index`, if there is one.
    #[expect(clippy::inline_always, reason = "otherwise every element takes a call")]
    #[inline(always)]
    fn present(&self, index: usize) -> Completion<Option<Value>> {
        match u32::try_from(index).ok().and_then(|it| self.array.peek(it)) {
            Some(value) => Ok(Some(value.clone())),
            None => self.present_elsewhere(index),
        }
    }

    #[cold]
    fn present_elsewhere(&self, index: usize) -> Completion<Option<Value>> {
        array::present(self.object, index)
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
    fn method(&self, visitor: &Visitor<'_>, code: Code, source: &str) -> Completion {
        match self {
            Self::Method(method) => method.call(&[function_for(visitor, code).into()], source),
            Self::Array(..) => unreachable!("arrays have the method"),
        }
    }

    /// `value.map(visitor)`.
    pub fn map<C: VisitorCode>(&self, visitor: &Visitor<'_>, code: C, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, code.pointer(), source);
        };
        let visitor = &Visiting { visitor, code };
        let length = array.length();
        let mut mapped = Vec::with_capacity(length);
        let mut arguments = Arguments::new(array.value);
        for index in 0..length {
            mapped.push(match array.present(index)? {
                Some(value) => {
                    arguments.set_element(value, index);
                    Some(visitor.call(&arguments.0)?)
                }
                None => None,
            });
        }
        Ok(create_array_from_literal(mapped).into())
    }

    /// `value.filter(visitor)`.
    pub fn filter<C: VisitorCode>(
        &self,
        visitor: &Visitor<'_>,
        code: C,
        source: &str,
    ) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, code.pointer(), source);
        };
        let visitor = &Visiting { visitor, code };
        let length = array.length();
        let mut left = Vec::with_capacity(length.min(FEW));
        let mut arguments = Arguments::new(array.value);
        for index in 0..length {
            if let Some(value) = array.present(index)? {
                arguments.set_element(value, index);
                if to_boolean(&passing(visitor.call(&arguments.0)?)) {
                    left.push(Some(arguments.take(0)));
                }
            }
        }
        Ok(create_array_from_literal(left).into())
    }

    /// `value.flatMap(visitor)`.
    pub fn flat_map<C: VisitorCode>(
        &self,
        visitor: &Visitor<'_>,
        code: C,
        source: &str,
    ) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, code.pointer(), source);
        };
        let visitor = &Visiting {
            visitor,
            code: code.pointer(),
        };
        let mut all = Vec::new();
        let mut arguments = Arguments::new(array.value);
        for index in 0..array.length() {
            let Some(value) = array.present(index)? else {
                continue;
            };
            arguments.set_element(value, index);
            let mapped = visitor.call(&arguments.0)?;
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
    pub fn for_each<C: VisitorCode>(
        &self,
        visitor: &Visitor<'_>,
        code: C,
        source: &str,
    ) -> Completion {
        match self {
            Self::Array(array) => {
                let visitor = &Visiting { visitor, code };
                let mut arguments = Arguments::new(array.value);
                for index in 0..array.length() {
                    if let Some(value) = array.present(index)? {
                        arguments.set_element(value, index);
                        passing(visitor.call(&arguments.0)?);
                    }
                }
            }
            Self::Method(method) => {
                let visiting = &Visiting {
                    visitor,
                    code: code.pointer(),
                };
                if !visit_entries(method.this(), visiting)? {
                    return self.method(visitor, code.pointer(), source);
                }
            }
        }
        Ok(Value::Undefined)
    }

    /// `value.some(visitor)`.
    pub fn some<C: VisitorCode>(&self, visitor: &Visitor<'_>, code: C, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, code.pointer(), source);
        };
        let visitor = &Visiting { visitor, code };
        Ok(array.any(visitor, true)?.into())
    }

    /// `value.every(visitor)`.
    pub fn every<C: VisitorCode>(
        &self,
        visitor: &Visitor<'_>,
        code: C,
        source: &str,
    ) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, code.pointer(), source);
        };
        let visitor = &Visiting { visitor, code };
        Ok((!array.any(visitor, false)?).into())
    }

    /// `value.find(visitor)`.
    pub fn find<C: VisitorCode>(&self, visitor: &Visitor<'_>, code: C, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, code.pointer(), source);
        };
        let visitor = &Visiting { visitor, code };
        let found = array.first(visitor, 0..array.length())?;
        Ok(found.map(|(_, value)| value).into())
    }

    /// `value.findIndex(visitor)`.
    pub fn find_index<C: VisitorCode>(
        &self,
        visitor: &Visitor<'_>,
        code: C,
        source: &str,
    ) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, code.pointer(), source);
        };
        let visitor = &Visiting { visitor, code };
        array::index_or_minus_one(array.first(visitor, 0..array.length())?)
    }

    /// `value.findLast(visitor)`.
    pub fn find_last<C: VisitorCode>(
        &self,
        visitor: &Visitor<'_>,
        code: C,
        source: &str,
    ) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, code.pointer(), source);
        };
        let visitor = &Visiting {
            visitor,
            code: code.pointer(),
        };
        let found = array.first(visitor, (0..array.length()).rev())?;
        Ok(found.map(|(_, value)| value).into())
    }

    /// `value.findLastIndex(visitor)`.
    pub fn find_last_index<C: VisitorCode>(
        &self,
        visitor: &Visitor<'_>,
        code: C,
        source: &str,
    ) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, code.pointer(), source);
        };
        let visitor = &Visiting {
            visitor,
            code: code.pointer(),
        };
        array::index_or_minus_one(array.first(visitor, (0..array.length()).rev())?)
    }

    /// `value.sort(visitor)`.
    pub fn sort<C: VisitorCode>(&self, visitor: &Visitor<'_>, code: C, source: &str) -> Completion {
        let Self::Array(array) = self else {
            return self.method(visitor, code.pointer(), source);
        };
        let visitor = &Visiting {
            visitor,
            code: code.pointer(),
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
    pub fn reduce<C: VisitorCode>(
        &self,
        visitor: &Visitor<'_>,
        code: C,
        initial: Option<Value>,
        source: &str,
    ) -> Completion {
        match self {
            Self::Array(array) => {
                array.reduce(&Visiting { visitor, code }, initial, 0..array.length())
            }
            Self::Method(method) => reduce_with(method, visitor, code.pointer(), initial, source),
        }
    }

    /// `value.reduceRight(visitor, initial)`.
    pub fn reduce_right<C: VisitorCode>(
        &self,
        visitor: &Visitor<'_>,
        code: C,
        initial: Option<Value>,
        source: &str,
    ) -> Completion {
        match self {
            Self::Array(array) => array.reduce(
                &Visiting {
                    visitor,
                    code: code.pointer(),
                },
                initial,
                (0..array.length()).rev(),
            ),
            Self::Method(method) => reduce_with(method, visitor, code.pointer(), initial, source),
        }
    }
}

/// `forEach` of a map or set whose methods are the language's own. Whether it is one.
fn visit_entries(this: &Value, visitor: &Visiting<'_, Code>) -> Completion<bool> {
    let Value::Object(object) = this else {
        return Ok(false);
    };
    let intrinsics = intrinsics();
    let (table, is_set, prototype) = match object.slots() {
        Slots::Map(table) => (table, false, &intrinsics.map_prototype),
        Slots::Set(table) => (table, true, &intrinsics.set_prototype),
        _ => return Ok(false),
    };
    if !is_own(object, prototype) {
        return Ok(false);
    }
    let mut cursor = table.cursor();
    while let Some((key, value)) = cursor.next() {
        let value = if is_set { &key } else { &value };
        visitor.call(&Lent::new([value, &key, this]))?;
    }
    Ok(true)
}

#[cold]
fn reduce_with(
    method: &Method<'_>,
    visitor: &Visitor<'_>,
    code: Code,
    initial: Option<Value>,
    source: &str,
) -> Completion {
    let function = Value::from(function_for(visitor, code));
    match initial {
        Some(initial) => method.call(&[function, initial], source),
        None => method.call(&[function], source),
    }
}

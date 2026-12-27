//! Strings that a program goes through once, where no list of them is needed: the parts of
//! `text.split(separator)` and the names that `Object.keys(value)` gives.

use crate::{
    Completion, JsString, Value,
    builtins::direct::object_names,
    instance::Instance,
    list::{List, OptionalString},
    properties::Names,
    text_writer::{Separated, TextWriter},
};

/// Strings one after the other, with what a list of them can do that needs no list.
#[derive(Debug)]
pub struct Texts<I>(I);

/// What [`Texts`] goes through.
pub trait Source: Iterator<Item = OptionalString> {
    /// Leaves out the next one.
    #[inline]
    fn skip_one(&mut self) {
        self.next();
    }

    /// The last one.
    #[inline]
    fn last_one(self) -> Option<OptionalString>
    where
        Self: Sized,
    {
        self.last()
    }

    /// How many there are.
    #[inline]
    fn count_all(self) -> usize
    where
        Self: Sized,
    {
        self.count()
    }
}

/// The parts of a String between separators.
#[derive(Debug)]
pub struct Parts {
    text: JsString,
    separator: JsString,
    /// Where the next part starts, unless there is none.
    next: Option<usize>,
}

/// The names of an object's own enumerable properties, as they were at the start.
#[derive(Debug)]
pub struct ObjectNames(Listed);

#[derive(Debug)]
enum Listed {
    /// Those of an ordinary object that has its keys from a shape, which never changes.
    Shared(Names),
    Own(std::vec::IntoIter<JsString>),
}

/// The names that `Object.keys(value)` gives.
#[inline]
pub fn names_of(value: &Value) -> Completion<Texts<ObjectNames>> {
    if let Value::Object(object) = value
        && let Some(names) = object.shared_names()
    {
        return Ok(Texts(ObjectNames(Listed::Shared(names))));
    }
    let names = object_names(value)?;
    Ok(Texts(ObjectNames(Listed::Own(names.into_iter()))))
}

impl JsString {
    /// The parts of `this.split(separator)`, one after the other.
    #[inline]
    #[must_use]
    pub fn parts(&self, separator: &Self) -> Texts<Parts> {
        Texts(Parts {
            text: self.clone(),
            separator: separator.clone(),
            next: Some(0),
        })
    }
}

impl<I: Source> Texts<I> {
    /// The next one, or `undefined`.
    #[inline]
    pub fn take_part(&mut self) -> OptionalString {
        self.0.next().unwrap_or(OptionalString::UNDEFINED)
    }

    /// Leaves out the next one.
    #[inline]
    pub fn skip_part(&mut self) {
        self.0.skip_one();
    }

    /// The one at an index, or `undefined`.
    #[inline]
    #[must_use]
    pub fn part_at(mut self, index: u32) -> OptionalString {
        for _ in 0..index {
            self.skip_part();
        }
        self.take_part()
    }

    /// The last one, or `undefined`.
    #[must_use]
    pub fn last_part(self) -> OptionalString {
        self.0.last_one().unwrap_or(OptionalString::UNDEFINED)
    }

    /// How many there are.
    #[expect(clippy::cast_possible_truncation, reason = "no list is longer")]
    #[must_use]
    pub fn length(self) -> u32 {
        self.0.count_all() as u32
    }

    /// `list.forEach(callback)`.
    #[inline]
    pub fn for_each_part<R>(
        self,
        mut callback: impl FnMut(OptionalString, f64) -> Completion<R>,
    ) -> Completion<()> {
        for (part, index) in self.zip(0_u32..) {
            callback(part, f64::from(index))?;
        }
        Ok(())
    }

    /// `list.map(callback)`, if that makes a list.
    #[inline]
    pub fn map_parts<M: List>(
        self,
        mut callback: impl FnMut(OptionalString, f64) -> Completion<M::Element>,
    ) -> Completion<Instance<M>> {
        let mut mapped = Vec::with_capacity(self.0.size_hint().1.unwrap_or_default());
        for (part, index) in self.zip(0_u32..) {
            mapped.push(callback(part, f64::from(index))?);
        }
        Ok(Instance::collected(mapped))
    }

    /// `list.filter(callback)`.
    #[inline]
    pub fn filter_parts<M: List<Element = OptionalString>>(
        self,
        mut callback: impl FnMut(OptionalString, f64) -> Completion<bool>,
    ) -> Completion<Instance<M>> {
        let mut kept = Vec::new();
        for (part, index) in self.zip(0_u32..) {
            if callback(part.clone(), f64::from(index))? {
                kept.push(part);
            }
        }
        Ok(Instance::collected(kept))
    }

    /// `list.map(callback).join(joint)`, if that maps to primitive values.
    #[inline]
    pub fn map_parts_joined(
        self,
        joint: &str,
        callback: impl FnMut(OptionalString, f64, &mut TextWriter) -> Completion<()>,
    ) -> Completion<JsString> {
        let mut text = TextWriter::new();
        self.write_parts_joined(&mut text, joint, callback)?;
        text.finish()
    }

    /// Adds that to a text.
    #[inline]
    pub fn write_parts_joined(
        self,
        text: &mut TextWriter,
        joint: &str,
        mut callback: impl FnMut(OptionalString, f64, &mut TextWriter) -> Completion<()>,
    ) -> Completion<()> {
        let mut joined = Separated::new(text, joint);
        for (part, index) in self.zip(0_u32..) {
            joined.separate(index);
            callback(part, f64::from(index), joined.text)?;
        }
        Ok(())
    }
}

impl<I: Source> Iterator for Texts<I> {
    type Item = OptionalString;

    #[inline]
    fn next(&mut self) -> Option<OptionalString> {
        self.0.next()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl Parts {
    /// Where the next part is.
    #[inline]
    fn next_place(&mut self) -> Option<(usize, usize)> {
        let start = self.next?;
        if self.separator.is_empty() {
            let is_inside = start < self.text.len();
            self.next = is_inside.then_some(start + 1);
            return is_inside.then_some((start, start + 1));
        }
        let end = self.text.index_of(&self.separator, start);
        self.next = end.map(|end| end + self.separator.len());
        Some((start, end.unwrap_or(self.text.len())))
    }
}

impl Iterator for Parts {
    type Item = OptionalString;

    #[inline]
    fn next(&mut self) -> Option<OptionalString> {
        let (start, end) = self.next_place()?;
        Some(self.text.substring(start, end).into())
    }
}

impl Source for Parts {
    #[inline]
    fn skip_one(&mut self) {
        self.next_place();
    }

    fn last_one(mut self) -> Option<OptionalString> {
        let mut last = None;
        while let Some(place) = self.next_place() {
            last = Some(place);
        }
        last.map(|(start, end)| self.text.substring(start, end).into())
    }

    fn count_all(mut self) -> usize {
        std::iter::from_fn(|| self.next_place()).count()
    }
}

impl Iterator for ObjectNames {
    type Item = OptionalString;

    #[inline]
    fn next(&mut self) -> Option<OptionalString> {
        match &mut self.0 {
            Listed::Shared(names) => names.next(),
            Listed::Own(names) => names.next(),
        }
        .map(OptionalString::from)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            Listed::Shared(names) => names.size_hint(),
            Listed::Own(names) => names.size_hint(),
        }
    }
}

impl Source for ObjectNames {}

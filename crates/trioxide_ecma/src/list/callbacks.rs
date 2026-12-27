//! The methods of lists that call a function, which is a Rust closure.
//!
//! Nothing is borrowed while the closure runs, as it can use and change the list.

use std::ops::ControlFlow;

use super::{Contents, Elements, List, ListElement, MOST_HOLES, copies::Joined, lent::FEW};
use crate::{
    Completion, JsString, Value,
    array::create_array_from_literal,
    builtins::array::{for_each_present, merge_sort},
    error,
    instance::Instance,
    is_array, length_of_array_like,
    operations::{MAX_LENGTH, check_length},
    string::{Piece, StringBuilder},
    task::{Task, Tasks},
};

impl<T: ListElement> Contents<T> {
    /// The element at an index, unless that is a hole.
    #[inline]
    fn present_at(&self, index: u32) -> Option<T> {
        if self.sparse.is_none() {
            return self.dense.at(index).cloned();
        }
        let key = f64::from(index);
        self.has(key).then(|| self.get(key))
    }

    /// `DeletePropertyOrThrow`, and returns the element it had.
    fn delete(&mut self, index: u32) -> T {
        let place = index as usize;
        if let Some(element) = self.dense.at_mut(index) {
            let old = std::mem::take(element);
            self.sparse_part().add_holes(place..place + 1);
            return old;
        }
        let others = self.sparse.as_mut().map(|sparse| &mut sparse.others);
        let old = others.and_then(|others| others.remove(&super::index_key(index)));
        old.unwrap_or_default()
    }

    /// Makes it at least this long, with holes at the end.
    pub(super) fn lengthen(&mut self, length: u32) {
        let before = self.length();
        if before >= length {
            return;
        }
        let (end, new) = (self.dense.len(), length as usize);
        let sparse = self.sparse_part();
        sparse.length = length;
        if before as usize == end && new - end <= MOST_HOLES {
            sparse.add_holes(end..new);
            self.dense.lengthen(new);
        }
    }
}

/// The text of a list that is joined while its elements are made.
#[derive(Debug)]
pub struct JoinedText<'s> {
    separator: &'s str,
    /// How many code units the separator has.
    separator_length: usize,
    text: StringBuilder,
    /// How many separators there are.
    separators: u32,
    /// The length, also of what is left out as it is too long.
    length: usize,
}

impl<'s> JoinedText<'s> {
    pub(super) fn new(separator: &'s str, count: usize) -> Self {
        Self {
            separator,
            separator_length: separator.encode_utf16().count(),
            text: StringBuilder::with_capacity(count * (separator.len() + 4)),
            separators: 0,
            length: 0,
        }
    }

    /// Adds the separators before an index.
    pub(super) fn separate(&mut self, index: u32) {
        while self.separators < index {
            self.separators += 1;
            self.length += self.separator_length;
            if self.length <= MAX_LENGTH {
                self.text.push_str(self.separator);
            }
        }
    }

    /// Adds an element.
    #[inline]
    pub fn add<E: ListElement>(&mut self, element: &E) -> Completion<()> {
        if !element.is_nullish() {
            self.push_pieces(&[Piece::Text(&element.text()?)]);
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn push_pieces<const N: usize>(&mut self, pieces: &[Piece<'_>; N]) {
        self.length += pieces.iter().map(|piece| piece.len()).sum::<usize>();
        if self.length <= MAX_LENGTH {
            self.text.push_pieces(pieces);
        }
    }

    /// The text of a list of this length.
    pub(super) fn finish(mut self, length: u32) -> Completion<JsString> {
        self.separate(length.saturating_sub(1));
        check_length(self.length)?;
        Ok(self.text.finish())
    }
}

impl<L: List> Instance<L> {
    /// Calls `visit` for each element that isn't a hole, until it breaks. As the specification
    /// says, elements after the first length are left out, and others are read when it is their
    /// turn.
    #[inline]
    fn visit<B>(
        &self,
        visit: impl FnMut(L::Element, u32) -> Completion<ControlFlow<B>>,
    ) -> Completion<Option<B>> {
        self.visit_at(0..self.length(), visit)
    }

    /// The same for the elements at some indexes.
    #[inline]
    fn visit_at<B>(
        &self,
        indexes: impl Iterator<Item = u32>,
        mut visit: impl FnMut(L::Element, u32) -> Completion<ControlFlow<B>>,
    ) -> Completion<Option<B>> {
        for index in indexes {
            let element = match self.elements().quick(i64::from(index), L::Element::clone) {
                Ok(element) => Some(element),
                Err(_) => self.elements().borrow().present_at(index),
            };
            if let Some(element) = element
                && let ControlFlow::Break(result) = visit(element, index)?
            {
                return Ok(Some(result));
            }
        }
        Ok(None)
    }

    /// `list.forEach(callback)`.
    #[inline]
    pub fn for_each<R>(
        &self,
        mut callback: impl FnMut(L::Element, f64) -> Completion<R>,
    ) -> Completion<()> {
        self.visit(|element, index| {
            callback(element, f64::from(index))?;
            Ok(ControlFlow::<()>::Continue(()))
        })?;
        Ok(())
    }

    /// `list.some(test)`.
    #[inline]
    pub fn some(
        &self,
        mut test: impl FnMut(L::Element, f64) -> Completion<bool>,
    ) -> Completion<bool> {
        let found = self.visit(|element, index| {
            Ok(if test(element, f64::from(index))? {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            })
        })?;
        Ok(found.is_some())
    }

    /// `list.every(test)`.
    #[inline]
    pub fn every(
        &self,
        mut test: impl FnMut(L::Element, f64) -> Completion<bool>,
    ) -> Completion<bool> {
        Ok(!self.some(|element, index| Ok(!test(element, index)?))?)
    }

    /// `FindViaPredicate`, which doesn't leave out holes.
    #[inline]
    fn find_with(
        &self,
        indexes: impl Iterator<Item = u32>,
        mut test: impl FnMut(L::Element, f64) -> Completion<bool>,
    ) -> Completion<Option<(L::Element, f64)>> {
        for index in indexes {
            let index = f64::from(index);
            let element = self.at(index);
            if test(element.clone(), index)? {
                return Ok(Some((element, index)));
            }
        }
        Ok(None)
    }

    /// `list.find(test)`.
    #[inline]
    pub fn find(
        &self,
        test: impl FnMut(L::Element, f64) -> Completion<bool>,
    ) -> Completion<L::Element> {
        let found = self.find_with(0..self.length(), test)?;
        Ok(found.map_or_else(L::Element::default, |(element, _)| element))
    }

    /// `list.findLast(test)`.
    #[inline]
    pub fn find_last(
        &self,
        test: impl FnMut(L::Element, f64) -> Completion<bool>,
    ) -> Completion<L::Element> {
        let found = self.find_with((0..self.length()).rev(), test)?;
        Ok(found.map_or_else(L::Element::default, |(element, _)| element))
    }

    /// `list.findIndex(test)`.
    #[inline]
    pub fn find_index(
        &self,
        test: impl FnMut(L::Element, f64) -> Completion<bool>,
    ) -> Completion<f64> {
        let found = self.find_with(0..self.length(), test)?;
        Ok(found.map_or(-1.0, |(_, index)| index))
    }

    /// `list.findLastIndex(test)`.
    #[inline]
    pub fn find_last_index(
        &self,
        test: impl FnMut(L::Element, f64) -> Completion<bool>,
    ) -> Completion<f64> {
        let found = self.find_with((0..self.length()).rev(), test)?;
        Ok(found.map_or(-1.0, |(_, index)| index))
    }

    /// `list.map(callback)`, if that makes a list.
    #[inline]
    pub fn map<M: List>(
        &self,
        mut callback: impl FnMut(L::Element, f64) -> Completion<M::Element>,
    ) -> Completion<Instance<M>> {
        let length = self.length();
        let mut mapped = Contents::with_capacity(self.elements().count());
        self.visit(|element, index| {
            mapped.put(index, callback(element, f64::from(index))?);
            Ok(ControlFlow::<()>::Continue(()))
        })?;
        mapped.lengthen(length);
        // It is newer than its elements.
        Ok(Instance::new(M::holding(Elements::of(mapped))))
    }

    /// `list.map(callback).join(separator)`, if that makes a list of primitive values.
    #[inline]
    pub fn map_joined(
        &self,
        separator: &str,
        mut callback: impl FnMut(L::Element, f64, &mut JoinedText<'_>) -> Completion<()>,
    ) -> Completion<JsString> {
        let length = self.length();
        let mut joined = JoinedText::new(separator, self.elements().count());
        self.visit(|element, index| {
            joined.separate(index);
            callback(element, f64::from(index), &mut joined)?;
            Ok(ControlFlow::<()>::Continue(()))
        })?;
        joined.finish(length)
    }

    /// `list.map(callback)`, if that calls async functions whose promises nothing else sees.
    pub fn map_to_tasks<T: 'static>(
        &self,
        mut callback: impl FnMut(L::Element, f64) -> Completion<Task<T>>,
    ) -> Completion<Tasks<T>> {
        let length = self.length();
        let mut tasks = Vec::with_capacity(self.elements().count());
        self.visit(|element, index| {
            let task = callback(element, f64::from(index))?;
            tasks.resize_with(index as usize, || None);
            tasks.push(Some(task));
            Ok(ControlFlow::<()>::Continue(()))
        })?;
        tasks.resize_with(length as usize, || None);
        Ok(Tasks::new(tasks))
    }

    /// `list.map(callback)`, if that makes any other array.
    pub fn map_to_values(
        &self,
        mut callback: impl FnMut(L::Element, f64) -> Completion<Value>,
    ) -> Completion<Value> {
        let length = self.length();
        let mut mapped = Vec::new();
        self.visit(|element, index| {
            let value = callback(element, f64::from(index))?;
            mapped.resize(index as usize, None);
            mapped.push(Some(value));
            Ok(ControlFlow::<()>::Continue(()))
        })?;
        mapped.resize(length as usize, None);
        Ok(create_array_from_literal(mapped).into())
    }

    /// `list.flatMap(callback)`, if that returns lists.
    #[inline]
    pub fn flat_map<M: List>(
        &self,
        mut callback: impl FnMut(L::Element, f64) -> Completion<Instance<M>>,
    ) -> Completion<Instance<M>> {
        let mut joined = Joined::default();
        self.visit(|element, index| {
            joined.add(&callback(element, f64::from(index))?)?;
            Ok(ControlFlow::<()>::Continue(()))
        })?;
        Ok(joined.list())
    }

    /// `list.flatMap(callback)`, if that returns any other values.
    pub fn flat_map_to_values(
        &self,
        mut callback: impl FnMut(L::Element, f64) -> Completion<Value>,
    ) -> Completion<Value> {
        let mut joined = Vec::new();
        self.visit(|element, index| {
            let value = callback(element, f64::from(index))?;
            add_elements(&mut joined, value)?;
            Ok(ControlFlow::<()>::Continue(()))
        })?;
        Ok(create_array_from_literal(joined).into())
    }

    /// `list.filter(test)`.
    #[inline]
    pub fn filter(
        &self,
        mut test: impl FnMut(L::Element, f64) -> Completion<bool>,
    ) -> Completion<Self> {
        let mut kept = Contents::with_capacity(self.elements().count().min(FEW));
        self.visit(|element, index| {
            if test(element.clone(), f64::from(index))? {
                kept.dense.push(element);
            }
            Ok(ControlFlow::<()>::Continue(()))
        })?;
        // It is newer than its elements.
        Ok(Self::new(L::holding(Elements::of(kept))))
    }

    /// `list.reduce(callback, initial)`.
    #[inline]
    pub fn reduce<A>(
        &self,
        initial: A,
        callback: impl FnMut(A, L::Element, f64) -> Completion<A>,
    ) -> Completion<A> {
        let indexes = 0..self.length();
        self.reduce_from(indexes, Some(initial), |_| unreachable!(), callback)
    }

    /// `list.reduceRight(callback, initial)`.
    #[inline]
    pub fn reduce_right<A>(
        &self,
        initial: A,
        callback: impl FnMut(A, L::Element, f64) -> Completion<A>,
    ) -> Completion<A> {
        let indexes = (0..self.length()).rev();
        self.reduce_from(indexes, Some(initial), |_| unreachable!(), callback)
    }

    /// `list.reduce(callback)`. `first` represents the first element like the results.
    #[inline]
    pub fn reduce_all<A>(
        &self,
        first: impl FnMut(L::Element) -> A,
        callback: impl FnMut(A, L::Element, f64) -> Completion<A>,
    ) -> Completion<A> {
        self.reduce_from(0..self.length(), None, first, callback)
    }

    /// `list.reduceRight(callback)`. `first` represents the last element like the results.
    #[inline]
    pub fn reduce_right_all<A>(
        &self,
        first: impl FnMut(L::Element) -> A,
        callback: impl FnMut(A, L::Element, f64) -> Completion<A>,
    ) -> Completion<A> {
        self.reduce_from((0..self.length()).rev(), None, first, callback)
    }

    #[inline]
    fn reduce_from<A>(
        &self,
        indexes: impl Iterator<Item = u32>,
        mut reduced: Option<A>,
        mut first: impl FnMut(L::Element) -> A,
        mut callback: impl FnMut(A, L::Element, f64) -> Completion<A>,
    ) -> Completion<A> {
        self.visit_at(indexes, |element, index| {
            reduced = Some(match reduced.take() {
                Some(reduced) => callback(reduced, element, f64::from(index))?,
                None => first(element),
            });
            Ok(ControlFlow::<()>::Continue(()))
        })?;
        reduced.ok_or_else(no_initial_value)
    }

    /// `list.sort(compare)`, which compares copies of the elements, so that the function can change
    /// the list.
    pub fn sort(
        &self,
        mut compare: impl FnMut(&L::Element, &L::Element) -> Completion<f64>,
    ) -> Completion<Self> {
        self.sort_with(|values| {
            merge_sort(values, &mut |later: &L::Element, earlier: &L::Element| {
                Ok(compare(later, earlier)? < 0.0)
            })
        })
    }

    /// `list.sort()`, by what `ToString` makes of the elements.
    pub fn sort_as_text(&self) -> Completion<Self> {
        self.sort_with(|values| {
            let mut keyed = Vec::with_capacity(values.len());
            for value in values {
                keyed.push((value.text()?, value));
            }
            keyed.sort_by(|(a, _), (b, _)| a.cmp(b));
            Ok(keyed.into_iter().map(|(_, value)| value).collect())
        })
    }

    /// `SortIndexedProperties`, which leaves `undefined` and holes at the end.
    fn sort_with(
        &self,
        sort: impl FnOnce(Vec<L::Element>) -> Completion<Vec<L::Element>>,
    ) -> Completion<Self> {
        let length = self.length();
        let undefined = L::Element::default();
        let elements = self.elements().borrow();
        let present = elements.present().map(|(_, element)| element.clone());
        let (missing, values): (Vec<_>, Vec<_>) =
            present.partition(|element| element.is_same(&undefined));
        drop(elements);
        let sorted = sort(values)?;
        let mut next = 0;
        for element in sorted.into_iter().chain(missing) {
            self.set_at(f64::from(next), element);
            next += 1;
        }
        for index in next..length {
            let _old = self.elements().change().delete(index);
        }
        Ok(self.clone())
    }
}

/// Adds what `flatMap` does for a result: its elements if it is an array, or itself.
pub(super) fn add_elements(joined: &mut Vec<Option<Value>>, value: Value) -> Completion<()> {
    let Value::Object(array) = &value else {
        joined.push(Some(value));
        return Ok(());
    };
    if !is_array(&value)? {
        joined.push(Some(value));
        return Ok(());
    }
    for_each_present(array, length_of_array_like(array)?, |_, element| {
        joined.push(Some(element));
        Ok(())
    })
}

#[cold]
pub(super) fn no_initial_value() -> crate::Throw {
    error::type_error("Reduce of empty array with no initial value")
}

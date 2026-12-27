//! The methods of lists that call a function which doesn't change the list, as the compiler proved.
//!
//! The function gets references to the elements where the list has them, so nothing counts another
//! reference to each.

use super::{
    Contents, Elements, List,
    callbacks::{add_elements, no_initial_value},
    copies::Joined,
};
use crate::{
    Completion, JsString, Value,
    array::create_array_from_literal,
    instance::Instance,
    task::{Task, Tasks},
    text_writer::{Separated, TextWriter},
};

/// How many elements a filtered list has room for at first, if as many are looked at. More only
/// once there are more, as it may keep few.
pub(super) const FEW: usize = 16;

/// A list that nothing changes while this is used.
pub struct Lent<'l, L: List>(&'l Contents<L::Element>);

impl<L: List> Instance<L> {
    /// The list for a method whose callback doesn't change it.
    #[inline]
    pub fn lent(&self) -> Lent<'_, L> {
        Lent(self.elements().lent())
    }
}

impl<'l, L: List> Lent<'l, L> {
    /// Calls `visit` for each element that isn't a hole.
    #[inline]
    fn visit(
        &self,
        mut visit: impl FnMut(&'l L::Element, u32) -> Completion<()>,
    ) -> Completion<()> {
        if self.0.sparse.is_some() {
            return self
                .0
                .present()
                .try_for_each(|(index, it)| visit(it, index));
        }
        (0..)
            .zip(self.0.dense.iter())
            .try_for_each(|(index, it)| visit(it, index))
    }

    /// The first element that `test` returns `true` for, which holes can be too.
    #[inline]
    fn find_with(
        &self,
        mut test: impl FnMut(&L::Element, f64) -> Completion<bool>,
        indexes: impl Iterator<Item = u32>,
        has_holes: bool,
    ) -> Completion<Option<(&'l L::Element, f64)>> {
        for index in indexes {
            let key = f64::from(index);
            if !has_holes && !self.0.has(key) {
                continue;
            }
            let element = match self.0.dense.at(index) {
                Some(element) => element,
                None => self.0.other(key),
            };
            if test(element, key)? {
                return Ok(Some((element, key)));
            }
        }
        Ok(None)
    }

    /// `list.forEach(callback)`.
    #[inline]
    pub fn for_each<R>(
        &self,
        mut callback: impl FnMut(&L::Element, f64) -> Completion<R>,
    ) -> Completion<()> {
        self.visit(|element, index| callback(element, f64::from(index)).map(|_| ()))
    }

    /// `list.some(test)`.
    #[inline]
    pub fn some(&self, test: impl FnMut(&L::Element, f64) -> Completion<bool>) -> Completion<bool> {
        Ok(self.find_with(test, 0..self.0.length(), false)?.is_some())
    }

    /// `list.every(test)`.
    #[inline]
    pub fn every(
        &self,
        mut test: impl FnMut(&L::Element, f64) -> Completion<bool>,
    ) -> Completion<bool> {
        Ok(!self.some(|element, index| Ok(!test(element, index)?))?)
    }

    /// `list.find(test)`.
    #[inline]
    pub fn find(
        &self,
        test: impl FnMut(&L::Element, f64) -> Completion<bool>,
    ) -> Completion<L::Element> {
        let found = self.find_with(test, 0..self.0.length(), true)?;
        Ok(found.map_or_else(L::Element::default, |(element, _)| element.clone()))
    }

    /// `list.findLast(test)`.
    #[inline]
    pub fn find_last(
        &self,
        test: impl FnMut(&L::Element, f64) -> Completion<bool>,
    ) -> Completion<L::Element> {
        let found = self.find_with(test, (0..self.0.length()).rev(), true)?;
        Ok(found.map_or_else(L::Element::default, |(element, _)| element.clone()))
    }

    /// `list.findIndex(test)`.
    #[inline]
    pub fn find_index(
        &self,
        test: impl FnMut(&L::Element, f64) -> Completion<bool>,
    ) -> Completion<f64> {
        let found = self.find_with(test, 0..self.0.length(), true)?;
        Ok(found.map_or(-1.0, |(_, index)| index))
    }

    /// `list.findLastIndex(test)`.
    #[inline]
    pub fn find_last_index(
        &self,
        test: impl FnMut(&L::Element, f64) -> Completion<bool>,
    ) -> Completion<f64> {
        let found = self.find_with(test, (0..self.0.length()).rev(), true)?;
        Ok(found.map_or(-1.0, |(_, index)| index))
    }

    /// `list.map(callback)`, if that makes a list.
    #[inline]
    pub fn map<M: List>(
        &self,
        mut callback: impl FnMut(&L::Element, f64) -> Completion<M::Element>,
    ) -> Completion<Instance<M>> {
        let mut mapped = Contents::with_capacity(self.0.dense.len());
        self.visit(|element, index| {
            mapped.put(index, callback(element, f64::from(index))?);
            Ok(())
        })?;
        mapped.lengthen(self.0.length());
        // It is newer than its elements.
        Ok(Instance::new(M::holding(Elements::of(mapped))))
    }

    /// `list.map(callback).join(separator)`, if that makes a list of primitive values.
    #[inline]
    pub fn map_joined(
        &self,
        separator: &str,
        callback: impl FnMut(&L::Element, f64, &mut TextWriter) -> Completion<()>,
    ) -> Completion<JsString> {
        let mut text = TextWriter::new();
        self.write_joined(&mut text, separator, callback)?;
        text.finish()
    }

    /// Adds that to a text.
    #[inline]
    pub fn write_joined(
        &self,
        text: &mut TextWriter,
        separator: &str,
        mut callback: impl FnMut(&L::Element, f64, &mut TextWriter) -> Completion<()>,
    ) -> Completion<()> {
        let mut joined = Separated::new(text, separator);
        self.visit(|element, index| {
            joined.separate(index);
            callback(element, f64::from(index), joined.text)
        })?;
        joined.separate(self.0.length().saturating_sub(1));
        Ok(())
    }

    /// `list.map(callback)`, if that calls async functions whose promises nothing else sees.
    pub fn map_to_tasks<T: 'static>(
        &self,
        mut callback: impl FnMut(&L::Element, f64) -> Completion<Task<T>>,
    ) -> Completion<Tasks<T>> {
        let mut tasks = Vec::with_capacity(self.0.dense.len());
        self.visit(|element, index| {
            let task = callback(element, f64::from(index))?;
            tasks.resize_with(index as usize, || None);
            tasks.push(Some(task));
            Ok(())
        })?;
        tasks.resize_with(self.0.length() as usize, || None);
        Ok(Tasks::new(tasks))
    }

    /// `list.map(callback)`, if that makes any other array.
    pub fn map_to_values(
        &self,
        mut callback: impl FnMut(&L::Element, f64) -> Completion<Value>,
    ) -> Completion<Value> {
        let mut mapped = Vec::new();
        self.visit(|element, index| {
            let value = callback(element, f64::from(index))?;
            mapped.resize(index as usize, None);
            mapped.push(Some(value));
            Ok(())
        })?;
        mapped.resize(self.0.length() as usize, None);
        Ok(create_array_from_literal(mapped).into())
    }

    /// `list.flatMap(callback)`, if that returns lists.
    #[inline]
    pub fn flat_map<M: List>(
        &self,
        mut callback: impl FnMut(&L::Element, f64) -> Completion<Instance<M>>,
    ) -> Completion<Instance<M>> {
        let mut joined = Joined::default();
        self.visit(|element, index| joined.add(&callback(element, f64::from(index))?))?;
        Ok(joined.list())
    }

    /// `list.flatMap(callback)`, if that returns any other values.
    pub fn flat_map_to_values(
        &self,
        mut callback: impl FnMut(&L::Element, f64) -> Completion<Value>,
    ) -> Completion<Value> {
        let mut joined = Vec::new();
        self.visit(|element, index| {
            add_elements(&mut joined, callback(element, f64::from(index))?)
        })?;
        Ok(create_array_from_literal(joined).into())
    }

    /// `list.filter(test)`.
    #[inline]
    pub fn filter(
        &self,
        mut test: impl FnMut(&L::Element, f64) -> Completion<bool>,
    ) -> Completion<Instance<L>> {
        let mut kept = Contents::with_capacity(self.0.dense.len().min(FEW));
        self.visit(|element, index| {
            if test(element, f64::from(index))? {
                kept.dense.push(element.clone());
            }
            Ok(())
        })?;
        // It is newer than its elements.
        Ok(Instance::new(L::holding(Elements::of(kept))))
    }

    /// `list.reduce(callback, initial)`.
    #[inline]
    pub fn reduce<A>(
        &self,
        initial: A,
        callback: impl FnMut(A, &L::Element, f64) -> Completion<A>,
    ) -> Completion<A> {
        self.reduce_from(Some(initial), |_| unreachable!(), callback)
    }

    /// `list.reduce(callback)`. `first` represents the first element like the results.
    #[inline]
    pub fn reduce_all<A>(
        &self,
        first: impl FnMut(&L::Element) -> A,
        callback: impl FnMut(A, &L::Element, f64) -> Completion<A>,
    ) -> Completion<A> {
        self.reduce_from(None, first, callback)
    }

    /// `list.reduceRight(callback, initial)`.
    #[inline]
    pub fn reduce_right<A>(
        &self,
        initial: A,
        callback: impl FnMut(A, &L::Element, f64) -> Completion<A>,
    ) -> Completion<A> {
        self.reduce_right_from(Some(initial), |_| unreachable!(), callback)
    }

    /// `list.reduceRight(callback)`. `first` represents the last element like the results.
    #[inline]
    pub fn reduce_right_all<A>(
        &self,
        first: impl FnMut(&L::Element) -> A,
        callback: impl FnMut(A, &L::Element, f64) -> Completion<A>,
    ) -> Completion<A> {
        self.reduce_right_from(None, first, callback)
    }

    #[inline]
    fn reduce_right_from<A>(
        &self,
        mut reduced: Option<A>,
        mut first: impl FnMut(&L::Element) -> A,
        mut callback: impl FnMut(A, &L::Element, f64) -> Completion<A>,
    ) -> Completion<A> {
        let mut visit = |element: &L::Element, index: u32| {
            reduced = Some(match reduced.take() {
                Some(reduced) => callback(reduced, element, f64::from(index))?,
                None => first(element),
            });
            Ok(())
        };
        if self.0.sparse.is_some() {
            let present: Vec<_> = self.0.present().collect();
            for (index, element) in present.into_iter().rev() {
                visit(element, index)?;
            }
        } else {
            for (index, element) in (0..self.0.length()).zip(self.0.dense.iter()).rev() {
                visit(element, index)?;
            }
        }
        reduced.ok_or_else(no_initial_value)
    }

    #[inline]
    fn reduce_from<A>(
        &self,
        mut reduced: Option<A>,
        mut first: impl FnMut(&L::Element) -> A,
        mut callback: impl FnMut(A, &L::Element, f64) -> Completion<A>,
    ) -> Completion<A> {
        self.visit(|element, index| {
            reduced = Some(match reduced.take() {
                Some(reduced) => callback(reduced, element, f64::from(index))?,
                None => first(element),
            });
            Ok(())
        })?;
        reduced.ok_or_else(no_initial_value)
    }
}

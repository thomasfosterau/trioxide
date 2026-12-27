//! The methods of lists that call a function which doesn't change the list, as the compiler proved.
//!
//! The function gets references to the elements where the list has them, so nothing counts another
//! reference to each.

use super::{Contents, Elements, List, callbacks::no_initial_value};
use crate::{Completion, Value, array::create_array_from_literal, instance::Instance};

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
        has_holes: bool,
    ) -> Completion<Option<(&'l L::Element, f64)>> {
        for index in 0..self.0.length() {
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
        Ok(self.find_with(test, false)?.is_some())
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
        let found = self.find_with(test, true)?;
        Ok(found.map_or_else(L::Element::default, |(element, _)| element.clone()))
    }

    /// `list.findIndex(test)`.
    #[inline]
    pub fn find_index(
        &self,
        test: impl FnMut(&L::Element, f64) -> Completion<bool>,
    ) -> Completion<f64> {
        let found = self.find_with(test, true)?;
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

//! `splice`, `unshift`, `concat` and spread of lists.

use super::{
    Contents, Elements, List, ListElement, OptionalInteger, OptionalNumber, array_length,
    relative_index,
};
use crate::{
    Completion, error,
    instance::{Instance, Nullable},
    operations::spread_arguments,
};

/// An argument of `concat`.
pub enum ListPart<L: List> {
    /// A value that isn't an array.
    Element(L::Element),
    /// A list, whose elements are added.
    List(Instance<L>),
    /// The elements of a value that is an array, with their indexes, and its length.
    Elements(Vec<(u32, L::Element)>, u32),
}

impl<T: ListElement> Contents<T> {
    /// Replaces `count` elements from `start` by `items`, and returns them. Both are in the list.
    fn splice(&mut self, start: u32, count: u32, items: Vec<T>, length: u32) -> Self {
        let (first, removed) = (start as usize, count as usize);
        if self.sparse.is_none() {
            return Self {
                dense: self.dense.splice(first..first + removed, items),
                sparse: None,
            };
        }
        let end = start + count;
        let after = length - (self.length() - end);
        let mut deleted = Self::with_length(count);
        let mut changed = Self::with_length(length);
        for (index, value) in self.present() {
            let value = value.clone();
            if index < start {
                changed.set(f64::from(index), value);
            } else if index < end {
                deleted.set(f64::from(index - start), value);
            } else {
                changed.set(f64::from(index - end + after), value);
            }
        }
        for (index, item) in (start..).zip(items) {
            changed.set(f64::from(index), item);
        }
        changed.take_names(self);
        *self = changed;
        deleted
    }
}

impl<L: List> ListPart<L> {
    fn elements(elements: Vec<(usize, L::Element)>, length: usize) -> Completion<Self> {
        let to_u32 = |index| u32::try_from(index).map_err(|_| invalid_length());
        let elements = elements.into_iter();
        let elements = elements.map(|(index, value)| Ok((to_u32(index)?, value)));
        let elements = elements.collect::<Completion<_>>()?;
        Ok(Self::Elements(elements, to_u32(length)?))
    }
}

impl<L: List> From<Nullable<L>> for ListPart<L> {
    fn from(list: Nullable<L>) -> Self {
        list.into_object()
            .map_or_else(|| Self::Element(L::Element::default()), Self::List)
    }
}

impl<L: List> Nullable<L> {
    /// The list that `name` evaluates to, whose elements are the arguments of a call.
    pub fn spread(self, name: &str) -> Completion<Instance<L>> {
        if !self.is_object() {
            return match spread_arguments(&self.nullish(), name) {
                Err(error) => Err(error),
                Ok(_) => unreachable!("null and undefined aren't iterable"),
            };
        }
        Ok(self.known())
    }
}

pub(super) fn invalid_length() -> crate::Throw {
    error::range_error("Invalid array length")
}

/// What the module does with a list.
impl<L: List> Instance<L> {
    /// An array literal with spread elements.
    pub fn collected(values: Vec<L::Element>) -> Self {
        Self::new(L::holding(Elements::of(Contents {
            dense: values.into(),
            sparse: None,
        })))
    }

    /// A list of what a regular expression matched, or `null`.
    pub fn found(values: Option<Vec<L::Element>>) -> Nullable<L> {
        values.map_or(Nullable::NULL, |values| {
            Nullable::of(Self::collected(values))
        })
    }

    /// `list.splice(start, count, …items)`.
    pub fn splice(&self, start: f64, count: f64, items: Vec<L::Element>) -> Completion<Self> {
        let is_newer = items.iter().any(|item| self.is_newer(item));
        let mut contents = self.elements().change();
        let length = contents.length();
        let start = relative_index(start, length);
        let count = relative_index(count.max(0.0), length - start);
        let new_length = u32::try_from(items.len())
            .ok()
            .and_then(|added| (length - count).checked_add(added))
            .ok_or_else(invalid_length)?;
        let deleted = contents.splice(start, count, items, new_length);
        drop(contents);
        L::added(self, is_newer);
        Ok(Self::new(L::holding(Elements::of(deleted))))
    }

    /// `list.length = length`.
    pub fn set_length(&self, length: f64) -> Completion<()> {
        let length = array_length(length)?;
        if self.length() < length {
            self.elements().change().lengthen(length);
        } else if self.elements().borrow().sparse.is_some() {
            self.splice(f64::from(length), f64::INFINITY, Vec::new())?;
        } else {
            while self.length() > length {
                // Dropped once the list can be used again.
                let _last = self.pop();
            }
        }
        Ok(())
    }

    /// `list.unshift(…items)`.
    pub fn unshift(&self, items: Vec<L::Element>) -> Completion<f64> {
        self.splice(0.0, 0.0, items)?;
        Ok(f64::from(self.length()))
    }

    /// `list.push(…items)`.
    pub fn push_items(&self, items: Vec<L::Element>) -> Completion<f64> {
        for item in items {
            self.push(item)?;
        }
        Ok(f64::from(self.length()))
    }

    /// The same for the elements of a list, without another in between.
    pub fn push_list<M>(&self, items: &Instance<M>) -> Completion<f64>
    where
        M: List<Element = L::Element>,
    {
        let own = std::ptr::from_ref(self.elements()).cast::<()>();
        if std::ptr::eq(own, std::ptr::from_ref(items.elements()).cast()) {
            return self.push_items(items.clone().iterate().collect());
        }
        let count = items.elements().count();
        if count > 1 {
            self.elements().change().dense.reserve(count);
        }
        for item in items.clone().iterate() {
            self.push(item)?;
        }
        Ok(f64::from(self.length()))
    }

    /// `list.concat(…parts)`.
    pub fn concat<const N: usize>(&self, parts: [ListPart<L>; N]) -> Completion<Self> {
        let mut expanded = Vec::with_capacity(N);
        let mut before = self.length() as usize;
        for part in parts {
            let part = match part {
                ListPart::Element(value) => match value.spread(before)? {
                    Some((elements, length)) => ListPart::elements(elements, length)?,
                    None => ListPart::Element(value),
                },
                part => part,
            };
            before = before.saturating_add(match &part {
                ListPart::Element(_) => 1,
                ListPart::Elements(_, length) => *length as usize,
                ListPart::List(list) => list.elements().borrow().length() as usize,
            });
            expanded.push(part);
        }
        let parts = expanded;
        let first = ListPart::List(self.clone());
        let mut length = 0_u32;
        let mut is_dense = true;
        for part in std::iter::once(&first).chain(&parts) {
            let added = match part {
                ListPart::Element(_) => 1,
                ListPart::Elements(_, length) => {
                    is_dense = false;
                    *length
                }
                ListPart::List(list) => {
                    let contents = list.elements().borrow();
                    is_dense &= contents.sparse.is_none();
                    contents.length()
                }
            };
            length = length.checked_add(added).ok_or_else(invalid_length)?;
        }
        let parts = std::iter::once(first).chain(parts);
        let contents = if is_dense {
            let mut dense = Vec::with_capacity(length as usize);
            for part in parts {
                match part {
                    ListPart::Element(value) => dense.push(value),
                    ListPart::Elements(elements, _) => {
                        dense.extend(elements.into_iter().map(|(_, value)| value));
                    }
                    ListPart::List(list) => {
                        dense.extend_from_slice(&list.elements().borrow().dense);
                    }
                }
            }
            Contents {
                dense: dense.into(),
                sparse: None,
            }
        } else {
            let mut contents = Contents::with_length(length);
            let mut start = 0;
            for part in parts {
                match part {
                    ListPart::Element(value) => {
                        contents.set(f64::from(start), value);
                        start += 1;
                    }
                    ListPart::Elements(elements, length) => {
                        for (index, value) in elements {
                            contents.set(f64::from(start + index), value);
                        }
                        start += length;
                    }
                    ListPart::List(list) => {
                        let list = list.elements().borrow();
                        for (index, value) in list.present() {
                            contents.set(f64::from(start + index), value.clone());
                        }
                        start += list.length();
                    }
                }
            }
            contents
        };
        Ok(Self::new(L::holding(Elements::of(contents))))
    }
}

/// The elements of lists that only hold Numbers.
pub trait NumberElement: ListElement {
    /// `ToNumber`.
    fn to_number(self) -> f64;
}

impl NumberElement for OptionalNumber {
    #[inline]
    fn to_number(self) -> f64 {
        self.number()
    }
}

impl NumberElement for OptionalInteger {
    #[inline]
    fn to_number(self) -> f64 {
        self.number()
    }
}

impl<L: List<Element: NumberElement>> Instance<L> {
    /// The elements as Numbers, for a function of `Math` that they are spread into.
    pub fn numbers(&self) -> Vec<f64> {
        self.clone()
            .iterate()
            .map(NumberElement::to_number)
            .collect()
    }
}

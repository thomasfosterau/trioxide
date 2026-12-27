//! The methods of lists that return changed copies, and those that look for something from the end.

use super::{Contents, Elements, List, changes::invalid_length};
use crate::{Completion, error, instance::Instance, instance::Nullable, number_to_string};

/// What the module does with a list.
impl<L: List> Instance<L> {
    /// A copy with `undefined` instead of holes.
    #[must_use]
    pub fn without_holes(&self) -> Self {
        let elements = self.elements().borrow();
        let dense = if elements.sparse.is_none() {
            elements.dense.to_vec()
        } else {
            let indexes = 0..elements.length();
            indexes.map(|it| elements.get(f64::from(it))).collect()
        };
        Self::collected(dense)
    }

    /// What `[…, ...rest] = list` gives `rest`, if that starts with the element at `start`.
    #[must_use]
    pub fn rest(&self, start: f64) -> Self {
        let rest = self.slice(start, None);
        let has_holes = rest.elements().borrow().sparse.is_some();
        if has_holes {
            rest.without_holes()
        } else {
            rest
        }
    }

    /// `list.toSpliced(start, count, …items)`.
    pub fn to_spliced(&self, start: f64, count: f64, items: Vec<L::Element>) -> Completion<Self> {
        let copy = self.without_holes();
        copy.splice(start, count, items)?;
        Ok(copy)
    }

    /// `list.with(index, value)`.
    pub fn with(&self, index: f64, value: L::Element) -> Completion<Self> {
        let length = self.length();
        let whole = if index.is_nan() { 0.0 } else { index.trunc() };
        let from_end = whole + f64::from(length);
        let place = if whole < 0.0 { from_end } else { whole };
        if place < 0.0 || place >= f64::from(length) {
            let shown = number_to_string(index);
            return Err(error::range_error(&format!("Invalid index : {shown}")));
        }
        let copy = self.without_holes();
        copy.set_at(place, value);
        Ok(copy)
    }

    /// `list.lastIndexOf(wanted)`.
    pub fn last_index_of(&self, wanted: &L::Element) -> f64 {
        let elements = self.elements().borrow();
        elements.last_position(wanted).map_or(-1.0, f64::from)
    }
}

impl<T: super::ListElement> Contents<T> {
    /// The index of the last element that is strictly equal to `wanted`.
    fn last_position(&self, wanted: &T) -> Option<u32> {
        if self.sparse.is_none() {
            let place = self.dense.iter().rposition(|it| it.is_same(wanted));
            return place.and_then(|it| u32::try_from(it).ok());
        }
        let present = self.present();
        let same = present.filter(|(_, value)| value.is_same(wanted));
        same.last().map(|(index, _)| index)
    }
}

/// What the module does with a list of lists.
impl<L: List<Element = Nullable<M>>, M: List> Instance<L> {
    /// `list.flat()`.
    pub fn flat(&self) -> Completion<Instance<M>> {
        let mut joined = Joined::default();
        for (_, part) in self.elements().borrow().present() {
            match part.object() {
                Some(part) => joined.add(part)?,
                None => joined.0.push(M::Element::default()),
            }
        }
        Ok(joined.list())
    }
}

/// The elements of several lists, without their holes.
pub(super) struct Joined<M: List>(Vec<M::Element>);

impl<M: List> Default for Joined<M> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<M: List> Joined<M> {
    pub(super) fn add(&mut self, part: &Instance<M>) -> Completion<()> {
        let part = part.elements().borrow();
        if part.sparse.is_none() {
            self.0.extend_from_slice(&part.dense);
        } else {
            self.0
                .extend(part.present().map(|(_, element)| element.clone()));
        }
        u32::try_from(self.0.len()).map_err(|_| invalid_length())?;
        Ok(())
    }

    pub(super) fn list(self) -> Instance<M> {
        // It is newer than its elements.
        Instance::new(M::holding(Elements::of(Contents {
            dense: self.0.into(),
            sparse: None,
        })))
    }
}

#[cfg(test)]
mod tests {
    use crate::{Elements, Instance, List, OptionalNumber};

    struct Numbers(Elements<OptionalNumber>);

    impl List for Numbers {
        type Element = OptionalNumber;

        fn holding(elements: Elements<OptionalNumber>) -> Self {
            Self(elements)
        }

        fn elements(&self) -> &Elements<OptionalNumber> {
            &self.0
        }
    }

    fn shown(list: &Instance<Numbers>) -> Vec<Option<f64>> {
        let value = |it: OptionalNumber| (!it.is_undefined()).then(|| it.number());
        list.clone().iterate().map(value).collect()
    }

    #[test]
    fn copies_have_no_holes() -> crate::Completion<()> {
        let list = Instance::new(Numbers(Elements::new([1.0, 2.0].map(Into::into))));
        list.set_at(3.0, 4.0.into());
        assert!(!list.has(2.0));
        let copy = list.with(-1.0, 5.0.into())?;
        assert!(copy.has(2.0));
        assert_eq!(shown(&copy), [Some(1.0), Some(2.0), None, Some(5.0)]);
        let copy = list.to_spliced(0.0, 2.0, vec![7.0.into()])?;
        assert!(copy.has(1.0));
        assert_eq!(shown(&copy), [Some(7.0), None, Some(4.0)]);
        assert!(!list.has(2.0));
        assert!(list.with(4.0, 1.0.into()).is_err() && list.with(-5.0, 1.0.into()).is_err());
        assert_eq!(list.last_index_of(&4.0.into()).to_bits(), 3.0_f64.to_bits());
        // `lastIndexOf` leaves out holes.
        let missing = list.last_index_of(&OptionalNumber::default());
        assert_eq!(missing.to_bits(), (-1.0_f64).to_bits());
        Ok(())
    }
}

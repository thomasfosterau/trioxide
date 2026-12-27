//! Copies that nothing could tell from the original, as nothing uses that any more.
//!
//! `list = [...list, value]` and `return { ...counts, [key]: value }` copy what they start with
//! for the sake of others that have it. Where the compiler knows that the variable or field is done
//! with the old value, only a second reference to it needs a copy. In the same way,
//! `this.items = []` can empty the list that the field has.

use crate::{
    Completion,
    instance::{Field, Instance, Nullable},
    list::{List, ListElement},
    record::Name,
    table::Collection,
};

/// What a literal starts with that copies a list or dictionary: nothing yet if the literal can take
/// that over, or a copy, as evaluating what follows could change the original.
pub struct Renewed<T>(Option<Instance<T>>);

/// What the module does with a list that it copies for the last time.
impl<L: List> Instance<L> {
    /// Before it evaluates the elements that follow the copy.
    #[inline]
    pub fn renewed_list(&self) -> Renewed<L> {
        Renewed((!self.is_only() || !self.elements().is_dense()).then(|| self.copied_list()))
    }

    fn copied_list(&self) -> Self {
        Self::collected(self.clone().iterate().collect())
    }
}

/// Empties the list in a field, if nothing else has it. Otherwise the field needs a new one.
#[inline]
pub fn empties<L: List>(field: &Field<Nullable<L>>) -> bool {
    match field.peek().object() {
        Some(list) if list.is_only() => {
            list.elements().empty();
            true
        }
        _ => false,
    }
}

impl<L: List> Renewed<L> {
    /// `[...list, …values]`.
    #[inline]
    pub fn with_values(
        self,
        list: &Instance<L>,
        values: impl IntoIterator<Item = L::Element>,
    ) -> Completion<Instance<L>> {
        // One of the values may be the list.
        let copy = match self.0 {
            None if !list.is_only() => Some(list.copied_list()),
            copy => copy,
        };
        let new = copy.as_ref().unwrap_or(list);
        for value in values {
            new.push(value)?;
        }
        Ok(new.clone())
    }
}

/// The same for a dictionary.
impl<K, V, C> Instance<C>
where
    K: Name,
    V: ListElement,
    C: Collection<Key = K, Value = V>,
{
    /// Before it evaluates the properties that follow the copy.
    #[inline]
    pub fn renewed_record(&self) -> Renewed<C> {
        Renewed((!self.is_only() || self.table().is_bare).then(|| self.spread()))
    }
}

impl<K, V, C> Renewed<C>
where
    K: Name,
    V: ListElement,
    C: Collection<Key = K, Value = V>,
{
    /// `{ ...record, …properties }`.
    #[inline]
    pub fn with_property(
        self,
        record: &Instance<C>,
        name: &K::Given,
        value: V,
    ) -> Completion<Instance<C>> {
        let copy = match self.0 {
            None if !record.is_only() => Some(record.spread()),
            copy => copy,
        };
        let new = copy.as_ref().unwrap_or(record);
        new.set_property(name, value)?;
        Ok(new.clone())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        Instance, OptionalNumber,
        list::{Elements, List},
    };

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

    #[test]
    fn only_what_nothing_else_has_changes() {
        let list = Instance::new(Numbers(Elements::new([1.0.into()])));
        let new = list.renewed_list().with_values(&list, [2.0.into()]);
        let new = new.expect("there is room");
        assert!(new == list && list.length() == 2);
        // `new` has the list too.
        let next = list.renewed_list().with_values(&list, [3.0.into()]);
        let next = next.expect("there is room");
        assert!(next != list && next.length() == 3 && new.length() == 2);
    }

    #[test]
    fn holes_are_copied_as_undefined() {
        let list = Instance::<Numbers>::with_length(2.0).expect("it is a length");
        let new = list.renewed_list().with_values(&list, [1.0.into()]);
        let new = new.expect("there is room");
        assert!(new != list && new.has(0.0) && !list.has(0.0));
    }
}

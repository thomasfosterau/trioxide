//! Arrays.

use crate::{Data, Slot};

/// A reference to a JS array.
pub struct List<T>(Slot<Items<T>>);

/// An array's elements. Never compared: arrays are compared by reference.
struct Items<T>(Vec<T>);

impl<T: Clone> Clone for Items<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Data> Data for Items<T> {
    fn into_state(self) -> Self {
        Self(self.0.into_iter().map(T::into_state).collect())
    }

    fn same(&self, _: &Self) -> bool {
        false
    }
}

impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Data> Data for List<T> {
    fn into_state(self) -> Self {
        if self.0.is_state() {
            self
        } else {
            Self(Slot::field(self.0.get(), true))
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.0.is(&other.0)
    }
}

/// The callbacks of these methods may change the array. As in JS, `filter`, `map`, `some` and
/// `every` visit the elements that are there when their turn comes, up to the initial length.
impl<T: Data> List<T> {
    /// A new array.
    pub fn new(items: Vec<T>) -> Self {
        Self(Slot::field(Items(items), false))
    }

    /// `array.length`.
    #[expect(clippy::cast_precision_loss, reason = "arrays are shorter than 2^53")]
    pub fn length(&self) -> f64 {
        self.0.with(|items| items.0.len()) as f64
    }

    /// The element at `index`, if there is one.
    pub fn at(&self, index: usize) -> Option<T> {
        self.0.with(|items| items.0.get(index).cloned())
    }

    /// `array[index]`.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked to be an index"
    )]
    pub fn index(&self, index: f64) -> Option<T> {
        if index >= 0.0 && index.fract() == 0.0 {
            self.at(index as usize)
        } else {
            self.0.track();
            None
        }
    }

    /// The elements now.
    pub fn to_vec(&self) -> Vec<T> {
        self.0.with(|items| items.0.clone())
    }

    /// `array.push(item)`.
    #[expect(clippy::cast_precision_loss, reason = "arrays are shorter than 2^53")]
    pub fn push(&self, item: T) -> f64 {
        let item = if self.0.is_state() {
            item.into_state()
        } else {
            item
        };
        self.0.update(|items| {
            items.0.push(item);
            items.0.len()
        }) as f64
    }

    fn visit(&self) -> impl Iterator<Item = T> + '_ {
        let length = self.0.with(|items| items.0.len());
        (0..length).map_while(|index| self.at(index))
    }

    /// `array.filter(keep)`.
    #[must_use]
    pub fn filter(&self, mut keep: impl FnMut(T) -> bool) -> Self {
        Self::new(self.visit().filter(|item| keep(item.clone())).collect())
    }

    /// `array.map(change)`.
    pub fn map<U: Data>(&self, change: impl FnMut(T) -> U) -> List<U> {
        List::new(self.visit().map(change).collect())
    }

    /// `array.some(test)`.
    pub fn some(&self, test: impl FnMut(T) -> bool) -> bool {
        self.visit().any(test)
    }

    /// `array.every(test)`.
    pub fn every(&self, test: impl FnMut(T) -> bool) -> bool {
        self.visit().all(test)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    crate::object!(
        struct Todo {
            done: bool,
        }
    );

    #[test]
    fn state_holds_copies_of_plain_objects_and_state_itself() {
        let plain = Todo::new(false);
        let todos = List::new(vec![plain.clone()]).into_state();
        let first = todos.at(0).unwrap();
        first.done.set(true);
        assert!(!plain.done.get());
        assert!(todos.at(0).unwrap().done.get());
        // A filtered array is plain, but its elements are still the state's.
        let kept = todos.filter(|todo| todo.done.get()).into_state();
        assert!(kept.at(0).unwrap().same(&first));
        assert!(!kept.same(&todos));
    }

    #[test]
    fn a_callback_does_not_visit_elements_it_adds() {
        let list = List::new(vec![1.0, 2.0]);
        let copy = list.map(|x| {
            list.push(x);
            x
        });
        assert_eq!(copy.to_vec(), [1.0, 2.0]);
        assert_eq!(list.to_vec().len(), 4);
    }
}

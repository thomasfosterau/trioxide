//! Lists that only the function which made them uses.

use std::{cell::UnsafeCell, fmt, mem};

use super::{
    Contents, Elements, ListElement, ListKey, ListView, MOST_ELEMENTS, Separator, Viewed, join_all,
};
use crate::{Completion, JsString, error};

/// A list that nothing but the function which made it can reach, as an array on the stack.
///
/// So it needs neither a place on the heap of its own, nor counting, nor a check whether anything
/// uses its elements while they change. The compiler proves that no other code gets it, and that
/// nothing changes it while the result of [`peek`](Self::peek) or a closure given to
/// [`read_at`](Self::read_at) is used.
pub struct Local<T: ListElement>(UnsafeCell<Contents<T>>);

impl<T: ListElement> fmt::Debug for Local<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Local").field(&self.length()).finish()
    }
}

impl<T: ListElement> Local<T> {
    /// The elements of an array literal.
    #[inline]
    pub fn new<const N: usize>(elements: [T; N]) -> Self {
        Self(UnsafeCell::new(Contents {
            dense: Vec::from(elements).into(),
            sparse: None,
        }))
    }

    #[inline]
    fn contents(&self) -> &Contents<T> {
        // SAFETY: this isn't `Sync`, and references from `change` don't last longer than a method
        // here, which runs no code that could call another: cloning an element only counts, and
        // those that are removed are dropped by the caller or after the change.
        unsafe { &*self.0.get() }
    }

    #[inline]
    #[expect(clippy::mut_from_ref, reason = "it is only used within one method")]
    fn change(&self) -> &mut Contents<T> {
        // SAFETY: as in `contents`. References to elements that the program has don't last until a
        // change, which the compiler proves.
        unsafe { &mut *self.0.get() }
    }

    /// `list.length`.
    #[inline]
    pub fn length(&self) -> u32 {
        self.contents().length()
    }

    /// `list[key]`.
    #[inline]
    pub fn at(&self, key: impl ListKey) -> T {
        self.contents().get(key)
    }

    /// `list[key]` where the list has it.
    #[inline]
    pub fn peek(&self, key: impl ListKey) -> &T {
        let contents = self.contents();
        let element = key.index().and_then(|index| contents.dense.at(index));
        element.unwrap_or_else(|| contents.other(key))
    }

    /// What `read` gets of `list[key]`.
    #[inline]
    pub fn read_at<R>(
        &self,
        key: impl ListKey,
        read: impl FnOnce(&T) -> Completion<R>,
    ) -> Completion<R> {
        read(self.peek(key))
    }

    /// `list[key] = value`.
    #[inline]
    pub fn set_at(&self, key: impl ListKey, value: T) {
        // Dropped once the list can be used again.
        let _old = self.change().set(key, value);
    }

    /// `list.push(value)`.
    #[inline]
    pub fn push(&self, value: T) -> Completion<f64> {
        let contents = self.change();
        if contents.sparse.is_some() || contents.dense.len() >= MOST_ELEMENTS as usize - 1 {
            return self.push_other(value);
        }
        contents.dense.push(value);
        Ok(f64::from(contents.dense_length()))
    }

    #[cold]
    fn push_other(&self, value: T) -> Completion<f64> {
        let length = self.length();
        self.set_at(f64::from(length), value);
        if length == MOST_ELEMENTS {
            return Err(error::range_error("Invalid array length"));
        }
        Ok(f64::from(length) + 1.0)
    }

    /// `list.push(…values)`.
    pub fn push_all<const N: usize>(&self, values: [T; N]) -> Completion<f64> {
        for value in values {
            self.push(value)?;
        }
        Ok(f64::from(self.length()))
    }

    /// `list.pop()`.
    #[inline]
    pub fn pop(&self) -> T {
        self.change().pop()
    }

    /// `list.shift()`.
    #[inline]
    pub fn shift(&self) -> T {
        self.change().shift()
    }

    /// `list.join(separator)`.
    pub fn join(&self, separator: &(impl Separator + ?Sized)) -> Completion<JsString> {
        self.join_with(separator, |value| {
            (!value.is_nullish()).then(|| value.text()).transpose()
        })
    }

    /// The same with the text that a function gives each element, or none.
    pub fn join_with(
        &self,
        separator: &(impl Separator + ?Sized),
        text_of: impl Fn(&T) -> Completion<Option<JsString>>,
    ) -> Completion<JsString> {
        let stored = self.contents().dense.len();
        let at = |index| self.at(f64::from(index));
        join_all((self.length(), stored), at, separator, text_of)
    }
}

impl<T: ListElement + Copy> Viewed for Local<T> {
    type Element = T;

    #[inline]
    fn view(&self) -> ListView<T> {
        let contents = self.change();
        let is_whole = contents.sparse.is_none();
        let (first, count) = contents.stored();
        ListView {
            first,
            count,
            is_whole,
        }
    }

    fn length_again(&self) -> Completion<u32> {
        Ok(self.length())
    }

    #[cold]
    #[inline(never)]
    fn at_again(&self, key: impl ListKey) -> Completion<T> {
        Ok(self.at(key))
    }

    #[cold]
    #[inline(never)]
    fn put_again(&self, key: impl ListKey, value: T) -> Completion<()> {
        self.set_at(key, value);
        Ok(())
    }
}

impl<T: ListElement> Drop for Local<T> {
    #[inline]
    fn drop(&mut self) {
        if mem::needs_drop::<T>() {
            // That can free long chains.
            drop(Elements::of(mem::take(self.0.get_mut())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Local;
    use crate::{Completion, OptionalNumber};

    /// Assigning past the end leaves holes, which reads, `pop` and `push` have to know of.
    #[test]
    fn works_with_holes() -> Completion<()> {
        let list = Local::new([1.0, 2.0].map(OptionalNumber::from));
        list.set_at(4_i64, 5.0.into());
        assert_eq!(list.length(), 5);
        assert!(list.at(3_i64).is_undefined());
        assert_eq!(list.push(6.0.into())?.to_bits(), 6.0_f64.to_bits());
        list.set_at(1_000_000_i64, 7.0.into());
        assert_eq!(list.length(), 1_000_001);
        assert_eq!(list.pop(), OptionalNumber::from(7.0));
        assert_eq!(list.push(8.0.into())?.to_bits(), 1_000_001_f64.to_bits());
        assert_eq!(list.shift(), OptionalNumber::from(1.0));
        assert!(list.at(0_i64) == 2.0 && list.at(-1_i64).is_undefined());
        Ok(())
    }
}

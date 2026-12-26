//! Arrays on the stack, for literals that the program only reads.

use crate::{
    Completion,
    list::{ListElement, ListKey},
};

/// The elements of such a literal. Reading them is as for a list.
pub struct Items<T, const N: usize>([T; N]);

impl<T: Clone + Default, const N: usize> Items<T, N> {
    /// The elements in their order.
    #[inline]
    pub const fn new(items: [T; N]) -> Self {
        Self(items)
    }

    /// `items[key]`.
    #[inline]
    pub fn at(&self, key: impl ListKey) -> T {
        let item = key.index().and_then(|index| self.0.get(index as usize));
        item.cloned().unwrap_or_default()
    }

    /// `items[key]` where it is.
    #[inline]
    pub fn peek(&self, key: impl ListKey) -> &T
    where
        T: ListElement,
    {
        let item = key.index().and_then(|index| self.0.get(index as usize));
        item.unwrap_or(T::MISSING)
    }

    /// What `read` gets of `items[key]`.
    #[inline]
    pub fn read_at<R>(
        &self,
        key: impl ListKey,
        read: impl FnOnce(&T) -> Completion<R>,
    ) -> Completion<R> {
        match key.index().and_then(|index| self.0.get(index as usize)) {
            Some(item) => read(item),
            None => read(&T::default()),
        }
    }

    /// `items.length`.
    #[inline]
    #[expect(clippy::cast_possible_truncation, reason = "literals are short")]
    pub const fn length(&self) -> u32 {
        N as u32
    }
}

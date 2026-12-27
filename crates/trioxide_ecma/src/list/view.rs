//! Quick access to the elements of a list that has no holes.

use std::{
    cell::{Cell, Ref, RefCell, RefMut},
    mem,
    ops::{Deref, DerefMut},
    ptr,
};

use super::{Contents, ListElement, ListKey, held::ListView};

/// The elements of a list.
///
/// Reading or assigning an element that exists is most of what programs do with lists. That needs
/// two fields here and a comparison, so it is as quick as in a `Vec`. All else borrows the contents.
pub struct Elements<T: ListElement> {
    contents: RefCell<Contents<T>>,
    /// Where the element at 0 is, while `count` isn't 0.
    first: Cell<*mut T>,
    /// How many there are, or 0 if the contents have to be looked at: there are holes, or elements
    /// kept elsewhere, or the contents are changing.
    count: Cell<usize>,
}

impl<T: ListElement> Elements<T> {
    pub(super) fn of(mut contents: Contents<T>) -> Self {
        let (first, count) = contents.stored();
        Self {
            contents: RefCell::new(contents),
            first: Cell::new(first),
            count: Cell::new(count),
        }
    }

    /// Where the element with a key is, if it is one that `first` and `count` tell of.
    #[inline]
    fn place(&self, key: impl ListKey) -> Option<*mut T> {
        let index = key.place()?;
        // SAFETY: `first` points to `count` elements next to each other.
        (index < self.count.get()).then(|| unsafe { self.first.get().add(index) })
    }

    /// What `read` gets of the element with a key, unless the contents have to be looked at for
    /// that. It must not run code that could change the list.
    #[inline]
    pub(super) fn quick<R>(
        &self,
        key: impl ListKey,
        read: impl FnOnce(&T) -> R,
    ) -> Result<R, impl FnOnce(&T) -> R> {
        match self.place(key) {
            // SAFETY: elements only move or go away in `change` and `push`, which `read` doesn't
            // call, and nothing else has a reference to one while this has.
            Some(place) => Ok(read(unsafe { &*place })),
            None => Err(read),
        }
    }

    /// Replaces an element, unless the contents have to be looked at for that.
    #[inline]
    pub(super) fn replace(&self, key: impl ListKey, value: T) -> Result<T, T> {
        match self.place(key) {
            // SAFETY: as in `quick`. Moving values runs no code of theirs.
            Some(place) => Ok(unsafe { ptr::replace(place, value) }),
            None => Err(value),
        }
    }

    /// Adds an element at the end if that is all there is to do, and returns the length before.
    #[inline]
    #[expect(clippy::cast_possible_truncation, reason = "arrays aren't longer")]
    pub(super) fn push(&self, value: T) -> Result<u32, T> {
        let count = self.count.get();
        if count == 0 || count >= super::MOST_ELEMENTS as usize - 1 {
            return self.push_further(value);
        }
        // The others stay where they are.
        let pushed = self.contents.borrow_mut().dense.push_in_room(value);
        match pushed {
            Ok(()) => {
                self.count.set(count + 1);
                Ok(count as u32)
            }
            Err(value) => self.push_further(value),
        }
    }

    /// The same for a list that is empty or has no room, or whose contents have to be looked at.
    #[cold]
    #[inline(never)]
    fn push_further(&self, value: T) -> Result<u32, T> {
        let mut contents = self.contents.borrow_mut();
        if contents.sparse.is_some() || contents.dense.len() >= super::MOST_ELEMENTS as usize - 1 {
            return Err(value);
        }
        let before = contents.dense_length();
        contents.dense.push(value);
        let (first, count) = contents.stored();
        self.first.set(first);
        self.count.set(count);
        Ok(before)
    }

    /// Removes the last element, if that is all there is to do.
    #[inline]
    pub(super) fn pop(&self) -> Option<T> {
        let mut contents = self.contents.borrow_mut();
        if contents.sparse.is_some() {
            return None;
        }
        let value = contents.dense.pop()?;
        let (first, count) = contents.stored();
        self.first.set(first);
        self.count.set(count);
        Some(value)
    }

    /// How many there are.
    #[inline]
    #[expect(clippy::cast_possible_truncation, reason = "arrays aren't longer")]
    pub(crate) fn length(&self) -> u32 {
        match self.count.get() {
            0 => self.borrow().length(),
            count => count as u32,
        }
    }

    /// How many elements there are if all are next to each other, or 0.
    #[inline]
    pub(super) fn count(&self) -> usize {
        self.count.get()
    }

    /// Where they are now, for a loop. Even with holes, those at the start stay where `first` says.
    #[inline]
    pub(super) fn view(&self) -> ListView<T>
    where
        T: Copy,
    {
        let count = self.count.get();
        ListView {
            first: self.first.get(),
            count,
            is_whole: count > 0 || self.borrow().sparse.is_none(),
        }
    }

    /// Whether all elements are there, and nothing else is.
    #[inline]
    pub(crate) fn is_dense(&self) -> bool {
        self.borrow().sparse.is_none()
    }

    /// The contents, for reading them.
    #[inline]
    pub(crate) fn borrow(&self) -> Ref<'_, Contents<T>> {
        self.contents.borrow()
    }

    /// The contents, for as long as the compiler knows that nothing changes the list.
    #[inline]
    pub(super) fn lent(&self) -> &Contents<T> {
        // SAFETY: the compiler found that nothing which runs while this is used changes the list,
        // and the list lives that long.
        match unsafe { self.contents.try_borrow_unguarded() } {
            Ok(contents) => contents,
            Err(_) => unreachable!("nothing reads a list while it changes"),
        }
    }

    /// The element with a key, where the list has it, for as long as [`Self::lent`].
    #[inline]
    pub(super) fn peek(&self, key: impl ListKey) -> &T {
        if let Some(place) = self.place(key) {
            // SAFETY: as in `lent`.
            return unsafe { &*place };
        }
        let contents = self.lent();
        let element = key.index().and_then(|index| contents.dense.at(index));
        element.unwrap_or_else(|| contents.other(key))
    }

    /// The contents, for changing them.
    #[inline]
    pub(super) fn change(&self) -> Change<'_, T> {
        let contents = self.contents.borrow_mut();
        self.count.set(0);
        Change {
            elements: self,
            contents,
        }
    }

    /// Swaps two elements, unless the contents have to be looked at for that.
    #[inline]
    pub(super) fn swap(&self, i: impl ListKey, j: impl ListKey) -> bool {
        let (Some(i), Some(j)) = (self.place(i), self.place(j)) else {
            return false;
        };
        // SAFETY: as in `quick`. Moving values runs no code of theirs.
        unsafe { ptr::swap(i, j) };
        true
    }

    /// Takes all of them.
    pub(crate) fn clear(&self) -> Contents<T> {
        mem::take(&mut *self.change())
    }

    /// Drops all of them, and keeps the room if that isn't much.
    pub(crate) fn empty(&self) {
        if self.count.get() == 0 && self.is_dense() {
            return;
        }
        // The elements are dropped when the list can be used again.
        let mut contents = self.clear();
        if let Some(room) = contents.dense.emptied() {
            self.change().dense = room;
        }
    }
}

impl<T: ListElement> Default for Elements<T> {
    fn default() -> Self {
        Self::of(Contents::default())
    }
}

/// The contents of a list while they change.
pub(super) struct Change<'e, T: ListElement> {
    elements: &'e Elements<T>,
    contents: RefMut<'e, Contents<T>>,
}

impl<T: ListElement> Deref for Change<'_, T> {
    type Target = Contents<T>;

    #[inline]
    fn deref(&self) -> &Contents<T> {
        &self.contents
    }
}

impl<T: ListElement> DerefMut for Change<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Contents<T> {
        &mut self.contents
    }
}

impl<T: ListElement> Drop for Change<'_, T> {
    #[inline]
    fn drop(&mut self) {
        let (first, count) = self.contents.stored();
        self.elements.first.set(first);
        self.elements.count.set(count);
    }
}

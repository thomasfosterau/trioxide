//! The elements at the start of a list.

use std::{
    mem,
    ops::{Deref, DerefMut, Range},
};

/// Below this many, unused places at the front are left alone.
const FEW: usize = 16;

/// The most elements of an emptied list whose room is kept for others.
const MOST_KEPT: usize = 256;

/// A vector that elements can also be taken from and added to at the front.
///
/// All are next to each other, unlike in a `VecDeque`, so that reading one is a single check of
/// its index, and going through them is a loop over a slice.
pub(super) struct Dense<T> {
    /// The elements, after `start` places that are unused.
    places: Vec<T>,
    start: usize,
}

impl<T: Default> Dense<T> {
    pub(super) const fn new() -> Self {
        Self {
            places: Vec::new(),
            start: 0,
        }
    }

    /// Without elements, but with room for some.
    pub(super) fn with_capacity(count: usize) -> Self {
        Vec::with_capacity(count).into()
    }

    /// Where the first element is, which nothing but methods that change this makes invalid.
    #[inline]
    pub(super) fn first(&mut self) -> *mut T {
        // SAFETY: there are no fewer places than unused ones.
        unsafe { self.places.as_mut_ptr().add(self.start) }
    }

    /// The element at an index.
    #[inline]
    pub(super) fn at(&self, index: u32) -> Option<&T> {
        self.places.get(self.start + index as usize)
    }

    /// The place of the element at an index.
    #[inline]
    pub(super) fn at_mut(&mut self, index: u32) -> Option<&mut T> {
        self.places.get_mut(self.start + index as usize)
    }

    /// Makes room for more elements.
    pub(super) fn reserve(&mut self, count: usize) {
        self.places.reserve(count);
    }

    #[inline]
    pub(super) fn push(&mut self, value: T) {
        self.places.push(value);
    }

    /// Adds an element at the end if that moves no others.
    #[inline]
    pub(super) fn push_in_room(&mut self, value: T) -> Result<(), T> {
        let length = self.places.len();
        if length == self.places.capacity() {
            return Err(value);
        }
        // SAFETY: there is room for another one after the last.
        unsafe {
            self.places.as_mut_ptr().add(length).write(value);
            self.places.set_len(length + 1);
        }
        Ok(())
    }

    /// Drops the elements, and returns the room they had if that isn't much.
    pub(super) fn emptied(&mut self) -> Option<Self> {
        let mut places = mem::take(&mut self.places);
        places.clear();
        self.start = 0;
        (places.capacity() <= MOST_KEPT).then(|| places.into())
    }

    #[inline]
    pub(super) fn pop(&mut self) -> Option<T> {
        if self.places.len() == self.start {
            return None;
        }
        self.places.pop()
    }

    #[inline]
    pub(super) fn pop_front(&mut self) -> Option<T> {
        let first = mem::take(self.places.get_mut(self.start)?);
        self.start += 1;
        self.use_front();
        Some(first)
    }

    /// Makes it `length` long, which is no less than it is.
    pub(super) fn lengthen(&mut self, length: usize) {
        self.places.resize_with(self.start + length, T::default);
    }

    /// Replaces the elements in `range` by `items`, and returns them.
    pub(super) fn splice(&mut self, range: Range<usize>, items: Vec<T>) -> Self {
        if range.start > 0 {
            let range = self.start + range.start..self.start + range.end;
            return self.places.splice(range, items).collect();
        }
        let removed = self[range].iter_mut().map(mem::take).collect::<Self>();
        self.start += removed.len();
        if self.start < items.len() {
            // As much room again as there are elements, so that adding many one by one doesn't
            // move all of them each time.
            let room = items.len() + self.len();
            let more = room - self.start;
            self.places
                .splice(..0, std::iter::repeat_with(T::default).take(more));
            self.start = room;
        }
        self.start -= items.len();
        let start = self.start;
        for (place, item) in self.places[start..].iter_mut().zip(items) {
            *place = item;
        }
        self.use_front();
        removed
    }

    /// Moves the elements to the front once more than half of the places are unused.
    #[inline]
    fn use_front(&mut self) {
        if self.start > FEW && self.start > self.places.len() - self.start {
            self.places.drain(..self.start);
            self.start = 0;
        }
    }
}

impl<T> Deref for Dense<T> {
    type Target = [T];

    #[inline]
    fn deref(&self) -> &[T] {
        &self.places[self.start..]
    }
}

impl<T> DerefMut for Dense<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.places[self.start..]
    }
}

impl<T> From<Vec<T>> for Dense<T> {
    fn from(places: Vec<T>) -> Self {
        Self { places, start: 0 }
    }
}

impl<T> FromIterator<T> for Dense<T> {
    fn from_iter<I: IntoIterator<Item = T>>(values: I) -> Self {
        Vec::from_iter(values).into()
    }
}

impl<T> IntoIterator for Dense<T> {
    type Item = T;
    type IntoIter = std::iter::Skip<std::vec::IntoIter<T>>;

    fn into_iter(self) -> Self::IntoIter {
        self.places.into_iter().skip(self.start)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::Dense;

    /// Does the same to one of these and to a `VecDeque`.
    #[test]
    fn has_the_same_elements_as_a_deque() {
        let mut dense = Dense::new();
        let mut deque = VecDeque::new();
        let mut seed = 7_usize;
        for step in 0..20_000 {
            seed = seed.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(11);
            let choice = seed >> 40;
            // Long and short by turns.
            let is_growing = step / 700 % 2 == 0;
            match choice % 8 {
                0 | 1 if is_growing => {
                    dense.push(step);
                    deque.push_back(step);
                }
                0 => assert_eq!(dense.pop(), deque.pop_back()),
                1..=3 if !is_growing => assert_eq!(dense.pop_front(), deque.pop_front()),
                2 => {
                    let removed = dense.splice(0..0, vec![step, step + 1]);
                    assert!(removed.is_empty());
                    deque.push_front(step + 1);
                    deque.push_front(step);
                }
                3 => {
                    let start = choice / 8 % (deque.len() + 1);
                    let end = deque.len().min(start + choice / 64 % 4);
                    let removed = dense.splice(start..end, vec![step; 2]);
                    assert!(
                        removed
                            .iter()
                            .eq(&deque.drain(start..end).collect::<Vec<_>>())
                    );
                    deque.insert(start, step);
                    deque.insert(start, step);
                }
                _ => {
                    let index = choice / 8 % (deque.len() + 2);
                    let index_u32 = u32::try_from(index).expect("small");
                    assert_eq!(dense.at(index_u32), deque.get(index));
                }
            }
            assert_eq!(dense.len(), deque.len());
        }
        assert!(dense.iter().eq(&deque));
        assert!(dense.into_iter().eq(deque));
    }
}

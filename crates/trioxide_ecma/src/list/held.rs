//! The elements of a list for a loop that runs no code but its own.

use std::ptr;

use super::{List, ListElement, ListKey};
use crate::{
    Completion,
    instance::{Instance, Nullable},
};

/// Where the elements of a list are, found out once before a loop.
///
/// The compiler only makes one of these for elements that are plain copies, where nothing frees the
/// list until the loop ends, and makes it again after each assignment that could move them.
#[derive(Debug, Clone, Copy)]
pub struct ListView<T> {
    pub(super) first: *mut T,
    /// How many there are next to each other, or 0 if some are holes or kept elsewhere.
    pub(super) count: usize,
    /// Whether those are all there is, so that anything else is `undefined`.
    pub(super) is_whole: bool,
}

impl<T: ListElement + Copy> ListView<T> {
    const UNKNOWN: Self = Self {
        first: ptr::null_mut(),
        count: 0,
        is_whole: false,
    };

    /// Whether this has every element from 0 up to `limit`, and `more` after those.
    #[inline]
    pub fn covers(&self, limit: i64, more: i64) -> bool {
        self.is_whole && limit.saturating_add(more) <= self.count.cast_signed() as i64
    }

    #[inline]
    fn place(&self, key: impl ListKey) -> Option<*mut T> {
        let index = key.place()?;
        // SAFETY: there are `count` elements.
        (index < self.count).then(|| unsafe { self.first.add(index) })
    }

    /// `list[key]`, or nothing if the list has to be looked at for that.
    #[inline]
    pub fn at(&self, key: impl ListKey) -> Option<T> {
        match self.place(key) {
            // SAFETY: the element is there, and nothing else has a reference to it.
            Some(place) => Some(unsafe { *place }),
            None => self.is_whole.then(T::default),
        }
    }

    /// The same if `is_inside` says that the list has the element unless `index` is negative.
    ///
    /// # Safety
    ///
    /// It has to be right: [`Self::covers`] said so before the loop, of a limit that `index` is
    /// below.
    #[inline]
    pub unsafe fn at_inside(&self, index: i64, is_inside: bool) -> Option<T> {
        match usize::try_from(index) {
            // SAFETY: the element is there, and nothing else has a reference to it.
            Ok(index) if is_inside => Some(unsafe { *self.first.add(index) }),
            _ => self.at(index),
        }
    }

    /// Assigns `list[key]` and returns `true`, unless the list has to be looked at for that.
    #[inline]
    pub fn put(&self, key: impl ListKey, value: T) -> bool {
        let place = self.place(key);
        if let Some(place) = place {
            // SAFETY: as in `at`.
            unsafe { *place = value };
        }
        place.is_some()
    }

    /// The same as for [`Self::at_inside`].
    ///
    /// # Safety
    ///
    /// As there.
    #[inline]
    pub unsafe fn put_inside(&self, index: i64, is_inside: bool, value: T) -> bool {
        match usize::try_from(index) {
            Ok(index) if is_inside => {
                // SAFETY: as in `at_inside`.
                unsafe { *self.first.add(index) = value };
                true
            }
            _ => self.put(index, value),
        }
    }

    /// `list.length`, or nothing if the list has to be looked at for that.
    #[inline]
    #[expect(clippy::cast_possible_truncation, reason = "arrays aren't longer")]
    pub fn length(&self) -> Option<u32> {
        self.is_whole.then_some(self.count as u32)
    }
}

/// What a loop does with a list, or what may be `undefined` instead of one, when a [`ListView`] of
/// it isn't enough.
pub trait Viewed {
    /// What it is a list of.
    type Element: ListElement;

    /// Where its elements are.
    fn view(&self) -> ListView<Self::Element>;

    /// The same after an assignment that could have moved them.
    #[cold]
    #[inline(never)]
    fn view_again(&self) -> ListView<Self::Element> {
        self.view()
    }

    /// `list.length`.
    fn length_again(&self) -> Completion<u32>;

    /// `list[key]`.
    fn at_again(&self, key: impl ListKey) -> Completion<Self::Element>;

    /// `list[key] = value`.
    fn put_again(&self, key: impl ListKey, value: Self::Element) -> Completion<()>;
}

impl<L: List<Element: Copy>> Viewed for Instance<L> {
    type Element = L::Element;

    #[inline]
    fn view(&self) -> ListView<L::Element> {
        self.elements().view()
    }

    #[cold]
    #[inline(never)]
    fn at_again(&self, key: impl ListKey) -> Completion<L::Element> {
        Ok(self.at(key))
    }

    fn length_again(&self) -> Completion<u32> {
        Ok(self.length())
    }

    #[cold]
    #[inline(never)]
    fn put_again(&self, key: impl ListKey, value: L::Element) -> Completion<()> {
        self.set_at(key, value);
        Ok(())
    }
}

impl<L: List<Element: Copy>> Viewed for Nullable<L> {
    type Element = L::Element;

    #[inline]
    fn view(&self) -> ListView<L::Element> {
        self.object().map_or(ListView::UNKNOWN, Instance::view)
    }

    #[cold]
    #[inline(never)]
    fn at_again(&self, key: impl ListKey) -> Completion<L::Element> {
        self.at(key)
    }

    fn length_again(&self) -> Completion<u32> {
        Ok(self.reading("length")?.length())
    }

    #[cold]
    #[inline(never)]
    fn put_again(&self, key: impl ListKey, value: L::Element) -> Completion<()> {
        self.set_at(key, value)
    }
}

impl<T: Viewed> Viewed for &T {
    type Element = T::Element;

    #[inline]
    fn view(&self) -> ListView<T::Element> {
        T::view(self)
    }

    fn at_again(&self, key: impl ListKey) -> Completion<T::Element> {
        T::at_again(self, key)
    }

    fn length_again(&self) -> Completion<u32> {
        T::length_again(self)
    }

    fn put_again(&self, key: impl ListKey, value: T::Element) -> Completion<()> {
        T::put_again(self, key, value)
    }
}

/// The least integer that isn't less than `limit`, so that an integer is less than either or
/// neither. None is less than NaN.
#[inline]
#[expect(clippy::cast_possible_truncation, reason = "a cast saturates")]
pub fn limit_below(limit: f64) -> i64 {
    if limit.is_nan() {
        i64::MIN
    } else {
        limit.ceil() as i64
    }
}

/// The least integer that is more than `limit`, so that an integer is at most `limit` or not less
/// than this. None is at most NaN.
#[inline]
#[expect(clippy::cast_possible_truncation, reason = "a cast saturates")]
pub fn limit_up_to(limit: f64) -> i64 {
    if limit.is_nan() {
        i64::MIN
    } else {
        (limit.floor() as i64).saturating_add(1)
    }
}

#[cfg(test)]
mod tests {
    use super::{limit_below, limit_up_to};

    #[test]
    fn limits_are_those_of_numbers() {
        for limit in [-2.5, -1.0, -0.0, 0.0, 0.5, 1.0, 1.5, 2.0, 1e300, -1e300] {
            for index in -4..4_i32 {
                let number = f64::from(index);
                assert_eq!(number < limit, i64::from(index) < limit_below(limit));
                assert_eq!(number <= limit, i64::from(index) < limit_up_to(limit));
            }
        }
        let (below, up_to) = (limit_below(f64::NAN), limit_up_to(f64::NAN));
        assert_eq!((below, up_to), (i64::MIN, i64::MIN));
        assert_eq!(limit_below(f64::INFINITY), i64::MAX);
        assert_eq!(limit_up_to(f64::INFINITY), i64::MAX);
    }
}

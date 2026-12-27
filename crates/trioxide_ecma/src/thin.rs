//! Parts of objects that take less space than the types of the standard library.

use std::{
    fmt,
    marker::PhantomData,
    mem::{self, ManuallyDrop},
    ops::{Deref, DerefMut},
    ptr::NonNull,
    slice,
};

/// A `Vec` that takes 16 bytes instead of 24, so it can't have more than 2^32 elements.
pub(crate) struct ThinVec<T> {
    start: NonNull<T>,
    len: u32,
    capacity: u32,
    owns: PhantomData<T>,
}

impl<T> ThinVec<T> {
    #[inline]
    pub(crate) const fn new() -> Self {
        Self {
            start: NonNull::dangling(),
            len: 0,
            capacity: 0,
            owns: PhantomData,
        }
    }

    /// How many elements there is room for.
    #[inline]
    pub(crate) const fn capacity(&self) -> usize {
        self.capacity as usize
    }

    #[inline]
    pub(crate) fn push(&mut self, element: T) {
        if self.len == self.capacity {
            self.change(|elements| elements.push(element));
            return;
        }
        // SAFETY: there is room for one more, which nothing refers to.
        unsafe { self.start.add(self.len as usize).write(element) };
        self.len += 1;
    }

    /// Adds elements at the end.
    #[inline]
    pub(crate) fn push_all<const N: usize>(&mut self, elements: [T; N]) {
        if self.capacity() - self.len() < N {
            self.change(|all| all.reserve(N));
        }
        // SAFETY: there is room for them, which nothing refers to.
        unsafe {
            let end = self.start.add(self.len as usize);
            end.cast::<[T; N]>().write(elements);
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "it is at most the capacity"
        )]
        {
            self.len += N as u32;
        }
    }

    /// Does what only a `Vec` can.
    #[inline]
    pub(crate) fn change<R>(&mut self, change: impl FnOnce(&mut Vec<T>) -> R) -> R {
        // SAFETY: from here on the parts are only the `Vec`'s, and this has none.
        let mut elements = unsafe { self.to_vec_once() };
        self.set_empty(Self::new());
        let result = change(&mut elements);
        self.set_empty(elements.into());
        result
    }

    /// Replaces a list that has no capacity, so there is nothing to free.
    #[inline]
    pub(crate) fn set_empty(&mut self, with: Self) {
        mem::forget(mem::replace(self, with));
    }

    /// The `Vec` that has these parts.
    ///
    /// # Safety
    ///
    /// Either it or this may be used or dropped after that.
    #[inline]
    unsafe fn to_vec_once(&self) -> Vec<T> {
        // SAFETY: these are the parts of a `Vec`.
        unsafe { Vec::from_raw_parts(self.start.as_ptr(), self.len(), self.capacity()) }
    }
}

impl<T> From<Vec<T>> for ThinVec<T> {
    #[inline]
    fn from(elements: Vec<T>) -> Self {
        let mut elements = ManuallyDrop::new(elements);
        let part = |size: usize| u32::try_from(size).expect("fewer than 2^32 elements");
        let (len, capacity) = (part(elements.len()), part(elements.capacity()));
        Self {
            // SAFETY: a `Vec`'s address is never null.
            start: unsafe { NonNull::new_unchecked(elements.as_mut_ptr()) },
            len,
            capacity,
            owns: PhantomData,
        }
    }
}

impl<T> Default for ThinVec<T> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Drop for ThinVec<T> {
    #[inline]
    fn drop(&mut self) {
        if self.capacity > 0 {
            // SAFETY: nothing uses this after it.
            drop(unsafe { self.to_vec_once() });
        }
    }
}

impl<T> Deref for ThinVec<T> {
    type Target = [T];

    #[inline]
    fn deref(&self) -> &[T] {
        // SAFETY: there are that many elements.
        unsafe { slice::from_raw_parts(self.start.as_ptr(), self.len as usize) }
    }
}

impl<T> DerefMut for ThinVec<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut [T] {
        // SAFETY: there are that many elements, and this is the only way to them.
        unsafe { slice::from_raw_parts_mut(self.start.as_ptr(), self.len as usize) }
    }
}

impl<T: fmt::Debug> fmt::Debug for ThinVec<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.deref().fmt(f)
    }
}

/// Either a reference that is valid for as long as the program runs or a box, and two flags, in
/// the space of one address.
pub(crate) struct SharedOrOwn<S: 'static, O> {
    /// An address with [`OWN`](Self::OWN), [`FLAG`](Self::FLAG) and [`APART`](Self::APART).
    tagged: NonNull<u8>,
    is: PhantomData<(&'static S, Box<O>)>,
}

/// What a [`SharedOrOwn`] is.
pub(crate) enum Either<S, O> {
    Shared(S),
    Own(O),
}

impl<S: 'static, O> SharedOrOwn<S, O> {
    const FLAG: usize = 1;
    const OWN: usize = 2;
    const APART: usize = 4;
    const TAGS: usize = {
        assert!(align_of::<S>() > 7 && align_of::<O>() > 7, "room for tags");
        Self::FLAG | Self::OWN | Self::APART
    };

    #[inline]
    fn new(address: NonNull<u8>, tags: usize) -> Self {
        Self {
            tagged: address.map_addr(|address| address | (tags & Self::TAGS)),
            is: PhantomData,
        }
    }

    #[inline]
    pub(crate) fn shared(shared: &'static S, flag: bool) -> Self {
        Self::new(NonNull::from(shared).cast(), usize::from(flag))
    }

    #[inline]
    pub(crate) fn own(own: Box<O>, flag: bool) -> Self {
        Self::new(
            Box::into_non_null(own).cast(),
            Self::OWN | usize::from(flag),
        )
    }

    #[inline]
    fn tags(&self) -> usize {
        self.tagged.addr().get() & Self::TAGS
    }

    #[inline]
    const fn address(&self) -> *mut u8 {
        self.tagged.as_ptr()
    }

    #[inline]
    pub(crate) fn flag(&self) -> bool {
        self.tags() & Self::FLAG != 0
    }

    /// The address if it is shared, whatever [`flag`](Self::flag) says. If it is a box, or
    /// [set apart](Self::set_apart), this isn't the address of anything shared.
    #[inline]
    pub(crate) fn shared_address(&self) -> usize {
        self.tagged.addr().get() & !Self::FLAG
    }

    #[inline]
    pub(crate) fn set_flag(&mut self) {
        self.tagged = self.tagged.map_addr(|address| address | Self::FLAG);
    }

    /// Makes [`shared_address`](Self::shared_address) another one than that of what is shared, or
    /// undoes that.
    pub(crate) fn set_apart(&mut self, is_apart: bool) {
        let apart = if is_apart { Self::APART } else { 0 };
        self.set_tags(self.tags() & !Self::APART | apart);
    }

    /// Replaces it with `new`, which is as much apart as this was.
    #[inline]
    pub(crate) fn replace(&mut self, new: Self) {
        let apart = self.tags() & Self::APART;
        *self = new;
        self.tagged = self.tagged.map_addr(|address| address | apart);
    }

    pub(crate) fn clear_flag(&mut self) {
        self.set_tags(self.tags() & !Self::FLAG);
    }

    fn set_tags(&mut self, tags: usize) {
        // SAFETY: without its tags it is still an address, and not null.
        let address = unsafe { NonNull::new_unchecked(self.untagged()) };
        self.tagged = address.map_addr(|address| address | tags);
    }

    #[inline]
    fn untagged(&self) -> *mut u8 {
        self.address().map_addr(|address| address & !Self::TAGS)
    }

    #[inline]
    pub(crate) fn get(&self) -> Either<&'static S, &O> {
        let address = self.untagged();
        // SAFETY: the tag says which it is.
        unsafe {
            if self.tags() & Self::OWN == 0 {
                Either::Shared(&*address.cast::<S>())
            } else {
                Either::Own(&*address.cast::<O>())
            }
        }
    }

    /// The box, unless it is shared.
    #[inline]
    pub(crate) fn own_mut(&mut self) -> Option<&mut O> {
        // SAFETY: the tag says that it is the box, which only this leads to.
        (self.tags() & Self::OWN != 0).then(|| unsafe { &mut *self.untagged().cast::<O>() })
    }
}

impl<S: 'static, O> Drop for SharedOrOwn<S, O> {
    #[inline]
    fn drop(&mut self) {
        /// Apart, so that what is mostly shared takes one check where it is dropped.
        #[inline(never)]
        fn free<O>(own: *mut u8) {
            // SAFETY: only `drop` calls this, with its box, and nothing uses that after this.
            drop(unsafe { Box::from_raw(own.cast::<O>()) });
        }

        if self.tags() & Self::OWN != 0 {
            free::<O>(self.untagged());
        }
    }
}

impl<S: fmt::Debug, O: fmt::Debug> fmt::Debug for SharedOrOwn<S, O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.get() {
            Either::Shared(shared) => shared.fmt(f),
            Either::Own(own) => own.fmt(f),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::{Either, SharedOrOwn, ThinVec};

    #[test]
    fn a_list_changes_like_a_vec() {
        let element = Rc::new(1);
        let mut list = ThinVec::new();
        for _ in 0..5 {
            list.push(Rc::clone(&element));
        }
        assert_eq!((list.len(), Rc::strong_count(&element)), (5, 6));
        drop(list.change(|list| list.remove(2)));
        list.change(|list| list.reserve_exact(20));
        assert_eq!((list.len(), list.capacity()), (4, 24));
        for _ in 0..8 {
            list.push_all([
                Rc::clone(&element),
                Rc::clone(&element),
                Rc::clone(&element),
            ]);
        }
        assert_eq!((list.len(), Rc::strong_count(&element)), (28, 29));
        drop(list);
        assert_eq!(Rc::strong_count(&element), 1);
    }

    #[test]
    fn a_box_is_freed_and_a_flag_changes_nothing_else() {
        static SHARED: u64 = 7;
        let counted = Rc::new(1);
        let mut either = SharedOrOwn::<u64, Rc<i32>>::shared(&SHARED, false);
        either.set_flag();
        assert!(either.flag() && either.own_mut().is_none());
        assert!(matches!(either.get(), Either::Shared(7)));
        either = SharedOrOwn::own(Box::new(Rc::clone(&counted)), true);
        assert!(either.flag());
        either.set_apart(true);
        either.clear_flag();
        assert!(!either.flag() && either.own_mut().is_some());
        either.replace(SharedOrOwn::shared(&SHARED, true));
        assert_ne!(either.shared_address(), (&raw const SHARED).addr());
        either.set_apart(false);
        assert_eq!(either.shared_address(), (&raw const SHARED).addr());
        assert!(either.flag());
        either = SharedOrOwn::own(Box::new(Rc::clone(&counted)), true);
        assert_eq!(Rc::strong_count(&counted), 2);
        drop(either);
        assert_eq!(Rc::strong_count(&counted), 1);
    }
}

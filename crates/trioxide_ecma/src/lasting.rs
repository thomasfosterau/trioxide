//! What lives as long as the thread it was made on, such as the shapes of objects.
//!
//! That is as long as the program on its main thread. Workers come and go, so what is made on
//! theirs is freed once they have ended.

use std::cell::{Cell, RefCell};

/// A value behind a pointer, and how to free it.
struct Kept {
    pointer: *mut (),
    free: unsafe fn(*mut ()),
}

/// Everything that [`keep`] made on a thread.
pub(crate) struct Lasting(Vec<Kept>);

// SAFETY: who takes them says that their thread uses them no more.
unsafe impl Send for Lasting {}

impl Drop for Lasting {
    fn drop(&mut self) {
        for kept in self.0.drain(..) {
            // SAFETY: the pointer is from a box of the type that `free` is for, and it is in the
            // list once. Nothing uses it anymore, as `take` asks.
            unsafe { (kept.free)(kept.pointer) };
        }
    }
}

thread_local! {
    /// None on a thread that lives as long as the program.
    static KEPT: RefCell<Option<Lasting>> = const { RefCell::new(None) };
}

/// Has this thread remember what it keeps, so that it can be freed.
pub(crate) fn remember() {
    KEPT.set(Some(Lasting(Vec::new())));
}

/// Whether this thread remembers lasting allocations to free them when it ends (true on worker
/// threads, false on the main thread).
#[inline]
pub(crate) fn is_remembering() -> bool {
    KEPT.with_borrow(Option::is_some)
}

/// Keeps a value for as long as the thread lives.
///
/// Only for values whose `Drop` doesn't need the thread they are from: they can be freed on
/// another one.
pub(crate) fn keep<T: 'static>(value: T) -> &'static T {
    /// # Safety
    ///
    /// `pointer` is from a box of a `T`, which nothing uses anymore.
    unsafe fn free<T>(pointer: *mut ()) {
        // SAFETY: as this function asks.
        drop(unsafe { Box::from_raw(pointer.cast::<T>()) });
    }

    let kept: &'static mut T = Box::leak(Box::new(value));
    let pointer = std::ptr::from_mut(kept);
    let _ = KEPT.try_with(|all| {
        if let Some(Lasting(all)) = &mut *all.borrow_mut() {
            all.push(Kept {
                pointer: pointer.cast(),
                free: free::<T>,
            });
        }
    });
    // SAFETY: it was just made, and is only shared from here on.
    unsafe { &*pointer }
}

/// A reference to what a place in the program makes when it first runs, for a `static` of a thread.
///
/// Getting it takes one load and one check, where a `static` made by an expression has its state
/// apart.
#[derive(Debug)]
pub struct Made<T: 'static>(Cell<Option<&'static T>>);

impl<T> Made<T> {
    /// One that holds nothing yet.
    #[expect(clippy::new_without_default, reason = "statics need a constant")]
    #[must_use]
    pub const fn new() -> Self {
        Self(Cell::new(None))
    }

    /// The reference, which `make` makes and [sets](Self::set) if this holds nothing yet.
    #[inline]
    pub fn get_or(&self, make: impl FnOnce(&Self) -> &'static T) -> &'static T {
        match self.0.get() {
            Some(value) => value,
            None => make(self),
        }
    }

    /// Holds `value` from now on.
    #[inline]
    pub fn set(&self, value: &'static T) -> &'static T {
        self.0.set(Some(value));
        value
    }
}

/// Everything this thread keeps, to be freed by dropping it.
///
/// # Safety
///
/// That must not happen before the thread has run its last code that could use any of it, its
/// destructors included.
pub(crate) unsafe fn take() -> Option<Lasting> {
    KEPT.take()
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use super::{keep, remember, take};

    struct Counted(Arc<AtomicUsize>);

    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn values_are_freed_after_their_thread() {
        let freed = Arc::<AtomicUsize>::default();
        let count = freed.clone();
        let thread = std::thread::spawn(move || {
            keep(Counted(count.clone()));
            remember();
            keep(Counted(count.clone()));
            keep(Counted(count));
            // SAFETY: the thread doesn't use them.
            unsafe { take() }
        });
        let kept = thread.join().expect("no panic");
        assert_eq!(freed.load(Ordering::Relaxed), 0);
        drop(kept);
        assert_eq!(freed.load(Ordering::Relaxed), 2, "one was made before");
    }
}

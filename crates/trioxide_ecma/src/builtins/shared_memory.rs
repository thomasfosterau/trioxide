//! Shared Data Blocks (ECMA-262 §6.2.9): the memory of a `SharedArrayBuffer`, which threads can
//! read and write at the same time.
//!
//! Every access is atomic. Those that aren't in the order of `Atomics` are relaxed, which is what
//! the memory model asks of them: an element that is aligned is never seen half written.

use std::{
    alloc::{Layout, alloc_zeroed, dealloc},
    ops::Range,
    ptr::NonNull,
    sync::atomic::{AtomicU8, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering},
};

/// Memory that threads share.
#[derive(Debug)]
pub(crate) struct SharedBlock {
    start: NonNull<u8>,
    layout: Layout,
    /// How much of it the buffer has so far.
    length: AtomicUsize,
}

// SAFETY: its memory is only ever accessed through atomics.
unsafe impl Send for SharedBlock {}
// SAFETY: as above.
unsafe impl Sync for SharedBlock {}

/// Runs code with the atomic type of an element's size.
macro_rules! with_atomic {
    ($size:expr, $atomic:ident => $code:expr) => {
        match $size {
            1 => {
                type $atomic = AtomicU8;
                $code
            }
            2 => {
                type $atomic = AtomicU16;
                $code
            }
            4 => {
                type $atomic = AtomicU32;
                $code
            }
            _ => {
                type $atomic = AtomicU64;
                $code
            }
        }
    };
}

/// An element's bytes, as they are in memory, with zeros after them.
fn padded(bytes: &[u8]) -> [u8; 8] {
    let mut padded = [0; 8];
    padded[..bytes.len()].copy_from_slice(bytes);
    padded
}

fn exact<const N: usize>(bytes: [u8; 8]) -> [u8; N] {
    std::array::from_fn(|index| bytes[index])
}

impl SharedBlock {
    /// Zeros. `None` if there isn't as much memory.
    pub(super) fn new(length: usize, max_length: usize) -> Option<Self> {
        let layout = Layout::from_size_align(max_length.max(1), align_of::<AtomicU64>()).ok()?;
        // SAFETY: the size isn't zero.
        let start = NonNull::new(unsafe { alloc_zeroed(layout) })?;
        Some(Self {
            start,
            layout,
            length: AtomicUsize::new(length),
        })
    }

    pub(super) fn len(&self) -> usize {
        self.length.load(Ordering::SeqCst)
    }

    /// Grows it, unless another thread made it larger than that.
    pub(super) fn grow(&self, length: usize) -> bool {
        length <= self.layout.size() && self.length.fetch_max(length, Ordering::SeqCst) <= length
    }

    /// The place of an element, which has to be in the block.
    fn place(&self, at: usize, size: usize) -> NonNull<u8> {
        assert!(at + size <= self.layout.size(), "checked by the caller");
        // SAFETY: it is in the block.
        unsafe { self.start.add(at) }
    }

    /// `GetValueFromBuffer` of an element of 1, 2, 4 or 8 bytes.
    pub(super) fn load(&self, at: usize, size: usize, ordering: Ordering) -> [u8; 8] {
        let place = self.place(at, size);
        if !at.is_multiple_of(size) {
            let mut bytes = [0; 8];
            for (index, byte) in bytes[..size].iter_mut().enumerate() {
                *byte = self.load(at + index, 1, ordering)[0];
            }
            return bytes;
        }
        with_atomic!(size, Atomic => {
            // SAFETY: it is in the block, aligned, and all accesses are atomic.
            let element = unsafe { place.cast::<Atomic>().as_ref() };
            padded(&element.load(ordering).to_ne_bytes())
        })
    }

    /// `SetValueInBuffer` of an element of 1, 2, 4 or 8 bytes.
    pub(super) fn store(&self, at: usize, size: usize, value: [u8; 8], ordering: Ordering) {
        let place = self.place(at, size);
        if !at.is_multiple_of(size) {
            for (index, &byte) in value[..size].iter().enumerate() {
                self.store(at + index, 1, padded(&[byte]), ordering);
            }
            return;
        }
        match size {
            // SAFETY: it is in the block, aligned, and all accesses are atomic.
            1 => unsafe { place.cast::<AtomicU8>().as_ref() }.store(value[0], ordering),
            // SAFETY: as above.
            2 => unsafe { place.cast::<AtomicU16>().as_ref() }
                .store(u16::from_ne_bytes(exact(value)), ordering),
            // SAFETY: as above.
            4 => unsafe { place.cast::<AtomicU32>().as_ref() }
                .store(u32::from_ne_bytes(exact(value)), ordering),
            // SAFETY: as above.
            _ => unsafe { place.cast::<AtomicU64>().as_ref() }
                .store(u64::from_ne_bytes(value), ordering),
        }
    }

    /// `AtomicReadModifyWrite` of an aligned element. Returns what it was, and `modify` gives
    /// what it becomes, unless it stays.
    pub(super) fn modify(
        &self,
        at: usize,
        size: usize,
        mut modify: impl FnMut([u8; 8]) -> Option<[u8; 8]>,
    ) -> [u8; 8] {
        let place = self.place(at, size);
        assert!(at.is_multiple_of(size), "elements of arrays are aligned");
        with_atomic!(size, Atomic => {
            // SAFETY: it is in the block, aligned, and all accesses are atomic.
            let element = unsafe { place.cast::<Atomic>().as_ref() };
            let mut old = element.load(Ordering::SeqCst);
            loop {
                let bytes = old.to_ne_bytes();
                let Some(new) = modify(padded(&bytes)) else {
                    return padded(&bytes);
                };
                let new = FromBytes::from_bytes(exact(new));
                match element.compare_exchange_weak(old, new, Ordering::SeqCst, Ordering::SeqCst) {
                    Ok(_) => return padded(&bytes),
                    Err(now) => old = now,
                }
            }
        })
    }

    /// A copy of a part of it.
    pub(super) fn read(&self, range: Range<usize>) -> Vec<u8> {
        range
            .map(|at| self.load(at, 1, Ordering::Relaxed)[0])
            .collect()
    }

    /// Stores bytes one by one.
    pub(super) fn write(&self, start: usize, bytes: &[u8]) {
        for (index, &byte) in bytes.iter().enumerate() {
            self.store(start + index, 1, padded(&[byte]), Ordering::Relaxed);
        }
    }

    /// Stores the bytes that changed, so that what other threads wrote next to them stays.
    pub(super) fn write_changed(&self, start: usize, before: &[u8], after: &[u8]) {
        for (index, (old, &new)) in before.iter().zip(after).enumerate() {
            if *old != new {
                self.store(start + index, 1, padded(&[new]), Ordering::Relaxed);
            }
        }
    }
}

/// An integer of these bytes, as they are in memory.
trait FromBytes<const N: usize> {
    fn from_bytes(bytes: [u8; N]) -> Self;
}

macro_rules! from_bytes {
    ($($integer:ident)*) => {
        $(impl FromBytes<{ size_of::<$integer>() }> for $integer {
            fn from_bytes(bytes: [u8; size_of::<Self>()]) -> Self {
                Self::from_ne_bytes(bytes)
            }
        })*
    };
}

from_bytes!(u8 u16 u32 u64);

impl Drop for SharedBlock {
    fn drop(&mut self) {
        // SAFETY: it was allocated with this layout, and nothing refers to it any more.
        unsafe { dealloc(self.start.as_ptr(), self.layout) };
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn threads_add_to_the_same_element() {
        let block = Arc::new(SharedBlock::new(16, 16).expect("memory"));
        let add = |bytes: [u8; 8]| Some((u64::from_le_bytes(bytes) + 1).to_le_bytes());
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..10_000 {
                        block.modify(4, 4, add);
                    }
                });
            }
        });
        let bytes = block.load(4, 4, Ordering::SeqCst);
        assert_eq!(u64::from_le_bytes(bytes), 40_000);
        assert_eq!(block.read(0..4), [0; 4], "its neighbours stay");
    }

    #[test]
    fn unaligned_elements() {
        let block = SharedBlock::new(9, 9).expect("memory");
        block.store(1, 8, [1, 2, 3, 4, 5, 6, 7, 8], Ordering::Relaxed);
        assert_eq!(block.read(0..9), [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(block.load(3, 2, Ordering::Relaxed)[..2], [3, 4]);
    }
}

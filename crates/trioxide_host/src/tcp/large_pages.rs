//! The program's code on large pages, for servers on Linux.
//!
//! A request of a large program runs code from many places. In pages of 4 KiB that is more than the
//! processor remembers the addresses of, and looking them up again takes about a tenth of the time
//! of a small request. So a program that starts to listen moves its code, once, to pages of 2 MiB.
//! Linux only uses those for memory that belongs to no file, so this makes a copy and puts it where
//! the code was. Programs that end soon wouldn't make up for the time that takes.

use std::{env, ffi::c_void, fs, ptr, sync::Once};

use rustix::{
    io,
    mm::{self, Advice, MapFlags, MprotectFlags, MremapFlags, ProtFlags},
};

/// Leaves the code where it is if it is `0`, for profilers, which know functions by the file that
/// their addresses are mapped from.
const VARIABLE: &str = "TRIOXIDE_LARGE_PAGES";

const LARGE: usize = 2 << 20;

/// Moves the program's code to large pages, the first time, if the system has them.
pub(super) fn use_large_pages() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if env::var_os(VARIABLE).is_some_and(|value| value == "0") || !has_large_pages() {
            return;
        }
        if let Some((start, len)) = code(LARGE) {
            // Without them the program is only slower.
            // SAFETY: that is code of the program, which nothing changes.
            let _ = unsafe { move_code(start, len, LARGE) };
        }
    });
}

/// Whether a program can ask for large pages of the size that this knows.
fn has_large_pages() -> bool {
    let setting = |name| fs::read_to_string(format!("/sys/kernel/mm/transparent_hugepage/{name}"));
    setting("enabled").is_ok_and(|modes| !modes.contains("[never]"))
        && setting("hpage_pmd_size").is_ok_and(|size| size.trim().parse() == Ok(LARGE))
}

/// Where the whole pages of `size` in the program's code start, and their length.
fn code(size: usize) -> Option<(usize, usize)> {
    let own = use_large_pages as fn() as usize;
    let maps = fs::read_to_string("/proc/self/maps").ok()?;
    maps.lines().find_map(|line| {
        let (range, rest) = line.split_once(' ')?;
        let (start, end) = range.split_once('-')?;
        let start = usize::from_str_radix(start, 16).ok()?;
        let end = usize::from_str_radix(end, 16).ok()?;
        if !(start..end).contains(&own) || !rest.starts_with("r-xp") {
            return None;
        }
        let first = start.next_multiple_of(size);
        let len = end.checked_sub(first)? / size * size;
        (len > 0).then_some((first, len))
    })
}

/// Puts a copy of `len` bytes of code at `start` in their place.
///
/// # Safety
///
/// They are whole pages of `size`, all code, and nothing changes them.
unsafe fn move_code(start: usize, len: usize, size: usize) -> io::Result<()> {
    let code = ptr::with_exposed_provenance_mut::<c_void>(start);
    // One more, as the copy has to start at a multiple of the size too.
    let space = len + size;
    // SAFETY: this is new memory. The copy is only written before it is in use, and other threads
    // that run the code meanwhile wait in the system until it is back.
    unsafe {
        let writable = ProtFlags::READ | ProtFlags::WRITE;
        let memory = mm::mmap_anonymous(ptr::null_mut(), space, writable, MapFlags::PRIVATE)?;
        let before = memory.addr().next_multiple_of(size) - memory.addr();
        let copy = memory.byte_add(before);
        let moved = mm::madvise(copy, len, Advice::LinuxHugepage).and_then(|()| {
            ptr::copy_nonoverlapping(code.cast::<u8>(), copy.cast::<u8>(), len);
            mm::mprotect(copy, len, MprotectFlags::READ | MprotectFlags::EXEC)?;
            mm::mremap_fixed(copy, len, len, MremapFlags::MAYMOVE, code)
        });
        if moved.is_err() {
            return mm::munmap(memory, space);
        }
        // What was around the copy.
        if before > 0 {
            mm::munmap(memory, before)?;
        }
        mm::munmap(copy.byte_add(len), size - before)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        hint::black_box,
        sync::atomic::{AtomicBool, Ordering},
        thread,
    };

    use super::*;

    const PAGE: usize = 1 << 12;

    /// The file that this code is mapped from, or nothing.
    fn file_of_code() -> String {
        let own = use_large_pages as fn() as usize;
        let maps = fs::read_to_string("/proc/self/maps").unwrap();
        let line = maps.lines().find(|line| {
            let (range, _) = line.split_once(' ').unwrap();
            let (start, end) = range.split_once('-').unwrap();
            let [start, end] = [start, end].map(|at| usize::from_str_radix(at, 16).unwrap());
            (start..end).contains(&own)
        });
        line.unwrap().split_whitespace().skip(5).collect()
    }

    /// The tests have too little code for a large page, so this moves it to small ones.
    #[test]
    fn code_moves_while_threads_run_it() {
        let own = use_large_pages as fn() as usize;
        let (start, len) = code(PAGE).unwrap();
        assert!((start..start + len).contains(&own));
        assert_ne!(file_of_code(), "");
        let has_moved = AtomicBool::new(false);
        thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    while !has_moved.load(Ordering::Relaxed) {
                        assert_eq!(black_box(12.5_f64).to_string(), "12.5");
                    }
                });
            }
            // SAFETY: nothing changes the code of the tests.
            unsafe { move_code(start, len, PAGE) }.unwrap();
            has_moved.store(true, Ordering::Relaxed);
        });
        assert_eq!(file_of_code(), "");
        assert_eq!(black_box(12.5_f64).to_string(), "12.5");
    }
}

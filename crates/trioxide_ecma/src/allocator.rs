//! The memory of compiled programs, in Rust alone.
//!
//! Programs create and free small objects all the time. Blocks of up to [`LARGEST`] bytes come
//! from pages of blocks of one size, and everything else from the system. The design is
//! mimalloc's, made smaller:
//!
//! - Each thread has a [`Heap`] of [`Page`]s, so allocating takes no lock. It allocates from one
//!   page of a size until that is full, so that objects made one after another are close together
//!   even when their memory has been used before.
//! - A page is aligned to its size, so a block's address leads to it. Each page has its own list
//!   of free blocks. A page whose blocks are all free can become one of another size.
//! - A block that another thread frees goes to a second list of its page, and the page to a list
//!   of the heap, which the heap's thread looks at when it needs memory.
//! - When a thread ends, its heap waits for the next thread that starts.
//!
//! Pages are used again, and what a program is done with goes back to the system: once all pages of
//! a [`Region`] are empty and there are many more empty ones than the program is likely to need soon.
//!
//! On Linux, chunks and large blocks ask the system for [large pages](prefer_large_pages), as
//! programs follow references all over their memory.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::{Cell, UnsafeCell},
    hint, ptr,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering},
    thread,
};

/// Sizes are rounded up to multiples of this, which is also how blocks are aligned.
const GRANULE: usize = 16;
/// The size of the largest block that comes from a page.
const LARGEST: usize = 1024;
const CLASSES: usize = LARGEST / GRANULE;
const PAGE: usize = 64 * 1024;
/// How much of a page is made into free blocks at a time, so that the rest isn't touched.
const EXTENT: usize = 4096;
/// The memory taken from the system at a time, and what it is aligned to. The more there is, the
/// more is taken, up to [`LARGEST_CHUNK`].
const CHUNK: usize = if cfg!(target_os = "linux") {
    2 * LARGE_PAGE
} else {
    1024 * 1024
};
const CHUNK_ALIGN: usize = if cfg!(target_os = "linux") {
    LARGE_PAGE
} else {
    PAGE
};
const LARGEST_CHUNK: usize = 8 * CHUNK;
/// The size of the system's large pages.
const LARGE_PAGE: usize = 2 * 1024 * 1024;
/// What memory goes back to the system in.
const REGION: usize = if cfg!(target_os = "linux") {
    LARGE_PAGE
} else {
    CHUNK
};
const REGION_PAGES: usize = REGION / PAGE;
/// How many empty pages all threads keep at least, and which part of those in use. Getting memory
/// from the system again takes a while, and many programs free much and soon need as much again.
const LEAST_KEPT: usize = 8 * 1024 * 1024 / PAGE;
const KEPT_PART: usize = 2;
/// Blocks of this size have at least one large page in them.
const LARGE_BLOCK: usize = 2 * LARGE_PAGE;
/// How many empty pages a heap keeps for itself.
const KEPT_PAGES: usize = 16;

/// Gives a region back to the system, which has it filled with zeros when something next uses it.
/// Returns whether that worked.
fn release(start: *mut u8) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::{c_int, c_void};

        unsafe extern "C" {
            fn madvise(start: *mut c_void, size: usize, advice: c_int) -> c_int;
        }
        const MADV_DONTNEED: c_int = 4;

        // SAFETY: the region is aligned to the system's pages, and nothing in it is in use.
        unsafe { madvise(start.cast(), REGION, MADV_DONTNEED) == 0 }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = start;
        false
    }
}

/// Asks Linux for large pages where whole ones fit in a block. The processor remembers the addresses
/// of only so many pages, and looking up others takes about as long as reading memory does. If
/// there are none, the block has small ones. If it is in use already, the system copies it.
#[cfg_attr(
    not(target_os = "linux"),
    expect(clippy::missing_const_for_fn, reason = "it does something on Linux")
)]
fn prefer_large_pages(block: *mut u8, size: usize, is_in_use: bool) {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::{c_int, c_void};

        unsafe extern "C" {
            fn madvise(start: *mut c_void, size: usize, advice: c_int) -> c_int;
        }
        const MADV_HUGEPAGE: c_int = 14;
        /// Since Linux 6.1. Before, the system does it later.
        const MADV_COLLAPSE: c_int = 25;

        let before = block.addr().next_multiple_of(LARGE_PAGE) - block.addr();
        let size = size.saturating_sub(before) / LARGE_PAGE * LARGE_PAGE;
        if size > 0 {
            // SAFETY: the range is in the block, and the advice doesn't change what is in it.
            unsafe {
                let start = block.add(before).cast();
                madvise(start, size, MADV_HUGEPAGE);
                if is_in_use {
                    madvise(start, size, MADV_COLLAPSE);
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (block, size, is_in_use);
}

const fn size_of_class(class: usize) -> usize {
    (class + 1) * GRANULE
}

/// The class of blocks that fit a layout, unless it is the system's.
#[inline]
const fn class_of(layout: Layout) -> Option<usize> {
    if layout.size() <= LARGEST && layout.align() <= GRANULE {
        // Layouts of nothing aren't allocated.
        Some(layout.size().saturating_sub(1) / GRANULE)
    } else {
        None
    }
}

/// A free block.
struct Block {
    next: *mut Block,
}

/// The start of a page. Its blocks follow.
///
/// Only the thread of its heap uses it, except for what is said to be shared.
struct Page {
    free: Cell<*mut Block>,
    /// Blocks that are allocated, or that other threads have freed and `free` doesn't have yet.
    used: Cell<usize>,
    /// The offset of the part that hasn't been made into blocks.
    unused: Cell<usize>,
    class: Cell<usize>,
    /// Shared, and constant while any block is allocated.
    heap: Cell<*const Heap>,
    /// Whether it is on its heap's list of pages to allocate from.
    is_listed: Cell<bool>,
    next: Cell<*mut Page>,
    previous: Cell<*mut Page>,
    /// Shared: the blocks that other threads have freed.
    freed_elsewhere: AtomicPtr<Block>,
    /// Shared: the next of the heap's `pages_freed_elsewhere`.
    next_freed_elsewhere: Cell<*mut Page>,
    /// Constant.
    region: *mut Region,
}

/// A part of a chunk. It isn't in the memory that it is about, so that can go back to the system.
struct Region {
    start: *mut u8,
    /// Its pages in the pool.
    pages: *mut Page,
    len: usize,
    next: *mut Region,
    previous: *mut Region,
}

/// Regions that have the same state.
struct RegionList(*mut Region);

impl RegionList {
    /// # Safety
    ///
    /// The region is on no list, and no one else's.
    unsafe fn push(&mut self, region: *mut Region) {
        // SAFETY: the pool has all regions, and they are never freed.
        unsafe {
            (*region).previous = ptr::null_mut();
            (*region).next = self.0;
            if let Some(next) = self.0.as_mut() {
                next.previous = region;
            }
        }
        self.0 = region;
    }

    /// # Safety
    ///
    /// The region is on this list.
    unsafe fn remove(&mut self, region: *mut Region) {
        // SAFETY: as in `push`.
        unsafe {
            let (previous, next) = ((*region).previous, (*region).next);
            match previous.as_mut() {
                Some(previous) => previous.next = next,
                None => self.0 = next,
            }
            if let Some(next) = next.as_mut() {
                next.previous = previous;
            }
        }
    }
}

/// Where a page's blocks start. That is where the processor's cache lines do too, so blocks of 64
/// and 128 bytes are in as few as possible.
const HEADER: usize = size_of::<Page>().next_multiple_of(64);

const _: () = assert!(size_of::<Block>() <= GRANULE);

/// A list of pages with a free block, of one class.
struct PageList {
    /// The one to allocate from, or [`NO_PAGE`].
    first: Cell<*mut Page>,
    last: Cell<*mut Page>,
}

/// What a thread allocates from. Heaps are never freed, but outlive their threads.
struct Heap {
    lists: [PageList; CLASSES],
    /// Pages without blocks, up to [`KEPT_PAGES`].
    empty: Cell<*mut Page>,
    empty_len: Cell<usize>,
    /// How many pages of each class have a block.
    pages: [Cell<usize>; CLASSES],
    /// The bytes of the system's blocks that this heap's thread has, less those it has freed for
    /// others.
    large: Cell<isize>,
    /// Shared: pages where another thread has freed a block since this heap last looked.
    pages_freed_elsewhere: AtomicPtr<Page>,
    /// The next heap without a thread.
    next: Cell<*mut Heap>,
}

/// A page that is always full, which spares lists without a page a check.
struct NoPage(Page);

// SAFETY: nothing writes to it, as nothing is allocated from it.
unsafe impl Sync for NoPage {}

static NO_PAGE: NoPage = NoPage(Page::new(ptr::null_mut()));

const fn no_page() -> *mut Page {
    (&raw const NO_PAGE.0).cast_mut()
}

/// What threads share. `std`'s mutexes may allocate, so this has a lock of its own.
struct Shared {
    is_locked: AtomicBool,
    pool: UnsafeCell<Pool>,
}

struct Pool {
    /// Regions with empty pages, but not only such.
    partial: RegionList,
    /// Regions of which all pages are empty.
    empty: RegionList,
    /// Regions that are as the system gives them, which take no memory.
    untouched: RegionList,
    /// The region that is being made into pages, and how many of them are left.
    current: *mut Region,
    current_len: usize,
    /// How many pages there are, and how many of those the pool has.
    pages: usize,
    empty_pages: usize,
    first_chunk: *mut u8,
    /// The size of all chunks.
    taken: usize,
    /// Heaps without a thread.
    heaps: *mut Heap,
}

// SAFETY: `with` gives one thread at a time the pool, and what it leads to is no one else's.
unsafe impl Sync for Shared {}

static SHARED: Shared = Shared {
    is_locked: AtomicBool::new(false),
    pool: UnsafeCell::new(Pool {
        partial: RegionList(ptr::null_mut()),
        empty: RegionList(ptr::null_mut()),
        untouched: RegionList(ptr::null_mut()),
        current: ptr::null_mut(),
        current_len: 0,
        pages: 0,
        empty_pages: 0,
        first_chunk: ptr::null_mut(),
        taken: 0,
        heaps: ptr::null_mut(),
    }),
};

thread_local! {
    // Without a destructor, so it can be used for as long as the thread runs.
    static HEAP: Cell<*const Heap> = const { Cell::new(ptr::null()) };
    static AT_EXIT: AtExit = const { AtExit };
}

/// Gives up a thread's heap when it ends.
struct AtExit;

impl Drop for AtExit {
    fn drop(&mut self) {
        let heap = HEAP.replace(ptr::null());
        // SAFETY: heaps are never freed.
        if let Some(heap) = unsafe { heap.as_ref() } {
            heap.give_up();
        }
    }
}

impl Shared {
    /// Runs `change` while no other thread uses the pool. It must not allocate or panic.
    fn with<R>(&self, change: impl FnOnce(&mut Pool) -> R) -> R {
        let mut attempts = 0_u32;
        while self
            .is_locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            attempts += 1;
            if attempts.is_multiple_of(64) {
                thread::yield_now();
            } else {
                hint::spin_loop();
            }
        }
        // SAFETY: only the thread with the lock gets here.
        let result = change(unsafe { &mut *self.pool.get() });
        self.is_locked.store(false, Ordering::Release);
        result
    }
}

impl Pool {
    /// Memory for a page, or null if the system has none.
    fn take_page(&mut self) -> *mut Page {
        // SAFETY: regions are never freed, and only the pool uses them. Pages in the pool are no one
        // else's.
        unsafe {
            // Those that are all empty come last, so that they stay that way.
            let is_partial = !self.partial.0.is_null();
            let region = if is_partial {
                self.partial.0
            } else {
                self.empty.0
            };
            if let Some(from) = region.as_mut() {
                let page = from.pages;
                from.pages = (*page).next.get();
                from.len -= 1;
                self.empty_pages -= 1;
                if !is_partial {
                    self.empty.remove(region);
                    self.partial.push(region);
                } else if from.len == 0 {
                    self.partial.remove(region);
                }
                return page;
            }
            if self.current_len == 0 {
                if self.untouched.0.is_null() && !self.add_chunk() {
                    return ptr::null_mut();
                }
                self.current = self.untouched.0;
                self.untouched.remove(self.current);
                self.current_len = REGION_PAGES;
            }
            let start = (*self.current).start;
            let page = start.add((REGION_PAGES - self.current_len) * PAGE).cast();
            self.current_len -= 1;
            self.pages += 1;
            // The memory is no one else's, large enough, and aligned to `PAGE`.
            ptr::write(page, Page::new(self.current));
            page
        }
    }

    /// Gets memory from the system, if it has any.
    fn add_chunk(&mut self) -> bool {
        // Always a power of two.
        let size = self.taken.clamp(CHUNK, LARGEST_CHUNK);
        let count = size / REGION;
        let (Ok(layout), Ok(regions_layout)) = (
            Layout::from_size_align(size, CHUNK_ALIGN),
            Layout::array::<Region>(count),
        ) else {
            return false;
        };
        // SAFETY: the sizes aren't zero, and a chunk is a multiple of `REGION`.
        unsafe {
            let regions: *mut Region = System.alloc(regions_layout).cast();
            if regions.is_null() {
                return false;
            }
            let chunk = System.alloc(layout);
            if chunk.is_null() {
                System.dealloc(regions.cast(), regions_layout);
                return false;
            }
            // Clearing large pages takes a while, so programs that need only one chunk get none.
            if self.taken == 0 {
                self.first_chunk = chunk;
            } else {
                if self.taken == CHUNK {
                    prefer_large_pages(self.first_chunk, CHUNK, true);
                }
                prefer_large_pages(chunk, size, false);
            }
            self.taken += size;
            // The first is used first.
            for index in (0..count).rev() {
                let region = regions.add(index);
                region.write(Region {
                    start: chunk.add(index * REGION),
                    pages: ptr::null_mut(),
                    len: 0,
                    next: ptr::null_mut(),
                    previous: ptr::null_mut(),
                });
                self.untouched.push(region);
            }
        }
        true
    }

    /// Takes an empty page back.
    ///
    /// # Safety
    ///
    /// The caller has the page, which is on no list, and gives it up.
    unsafe fn put_page(&mut self, page: *mut Page) {
        // SAFETY: as in `take_page`.
        unsafe {
            let region = (*page).region;
            let to = &mut *region;
            (*page).next.set(to.pages);
            to.pages = page;
            to.len += 1;
            self.empty_pages += 1;
            if to.len == 1 {
                self.partial.push(region);
            }
            if to.len < REGION_PAGES {
                return;
            }
            self.partial.remove(region);
            self.empty.push(region);
            loop {
                let used = self.pages - self.empty_pages;
                let kept = (used / KEPT_PART).max(LEAST_KEPT);
                let region = self.empty.0;
                if region.is_null()
                    || self.empty_pages < kept + REGION_PAGES
                    || !release((*region).start)
                {
                    return;
                }
                self.empty.remove(region);
                (*region).pages = ptr::null_mut();
                (*region).len = 0;
                self.pages -= REGION_PAGES;
                self.empty_pages -= REGION_PAGES;
                self.untouched.push(region);
            }
        }
    }
}

impl Page {
    const fn new(region: *mut Region) -> Self {
        Self {
            free: Cell::new(ptr::null_mut()),
            used: Cell::new(0),
            unused: Cell::new(PAGE),
            class: Cell::new(0),
            heap: Cell::new(ptr::null()),
            is_listed: Cell::new(false),
            next: Cell::new(ptr::null_mut()),
            previous: Cell::new(ptr::null_mut()),
            freed_elsewhere: AtomicPtr::new(ptr::null_mut()),
            next_freed_elsewhere: Cell::new(ptr::null_mut()),
            region,
        }
    }

    /// The page of a block.
    ///
    /// # Safety
    ///
    /// The block came from a page, and is allocated for as long as the result is used, or the
    /// page is the calling thread's.
    #[inline]
    unsafe fn of<'a>(block: *mut Block) -> &'a Self {
        // SAFETY: pages are aligned to their size, and never freed.
        unsafe { &*block.map_addr(|address| address & !(PAGE - 1)).cast() }
    }

    /// Makes more free blocks, if there is room for any.
    fn extend(&self) {
        let size = size_of_class(self.class.get());
        let start = self.unused.get();
        let count = ((PAGE - start) / size).min((EXTENT / size).max(1));
        let page = ptr::from_ref(self).cast_mut().cast::<Block>();
        let mut next = self.free.get();
        for index in (0..count).rev() {
            // SAFETY: the page has room for `count` blocks here, which nothing refers to.
            unsafe {
                let block = page.byte_add(start + index * size);
                (*block).next = next;
                next = block;
            }
        }
        self.free.set(next);
        self.unused.set(start + count * size);
    }

    /// Adds the blocks other threads have freed to the page's own.
    fn collect(&self) {
        let mut block = self
            .freed_elsewhere
            .swap(ptr::null_mut(), Ordering::Acquire);
        while !block.is_null() {
            // SAFETY: the threads that freed the blocks gave them to this list.
            unsafe {
                let next = (*block).next;
                (*block).next = self.free.get();
                self.free.set(block);
                block = next;
            }
            self.used.set(self.used.get() - 1);
        }
    }

    /// Frees a block of a page whose heap isn't the thread's.
    ///
    /// # Safety
    ///
    /// `block` is a block of this page that nothing refers to.
    #[cold]
    unsafe fn free_elsewhere(&self, block: *mut Block) {
        // Read first: once the block is on the list, the page may be used for something else.
        let heap = self.heap.get();
        let mut first = self.freed_elsewhere.load(Ordering::Relaxed);
        loop {
            // SAFETY: the caller gives this the block.
            unsafe { (*block).next = first };
            match self.freed_elsewhere.compare_exchange_weak(
                first,
                block,
                Ordering::Release,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(now) => first = now,
            }
        }
        if !first.is_null() {
            return;
        }
        // The heap only looks at pages on its list, so until this is there the page stays.
        // SAFETY: a page with an allocated block has a heap, and heaps are never freed.
        let pages = unsafe { &(*heap).pages_freed_elsewhere };
        let page = ptr::from_ref(self).cast_mut();
        let mut next = pages.load(Ordering::Relaxed);
        loop {
            self.next_freed_elsewhere.set(next);
            match pages.compare_exchange_weak(next, page, Ordering::Release, Ordering::Relaxed) {
                Ok(_) => return,
                Err(now) => next = now,
            }
        }
    }
}

// Every page a heap leads to is its own, and never freed.
impl Heap {
    const fn new() -> Self {
        Self {
            lists: [const {
                PageList {
                    first: Cell::new(no_page()),
                    last: Cell::new(ptr::null_mut()),
                }
            }; CLASSES],
            empty: Cell::new(ptr::null_mut()),
            empty_len: Cell::new(0),
            pages: [const { Cell::new(0) }; CLASSES],
            large: Cell::new(0),
            pages_freed_elsewhere: AtomicPtr::new(ptr::null_mut()),
            next: Cell::new(ptr::null_mut()),
        }
    }

    /// Takes a heap no thread has, or makes one, unless the system has no memory.
    fn take<'a>() -> Option<&'a Self> {
        SHARED.with(|pool| {
            let mut heap = pool.heaps;
            // SAFETY: heaps in the pool are no one else's, and never freed. A new one is
            // written before it is used.
            unsafe {
                if heap.is_null() {
                    heap = System.alloc(Layout::new::<Self>()).cast();
                    if heap.is_null() {
                        return None;
                    }
                    ptr::write(heap, Self::new());
                } else {
                    pool.heaps = (*heap).next.get();
                }
                Some(&*heap)
            }
        })
    }

    #[inline]
    fn allocate(&self, class: usize) -> *mut u8 {
        // SAFETY: the list has a page of this heap, or `NO_PAGE`.
        let page = unsafe { &*self.lists[class].first.get() };
        let block = page.free.get();
        if block.is_null() {
            return self.allocate_slowly(class);
        }
        // SAFETY: the block is free.
        page.free.set(unsafe { (*block).next });
        page.used.set(page.used.get() + 1);
        block.cast()
    }

    /// # Safety
    ///
    /// `block` is a block of `page`, one of this heap's, that nothing refers to.
    #[inline]
    unsafe fn free(&self, page: &Page, block: *mut Block) {
        // SAFETY: the caller gives this the block.
        unsafe { (*block).next = page.free.get() };
        page.free.set(block);
        let used = page.used.get() - 1;
        page.used.set(used);
        if used == 0 || !page.is_listed.get() {
            self.put(page);
        }
    }

    /// Allocates a block when the first page of the class has none.
    #[cold]
    #[inline(never)]
    fn allocate_slowly(&self, class: usize) -> *mut u8 {
        let list = &self.lists[class];
        let mut has_collected = false;
        loop {
            let first = list.first.get();
            if first == no_page() {
                if !has_collected {
                    has_collected = true;
                    self.collect();
                } else if !self.add_page(class) {
                    return ptr::null_mut();
                }
                continue;
            }
            // SAFETY: as in `allocate`.
            let page = unsafe { &*first };
            if page.free.get().is_null() {
                page.extend();
            }
            if !page.free.get().is_null() {
                return self.allocate(class);
            }
            self.unlist(page);
        }
    }

    /// Takes in the blocks other threads have freed.
    fn collect(&self) {
        let mut page = self
            .pages_freed_elsewhere
            .swap(ptr::null_mut(), Ordering::Acquire);
        // SAFETY: the list has pages of this heap.
        while let Some(current) = unsafe { page.as_ref() } {
            // Read first: once the blocks are taken, the page can be added to the list again.
            page = current.next_freed_elsewhere.get();
            current.collect();
            self.put(current);
        }
    }

    /// Puts a page where it belongs after blocks of it were freed.
    #[cold]
    #[inline(never)]
    fn put(&self, page: &Page) {
        let list = &self.lists[page.class.get()];
        if page.used.get() > 0 {
            if !page.is_listed.get() {
                self.list(page);
            }
        } else if list.first.get().cast_const() != page {
            // The first one stays, as a program that frees its last object may make another.
            if page.is_listed.get() {
                self.unlist(page);
            }
            self.keep(page);
        }
    }

    /// Adds a page to the end of its list, so that more of its blocks are free when it is used.
    fn list(&self, page: &Page) {
        let list = &self.lists[page.class.get()];
        let this = ptr::from_ref(page).cast_mut();
        let last = list.last.replace(this);
        page.previous.set(last);
        page.next.set(ptr::null_mut());
        page.is_listed.set(true);
        // SAFETY: the list has pages of this heap.
        match unsafe { last.as_ref() } {
            Some(last) => last.next.set(this),
            None => list.first.set(this),
        }
    }

    fn unlist(&self, page: &Page) {
        let list = &self.lists[page.class.get()];
        let (previous, next) = (page.previous.get(), page.next.get());
        page.is_listed.set(false);
        // SAFETY: the list has pages of this heap.
        unsafe {
            match previous.as_ref() {
                Some(previous) => previous.next.set(next),
                None if next.is_null() => list.first.set(no_page()),
                None => list.first.set(next),
            }
            match next.as_ref() {
                Some(next) => next.previous.set(previous),
                None => list.last.set(previous),
            }
        }
    }

    /// Keeps an empty page. If there are enough, it gives all of them to every thread, as the ones it
    /// kept first may be all that is left of their regions.
    fn keep(&self, page: &Page) {
        let pages = &self.pages[page.class.get()];
        pages.set(pages.get() - 1);
        if self.empty_len.get() == KEPT_PAGES {
            self.give_empty_pages();
        }
        let this = ptr::from_ref(page).cast_mut();
        page.next.set(self.empty.replace(this));
        self.empty_len.set(self.empty_len.get() + 1);
    }

    fn give_empty_pages(&self) {
        self.empty_len.set(0);
        let mut page = self.empty.replace(ptr::null_mut());
        SHARED.with(|pool| {
            // SAFETY: the pages are this heap's, and on no list anymore.
            unsafe {
                while let Some(current) = page.as_ref() {
                    let next = current.next.get();
                    pool.put_page(page);
                    page = next;
                }
            }
        });
    }

    /// Adds an empty page to a list that has none, unless the system has no memory.
    fn add_page(&self, class: usize) -> bool {
        let mut page = self.empty.get();
        if page.is_null() {
            page = SHARED.with(Pool::take_page);
        } else {
            // SAFETY: the list has pages of this heap.
            self.empty.set(unsafe { (*page).next.get() });
            self.empty_len.set(self.empty_len.get() - 1);
        }
        // SAFETY: the page is this heap's now.
        let Some(page) = (unsafe { page.as_ref() }) else {
            return false;
        };
        self.pages[class].set(self.pages[class].get() + 1);
        page.class.set(class);
        page.heap.set(self);
        page.free.set(ptr::null_mut());
        page.unused.set(HEADER);
        self.list(page);
        true
    }

    fn usage(&self) -> MemoryUsage {
        self.collect();
        let large = usize::try_from(self.large.get()).unwrap_or(0);
        let mut usage = MemoryUsage {
            total: self.empty_len.get() * PAGE + large,
            used: large,
        };
        for (class, list) in self.lists.iter().enumerate() {
            let pages = self.pages[class].get();
            let mut blocks = pages * ((PAGE - HEADER) / size_of_class(class));
            // Pages that aren't listed are full.
            let mut page = list.first.get();
            // SAFETY: the list has pages of this heap, or `NO_PAGE`.
            while let Some(current) = unsafe { page.as_ref() }.filter(|it| it.is_listed.get()) {
                blocks -= (PAGE - HEADER) / size_of_class(class) - current.used.get();
                page = current.next.get();
            }
            usage.total += pages * PAGE;
            usage.used += blocks * size_of_class(class);
        }
        usage
    }

    /// Leaves the heap to another thread, and its empty pages to all.
    fn give_up(&self) {
        self.collect();
        self.large.set(0);
        for list in &self.lists {
            // SAFETY: the list has a page of this heap, or `NO_PAGE`.
            let page = unsafe { &*list.first.get() };
            if page.is_listed.get() && page.used.get() == 0 {
                self.unlist(page);
                self.keep(page);
            }
        }
        self.give_empty_pages();
        SHARED.with(|pool| {
            self.next.set(pool.heaps);
            pool.heaps = ptr::from_ref(self).cast_mut();
        });
    }
}

/// Allocates on a thread that has no heap: it is starting or ending.
#[cold]
#[inline(never)]
fn allocate_without_heap(class: usize) -> *mut u8 {
    let Some(heap) = Heap::take() else {
        return ptr::null_mut();
    };
    // `HEAP` has no destructor, so another variable's gives the heap up.
    if AT_EXIT.try_with(|_| ()).is_ok() {
        HEAP.set(heap);
        return heap.allocate(class);
    }
    let block = heap.allocate(class);
    heap.give_up();
    block
}

/// The memory of a thread, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryUsage {
    /// What the thread has from the system for its objects.
    pub total: usize,
    /// The part of `total` that objects are in.
    pub used: usize,
}

/// How much memory the objects of this thread take. Zero before it has any.
#[must_use]
pub fn memory_usage() -> MemoryUsage {
    // SAFETY: heaps are never freed, and this one is the thread's.
    let heap = unsafe { HEAP.get().as_ref() };
    heap.map(Heap::usage).unwrap_or_default()
}

/// Counts a block of the system's that this thread has got (or freed, if it's negative).
#[inline]
fn count_large(size: isize) {
    // SAFETY: as in `memory_usage`.
    if let Some(heap) = unsafe { HEAP.get().as_ref() } {
        heap.large.set(heap.large.get() + size);
    }
}

/// The allocator of compiled programs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Allocator;

// SAFETY: a small block is `size_of_class` bytes, at least as many as its layout asks for,
// aligned to `GRANULE`, and on no list between `alloc` and `dealloc`. Whether a block is small
// depends only on its layout, which is the same for both. Other blocks are the system's.
unsafe impl GlobalAlloc for Allocator {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(class) = class_of(layout) else {
            count_large(layout.size().cast_signed());
            // SAFETY: as the caller says.
            let block = unsafe { System.alloc(layout) };
            if layout.size() >= LARGE_BLOCK && !block.is_null() {
                prefer_large_pages(block, layout.size(), false);
            }
            return block;
        };
        // SAFETY: heaps are never freed, and this one is the thread's.
        match unsafe { HEAP.get().as_ref() } {
            Some(heap) => heap.allocate(class),
            None => allocate_without_heap(class),
        }
    }

    #[inline]
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if class_of(layout).is_none() {
            count_large(-layout.size().cast_signed());
            // SAFETY: as the caller says.
            unsafe { System.dealloc(block, layout) };
            return;
        }
        // SAFETY: the caller got the block with this layout, so from a page, and is done with it.
        // The page is this thread's if its heap is.
        unsafe {
            let block = block.cast();
            let page = Page::of(block);
            let heap = page.heap.get();
            // A page with a block has a heap, so this is false for a thread without one.
            if ptr::eq(HEAP.get(), heap) {
                (*heap).free(page, block);
            } else {
                page.free_elsewhere(block);
            }
        }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if class_of(layout).is_none() {
            count_large(layout.size().cast_signed());
            // This has small pages, as a program may use only a little of it.
            // SAFETY: as the caller says.
            return unsafe { System.alloc_zeroed(layout) };
        }
        // SAFETY: as the caller says, and the block has at least `layout.size()` bytes.
        unsafe {
            let block = self.alloc(layout);
            if !block.is_null() {
                block.write_bytes(0, layout.size());
            }
            block
        }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller promises that the size is valid for the alignment.
        let new_layout = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
        match (class_of(layout), class_of(new_layout)) {
            (Some(old), Some(new)) if old == new => return block,
            (None, None) => {
                count_large(size.cast_signed() - layout.size().cast_signed());
                // SAFETY: as the caller says. Both blocks are the system's.
                let block = unsafe { System.realloc(block, layout, size) };
                if size >= LARGE_BLOCK && !block.is_null() {
                    prefer_large_pages(block, size, false);
                }
                return block;
            }
            _ => {}
        }
        // SAFETY: the blocks are apart, and each has at least the bytes copied.
        unsafe {
            let new = self.alloc(new_layout);
            if !new.is_null() {
                new.copy_from_nonoverlapping(block, layout.size().min(size));
                self.dealloc(block, layout);
            }
            new
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashSet,
        sync::{Mutex, mpsc},
        thread,
    };

    use super::{
        Allocator, GlobalAlloc, HEAP, Heap, LARGE_BLOCK, LARGE_PAGE, LARGEST, Layout, PAGE,
        memory_usage,
    };

    /// A block filled with a number, which `check` finds changed if another block overlaps it.
    struct Filled {
        block: *mut u8,
        layout: Layout,
        fill: u8,
    }

    // SAFETY: nothing else refers to the block.
    unsafe impl Send for Filled {}

    impl Filled {
        fn new(size: usize, align: usize, fill: u8) -> Self {
            let layout = Layout::from_size_align(size, align).expect("a layout");
            // SAFETY: the size isn't zero, and the block has that many bytes.
            let block = unsafe {
                let block = Allocator.alloc(layout);
                assert!(!block.is_null());
                block.write_bytes(fill, size);
                block
            };
            assert!(block.addr().is_multiple_of(align));
            Self {
                block,
                layout,
                fill,
            }
        }

        fn check(&self) {
            for index in 0..self.layout.size() {
                // SAFETY: the block has that many bytes, written when it was made.
                assert_eq!(unsafe { self.block.add(index).read() }, self.fill);
            }
        }

        fn resize(&mut self, size: usize) {
            let kept = self.layout.size().min(size);
            // SAFETY: the block has this layout, and the new one `size` bytes.
            unsafe {
                self.block = Allocator.realloc(self.block, self.layout, size);
                for index in 0..kept {
                    assert_eq!(self.block.add(index).read(), self.fill);
                }
                self.block.write_bytes(self.fill, size);
            }
            self.layout = Layout::from_size_align(size, self.layout.align()).expect("a layout");
        }
    }

    impl Drop for Filled {
        fn drop(&mut self) {
            self.check();
            // SAFETY: the block was allocated with this layout.
            unsafe { Allocator.dealloc(self.block, self.layout) };
        }
    }

    /// For tests that take many pages or count on few being taken.
    static PAGES: Mutex<()> = Mutex::new(());

    /// Enough blocks of a size to fill a few pages.
    fn many(size: usize) -> usize {
        (4 * PAGE / size).clamp(8, 20_000)
    }

    #[test]
    fn blocks_never_overlap() {
        let _alone = PAGES.lock();
        for size in [1, 16, 17, 40, 500, LARGEST, LARGEST + 1, 100_000] {
            for align in [1, 8, 16, 64] {
                let mut fill = 0_u8;
                let mut filled = || {
                    fill = fill.wrapping_add(1);
                    Filled::new(size, align, fill)
                };
                let mut blocks: Vec<Filled> = (0..many(size)).map(|_| filled()).collect();
                // Frees every other block, and allocates as many again.
                let mut index = 0;
                blocks.retain(|_| {
                    index += 1;
                    index % 2 == 0
                });
                blocks.extend((0..many(size)).map(|_| filled()));
            }
        }
    }

    #[test]
    fn resized_blocks_keep_their_bytes() {
        let _alone = PAGES.lock();
        let mut block = Filled::new(1, 1, 7);
        let large = [LARGE_BLOCK, 2 * LARGE_BLOCK, LARGE_PAGE];
        let small = [16, 17, 900, LARGEST, LARGEST + 1, 50_000, 60_000];
        for size in small.into_iter().chain(large).chain([30, 1]) {
            block.resize(size);
        }
    }

    #[test]
    fn zeroed_blocks_are_zero() {
        let _alone = PAGES.lock();
        drop(Filled::new(200, 8, 0xFF));
        let layout = Layout::from_size_align(200, 8).expect("a layout");
        // SAFETY: the block has 200 bytes, and is freed with its layout.
        unsafe {
            let block = Allocator.alloc_zeroed(layout);
            assert!((0..200).all(|index| block.add(index).read() == 0));
            Allocator.dealloc(block, layout);
        }
    }

    #[test]
    fn memory_in_use_is_counted() {
        let _alone = PAGES.lock();
        // On a thread of its own, with a heap that no ended thread has left blocks in.
        let measure = || {
            HEAP.set(Box::leak(Box::new(Heap::new())));
            let before = memory_usage();
            let small: Vec<Filled> = (0..5000).map(|_| Filled::new(48, 8, 1)).collect();
            let large = Filled::new(300_000, 8, 1);
            let during = memory_usage();
            drop((small, large));
            (before, during, memory_usage())
        };
        let (before, during, after) = thread::spawn(measure).join().expect("no panic");
        let used = during.used - before.used;
        assert!((540_000..1_000_000).contains(&used), "{used}");
        assert!(during.total >= during.used);
        assert_eq!(after.used, before.used);
    }

    #[test]
    fn a_growing_heap_keeps_its_bytes() {
        let _alone = PAGES.lock();
        // More than a few chunks, the first of which moves to large pages while in use.
        let blocks: Vec<Filled> = (0..40_000_usize)
            .map(|index| Filled::new(500, 8, index.to_le_bytes()[0]))
            .collect();
        drop(blocks);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn freed_memory_goes_back_to_the_system() {
        const MEBIBYTE: usize = 1024 * 1024;
        // How much memory of its own the process has, in small pages.
        let resident = || {
            let numbers = std::fs::read_to_string("/proc/self/statm").expect("Linux has it");
            let mut numbers = numbers.split(' ').skip(1);
            let mut next = || numbers.next()?.parse::<usize>().ok();
            let (all, shared) = (next().expect("a number"), next().expect("a number"));
            (all - shared) * 4096
        };
        let _alone = PAGES.lock();
        // Twice, as what went back can be used again.
        for _ in 0..2 {
            let blocks: Vec<Filled> = (0..128 * MEBIBYTE / 1000)
                .map(|_| Filled::new(1000, 8, 3))
                .collect();
            let before = resident();
            drop(blocks);
            let after = resident();
            assert!(after + 64 * MEBIBYTE < before, "{after} of {before}");
        }
    }

    #[test]
    fn threads_free_each_others_blocks() {
        let _alone = PAGES.lock();
        thread::scope(|scope| {
            for fill in 0..4 {
                let (sender, receiver) = mpsc::channel();
                scope.spawn(move || {
                    for round in 0..20_000_usize {
                        sender
                            .send(Filled::new(round * 7 % 1500 + 1, 8, fill))
                            .expect("a receiver");
                    }
                });
                scope.spawn(move || receiver.into_iter().for_each(drop));
            }
        });
    }

    #[test]
    fn memory_of_ended_threads_is_used_again() {
        let _alone = PAGES.lock();
        let run = || {
            let blocks: Vec<Filled> = (0..10).map(|fill| Filled::new(816, 16, fill)).collect();
            blocks.iter().map(|it| it.block.addr()).collect::<Vec<_>>()
        };
        let addresses: HashSet<usize> = (0..100)
            .flat_map(|_| thread::spawn(run).join().expect("no panic"))
            .collect();
        // Other tests may take some in between.
        assert!(addresses.len() < 500, "{} of 1000", addresses.len());
    }
}

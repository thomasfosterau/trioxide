//! The memory of strings: one block for each, which starts with a [`Header`].
//!
//! What follows the header depends on the [`Kind`]. Only a string that nothing else has changes,
//! except that the first use of a rope's code units puts them in memory of their own.

use std::{
    alloc::{self, Layout},
    iter,
    mem::{self, ManuallyDrop},
    ptr::{self, NonNull},
    slice,
};

use super::{JsString, Units};

/// The start of a string's block, or of a text that is part of the program.
#[repr(C)]
#[derive(Debug)]
pub(super) struct Header {
    /// The first code unit, or null for a rope that hasn't been joined yet.
    units: *const u8,
    length: u32,
    /// 0 until something asks for it.
    hash: u32,
    /// How many references there are, or [`UNCOUNTED`].
    count: u32,
    kind: Kind,
    /// Whether code units take two bytes. Then at least one is above U+00FF.
    is_wide: bool,
    ascii: Ascii,
    /// Whether this is the one string with these code units that property keys use.
    is_interned: bool,
}

/// The count of a text that is part of the program, which nothing changes or frees.
const UNCOUNTED: u32 = u32::MAX;

/// What follows a header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The code units, or nothing in a text that is part of the program.
    Whole,
    /// A [`Growth`], and the code units.
    Growing,
    /// The [`Halves`].
    Rope,
    /// A [`Joined`], in the place of the halves.
    Joined,
    /// The string that has the code units, which isn't a part itself.
    Part,
}

/// Whether every code unit is ASCII.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ascii {
    Unknown,
    No,
    Yes,
}

/// How many bytes there is room for.
#[repr(C)]
struct Growth(usize);

type Halves = [JsString; 2];

/// How many bytes were allocated for the code units.
#[repr(C)]
struct Joined(usize);

const START: usize = size_of::<Header>();
const GROWING_START: usize = START + size_of::<Growth>();
/// Substrings of at least so many bytes keep the string that they are part of, rather than a
/// copy.
const MIN_PART: usize = 128;

/// The layout of a block with this many bytes.
fn layout(size: usize) -> Layout {
    Layout::from_size_align(size, align_of::<Header>()).expect("strings aren't that long")
}

fn allocated(layout: Layout) -> NonNull<u8> {
    // SAFETY: every layout here has a size.
    let block = unsafe { alloc::alloc(layout) };
    NonNull::new(block).unwrap_or_else(|| alloc::handle_alloc_error(layout))
}

impl Header {
    const FIRST_HASH: u64 = 0x51_7C_C1_B7_27_22_0A_95;

    /// That of a text which is part of the program.
    pub(super) const fn of_static(units: &'static [u8]) -> Self {
        Self {
            units: units.as_ptr(),
            #[expect(clippy::cast_possible_truncation, reason = "programs are smaller")]
            length: units.len() as u32,
            hash: hash_of(units),
            count: UNCOUNTED,
            kind: Kind::Whole,
            is_wide: false,
            ascii: if units.is_ascii() {
                Ascii::Yes
            } else {
                Ascii::No
            },
            is_interned: false,
        }
    }

    /// The code units of a text that is part of the program.
    pub(super) const fn static_units(&'static self) -> &'static [u8] {
        // SAFETY: only `of_static` makes headers that live as long as the program.
        unsafe { slice::from_raw_parts(self.units, self.length as usize) }
    }

    fn new(units: *const u8, length: usize, kind: Kind, is_wide: bool) -> Self {
        Self {
            units,
            length: u32::try_from(length).expect("strings aren't that long"),
            hash: 0,
            count: 1,
            kind,
            is_wide,
            ascii: if is_wide { Ascii::No } else { Ascii::Unknown },
            is_interned: false,
        }
    }

    /// How many bytes the code units take.
    fn size(&self) -> usize {
        (self.length as usize) << u32::from(self.is_wide)
    }
}

const fn mix(hash: u64, word: u64) -> u64 {
    (hash.rotate_left(5) ^ word).wrapping_mul(Header::FIRST_HASH)
}

/// The bytes at `at`, of which there are at least four.
const fn word_at(bytes: &[u8], at: usize) -> u64 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as u64
}

/// The hash of code units in memory. Strings that are the same have units of the same width.
const fn hash_of(bytes: &[u8]) -> u32 {
    let length = bytes.len();
    let mut hash = mix(Header::FIRST_HASH, length as u64);
    if length >= 4 {
        // Words of eight bytes, the last of which can overlap the one before.
        let mut at = 0;
        while at + 8 < length {
            hash = mix(hash, word_at(bytes, at) | word_at(bytes, at + 4) << 32);
            at += 8;
        }
        let last = length.saturating_sub(8);
        hash = mix(
            hash,
            word_at(bytes, last) | word_at(bytes, length - 4) << 32,
        );
    } else if length > 0 {
        let word = bytes[0] as u64 | (bytes[length / 2] as u64) << 8;
        hash = mix(hash, word | (bytes[length - 1] as u64) << 16);
    }
    // The best bits are the high ones.
    let hash = (hash >> 32) as u32;
    // 0 stands for a hash that nothing asked for yet.
    if hash == 0 { 1 } else { hash }
}

impl JsString {
    /// The header, which is read through this pointer because it can change meanwhile.
    #[inline]
    fn header(&self) -> *mut Header {
        self.0.as_ptr()
    }

    /// The number of code units.
    #[inline]
    pub fn len(&self) -> usize {
        // SAFETY: a string's header is there for as long as the string.
        unsafe { (*self.header()).length as usize }
    }

    #[inline]
    fn is_wide(&self) -> bool {
        // SAFETY: as above.
        unsafe { (*self.header()).is_wide }
    }

    /// Its code units, joined if it was made of several parts.
    #[inline]
    pub fn units(&self) -> Units<'_> {
        let header = self.header();
        // SAFETY: the header is there, and has this many units once `join` is done. They stay as
        // they are while there is a reference to the string: only `extend` changes any, which
        // has the only one.
        unsafe {
            if (*header).units.is_null() {
                join(header);
            }
            let (units, length) = ((*header).units, (*header).length as usize);
            if (*header).is_wide {
                Units::Utf16(slice::from_raw_parts(units.cast(), length))
            } else {
                Units::Latin1(slice::from_raw_parts(units, length))
            }
        }
    }

    /// The string of parts that have this many code units together.
    #[inline]
    pub(crate) fn joining<'u>(
        length: usize,
        parts: impl Iterator<Item = Units<'u>> + Clone,
    ) -> Self {
        let is_wide = parts.clone().any(Units::is_wide);
        let size = length << u32::from(is_wide);
        let block = allocated(layout(START + size));
        // SAFETY: the block has room for a header and `size` bytes, which `write` checks.
        unsafe {
            let units = block.add(START);
            let header = block.cast();
            header.write(Header::new(units.as_ptr(), length, Kind::Whole, is_wide));
            let mut room = Room {
                next: units.as_ptr(),
                left: size,
                is_wide,
            };
            // Dropped if a part is longer than it said.
            let text = Self::from_header(header);
            parts.for_each(|part| room.write(part));
            assert!(room.left == 0, "the parts are as long as they say");
            text
        }
    }

    /// The string of what `change` makes of each of the code units, all at most U+00FF.
    pub(crate) fn from_changed(units: &[u8], change: impl Fn(u8) -> u8) -> Self {
        let block = allocated(layout(START + units.len()));
        // SAFETY: the block has room for a header and as many bytes. If `change` panics, it leaks.
        unsafe {
            let start = block.add(START);
            for (index, unit) in units.iter().enumerate() {
                start.add(index).write(change(*unit));
            }
            let header = block.cast();
            header.write(Header::new(start.as_ptr(), units.len(), Kind::Whole, false));
            Self::from_header(header)
        }
    }

    /// The rope of two strings.
    pub(super) fn rope(left: Self, right: Self) -> Self {
        let block = allocated(layout(START + size_of::<Halves>()));
        let is_wide = left.is_wide() || right.is_wide();
        let length = left.len() + right.len();
        // SAFETY: the block has room for both.
        unsafe {
            let header = block.cast();
            header.write(Header::new(ptr::null(), length, Kind::Rope, is_wide));
            block.add(START).cast().write([left, right]);
            Self::from_header(header)
        }
    }

    /// The code units from `start` to before `end`.
    pub(super) fn part(&self, start: usize, end: usize) -> Self {
        let units = self.units().range(start, end);
        let header = self.header();
        let shift = u32::from(self.is_wide());
        if (end - start) << shift < MIN_PART || shift != 0 && !units.is_wide() {
            let part = Self::joining(end - start, iter::once(units));
            // SAFETY: both headers are there.
            unsafe {
                if (*header).ascii == Ascii::Yes {
                    (*part.header()).ascii = Ascii::Yes;
                }
            }
            return part;
        }
        // SAFETY: `units` has joined it. A part is followed by the string that has the units,
        // which the new block then keeps. The block has room for both.
        unsafe {
            let whole = if (*header).kind == Kind::Part {
                (*payload::<Self>(header)).clone()
            } else {
                self.clone()
            };
            let block = allocated(layout(START + size_of::<Self>()));
            let first = (*header).units.add(start << shift);
            let mut own = Header::new(first, end - start, Kind::Part, shift != 0);
            if (*header).ascii == Ascii::Yes {
                own.ascii = Ascii::Yes;
            }
            block.cast().write(own);
            block.add(START).cast().write(whole);
            Self::from_header(block.cast())
        }
    }

    /// Whether every code unit is ASCII.
    #[inline]
    pub(super) fn is_ascii(&self) -> bool {
        let header = self.header();
        // SAFETY: a string's header is there, and only that of a counted one is ever unknown.
        unsafe {
            if (*header).ascii == Ascii::Unknown {
                let is_ascii = matches!(self.units(), Units::Latin1(units) if units.is_ascii());
                (*header).ascii = if is_ascii { Ascii::Yes } else { Ascii::No };
            }
            (*header).ascii == Ascii::Yes
        }
    }

    #[inline]
    pub(crate) fn content_hash(&self) -> u32 {
        let header = self.header();
        // SAFETY: a string's header is there, and only that of a counted one ever has no hash.
        unsafe {
            if (*header).hash == 0 {
                self.units();
                let bytes = slice::from_raw_parts((*header).units, (*header).size());
                (*header).hash = hash_of(bytes);
            }
            (*header).hash
        }
    }

    /// Whether [`to_interned`](Self::to_interned) made it.
    #[inline]
    pub(crate) fn is_interned(&self) -> bool {
        // SAFETY: a string's header is there for as long as the string.
        unsafe { (*self.header()).is_interned }
    }

    /// The address of its block, unique while it lives.
    #[inline]
    pub(crate) fn address(&self) -> usize {
        self.0.as_ptr().addr()
    }

    /// Whether nothing else has the string.
    #[inline]
    pub(crate) fn is_unique(&self) -> bool {
        // SAFETY: as above.
        unsafe { (*self.header()).count == 1 }
    }

    /// This string marked as interned, or a copy if it is part of the program, which nothing
    /// may write to.
    pub(crate) fn to_interned(&self) -> Self {
        // SAFETY: as above, and the header that is written to is that of a counted string.
        unsafe {
            let text = if (*self.header()).count == UNCOUNTED {
                Self::joining(self.len(), iter::once(self.units()))
            } else {
                self.clone()
            };
            (*text.header()).is_interned = true;
            text
        }
    }

    /// Adds parts with this many code units together to this string in place, if nothing else has
    /// it. Returns whether it did.
    #[inline]
    pub(crate) fn extend<'u>(
        &mut self,
        added: usize,
        parts: impl Iterator<Item = Units<'u>>,
    ) -> bool {
        let header = self.header();
        // SAFETY: the header is there. Nothing else has the string if there is one reference.
        let can_grow = unsafe {
            (*header).count == 1 && matches!((*header).kind, Kind::Whole | Kind::Growing)
        };
        if !can_grow {
            return false;
        }
        let mut builder = StringBuilder::from_string(mem::replace(self, Self::empty()));
        builder.reserve(added);
        parts.for_each(|part| builder.push_units(part));
        *self = builder.into_growing();
        true
    }

    /// The string of a block that starts with a header, whose count stands for it.
    ///
    /// # Safety
    ///
    /// The pointer is to one, and what its kind says follows.
    #[inline]
    const unsafe fn from_header(header: NonNull<Header>) -> Self {
        Self(header, std::marker::PhantomData)
    }

    /// The string of a text that is part of the program.
    #[inline]
    pub(super) fn of_static(header: &'static Header) -> Self {
        // SAFETY: nothing follows the header of a static text, and nothing writes to one.
        unsafe { Self::from_header(NonNull::from(header)) }
    }
}

/// What follows a header.
fn payload<T>(header: *mut Header) -> *mut T {
    header.wrapping_add(1).cast()
}

impl Clone for JsString {
    #[inline]
    fn clone(&self) -> Self {
        let header = self.header();
        // SAFETY: the header is there, and is written to only if it is counted.
        unsafe {
            let count = (*header).count;
            if count != UNCOUNTED {
                if count == UNCOUNTED - 1 {
                    // As `Rc` does. So many references take 32 GB.
                    std::process::abort();
                }
                (*header).count = count + 1;
            }
            Self::from_header(self.0)
        }
    }
}

impl Drop for JsString {
    #[inline]
    fn drop(&mut self) {
        let header = self.header();
        // SAFETY: as above. The block is freed with its last reference.
        unsafe {
            let count = (*header).count;
            if count == UNCOUNTED {
                return;
            }
            (*header).count = count - 1;
            if count == 1 {
                free(header);
            }
        }
    }
}

/// Frees the block of a string that has no references left.
///
/// # Safety
///
/// Nothing uses the string after this.
unsafe fn free(header: *mut Header) {
    // SAFETY: the layouts are those that the blocks were allocated with.
    unsafe {
        let size = match (*header).kind {
            Kind::Whole => START + (*header).size(),
            Kind::Growing => GROWING_START + (*payload::<Growth>(header)).0,
            Kind::Rope => return free_rope(header),
            Kind::Joined => {
                let units = (*header).units.cast_mut();
                alloc::dealloc(units, layout((*payload::<Joined>(header)).0));
                START + size_of::<Halves>()
            }
            Kind::Part => {
                payload::<JsString>(header).drop_in_place();
                START + size_of::<JsString>()
            }
        };
        alloc::dealloc(header.cast(), layout(size));
    }
}

/// [`free`] for a rope, which can be deeper than the stack.
///
/// # Safety
///
/// As for [`free`].
#[inline(never)]
unsafe fn free_rope(header: *mut Header) {
    let mut pending: Vec<*mut Header> = Vec::new();
    let mut next = Some(header);
    while let Some(header) = next {
        next = None;
        // SAFETY: each header here is of a rope without references, which is left once.
        let halves = unsafe {
            let halves = payload::<Halves>(header).read();
            alloc::dealloc(header.cast(), layout(START + size_of::<Halves>()));
            halves
        };
        for half in halves {
            let header = half.header();
            // SAFETY: `half` is a reference, which counts until it is dropped.
            let is_last_of_rope = unsafe { (*header).count == 1 && (*header).kind == Kind::Rope };
            if !is_last_of_rope {
                continue;
            }
            mem::forget(half);
            pending.extend(next.replace(header));
        }
        next = next.or_else(|| pending.pop());
    }
}

/// Puts the code units of a rope in memory of their own.
///
/// # Safety
///
/// The header is that of a rope, which has a reference.
#[cold]
#[inline(never)]
unsafe fn join(header: *mut Header) {
    // SAFETY: nothing changes the ropes meanwhile, and each keeps its halves. The room is as
    // large as their code units together.
    unsafe {
        let size = (*header).size();
        // Nothing keeps two strings apart that are both empty.
        let units = allocated(layout(size)).as_ptr();
        let mut end = size;
        let mut pending: Vec<*mut Header> = vec![header];
        while let Some(part) = pending.pop() {
            if (*part).units.is_null() {
                let [left, right] = &*payload::<Halves>(part);
                pending.extend([left.header(), right.header()]);
                continue;
            }
            let part = ManuallyDrop::new(JsString::from_header(NonNull::new_unchecked(part)));
            let length = part.len() << u32::from((*header).is_wide);
            end -= length;
            let mut room = Room {
                next: units.add(end),
                left: length,
                is_wide: (*header).is_wide,
            };
            room.write(part.units());
        }
        let halves = payload::<Halves>(header).read();
        payload::<Joined>(header).write(Joined(size));
        (*header).kind = Kind::Joined;
        (*header).units = units;
        // This can free many other strings, but none of them has this one.
        drop(halves);
    }
}

/// Memory for code units that haven't been written yet.
struct Room {
    next: *mut u8,
    /// How many bytes there are.
    left: usize,
    is_wide: bool,
}

impl Room {
    /// Writes code units, all at most U+00FF if there is only a byte for each.
    #[expect(clippy::cast_possible_truncation, reason = "the units fit")]
    #[inline]
    fn write(&mut self, units: Units<'_>) {
        let size = units.len() << u32::from(self.is_wide);
        assert!(size <= self.left, "there is room");
        // SAFETY: there is, and what was allocated just now is apart from every string.
        unsafe {
            match units {
                Units::Latin1(units) if !self.is_wide => {
                    self.next
                        .copy_from_nonoverlapping(units.as_ptr(), units.len());
                }
                Units::Latin1(units) => {
                    #[expect(clippy::cast_ptr_alignment, reason = "wide units are aligned")]
                    let next = self.next.cast::<u16>();
                    for (index, unit) in units.iter().enumerate() {
                        next.add(index).write(u16::from(*unit));
                    }
                }
                Units::Utf16(units) if self.is_wide => {
                    self.next
                        .copy_from_nonoverlapping(units.as_ptr().cast(), size);
                }
                Units::Utf16(units) => {
                    for (index, unit) in units.iter().enumerate() {
                        self.next.add(index).write(*unit as u8);
                    }
                }
            }
            self.next = self.next.add(size);
        }
        self.left -= size;
    }
}

/// Collects code units into a string, whose block it already is.
#[derive(Debug)]
pub struct StringBuilder {
    /// A block with room for a header, a [`Growth`] and `capacity` bytes, if that isn't 0.
    block: NonNull<u8>,
    capacity: usize,
    length: usize,
    is_wide: bool,
    /// Whether what is above U+00FF could be gone again.
    is_truncated: bool,
}

/// What a builder starts with room for: a block of 64 bytes.
const FIRST_CAPACITY: usize = 64 - GROWING_START;

impl Default for StringBuilder {
    fn default() -> Self {
        Self::with_capacity(0)
    }
}

impl StringBuilder {
    /// One that is expected to have this many code units.
    #[inline]
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        let block = if capacity == 0 {
            NonNull::dangling()
        } else {
            allocated(layout(GROWING_START + capacity))
        };
        Self {
            block,
            capacity,
            length: 0,
            is_wide: false,
            is_truncated: false,
        }
    }

    /// One that goes on with a string that nothing else has, and that isn't a rope or a part.
    #[inline]
    fn from_string(text: JsString) -> Self {
        let text = ManuallyDrop::new(text);
        let header = text.header();
        // SAFETY: the block is the builder's now, or is freed after its units were copied.
        unsafe {
            let (length, is_wide) = ((*header).length as usize, (*header).is_wide);
            if (*header).kind == Kind::Growing {
                return Self {
                    block: text.0.cast(),
                    capacity: (*payload::<Growth>(header)).0,
                    length,
                    is_wide,
                    is_truncated: false,
                };
            }
            // Something that grows once will likely do so again.
            let mut out = Self::with_capacity((2 * (*header).size()).max(FIRST_CAPACITY));
            out.is_wide = is_wide;
            out.push_units(text.units());
            free(header);
            out
        }
    }

    /// The first code unit's place.
    #[inline]
    fn start(&self) -> *mut u8 {
        // SAFETY: only called if there is a block.
        unsafe { self.block.add(GROWING_START).as_ptr() }
    }

    /// How many bytes the code units take.
    #[inline]
    fn size(&self) -> usize {
        self.length << u32::from(self.is_wide)
    }

    /// Makes room for this many more code units.
    #[inline]
    fn reserve(&mut self, added: usize) {
        let size = self.size() + (added << u32::from(self.is_wide));
        if size > self.capacity {
            self.grow(size);
        }
    }

    #[cold]
    #[inline(never)]
    fn grow(&mut self, size: usize) {
        let capacity = size.max(2 * self.capacity).max(FIRST_CAPACITY);
        let new = layout(GROWING_START + capacity);
        self.block = if self.capacity == 0 {
            allocated(new)
        } else {
            let old = layout(GROWING_START + self.capacity);
            // SAFETY: that is what the block was allocated with, and the size isn't 0.
            let block = unsafe { alloc::realloc(self.block.as_ptr(), old, new.size()) };
            NonNull::new(block).unwrap_or_else(|| alloc::handle_alloc_error(new))
        };
        self.capacity = capacity;
    }

    /// Makes room for `added` more code units, of which some are above U+00FF.
    #[cold]
    #[inline(never)]
    fn widen(&mut self, added: usize) {
        let size = 2 * (self.length + added);
        let mut out = Self::with_capacity(size.max(self.capacity).max(FIRST_CAPACITY));
        out.is_wide = true;
        out.push_units(self.units());
        *self = out;
    }

    #[inline]
    fn units(&self) -> Units<'_> {
        if self.length == 0 {
            return Units::Latin1(&[]);
        }
        // SAFETY: so many were written.
        unsafe {
            if self.is_wide {
                Units::Utf16(slice::from_raw_parts(self.start().cast(), self.length))
            } else {
                Units::Latin1(slice::from_raw_parts(self.start(), self.length))
            }
        }
    }

    /// Appends a string.
    pub fn push(&mut self, text: &JsString) {
        self.push_units(text.units());
    }

    /// Appends code units.
    #[inline]
    pub(crate) fn push_units(&mut self, units: Units<'_>) {
        if units.len() == 0 {
            return;
        }
        if !self.is_wide && units.is_wide() {
            self.widen(units.len());
        }
        self.reserve(units.len());
        let mut room = Room {
            // SAFETY: that is at most where the block ends.
            next: unsafe { self.start().add(self.size()) },
            left: self.capacity - self.size(),
            is_wide: self.is_wide,
        };
        room.write(units);
        self.length += units.len();
    }

    /// Appends the part of a string from `start` to before `end`.
    #[inline]
    pub(crate) fn push_range(&mut self, text: &JsString, start: usize, end: usize) {
        self.push_units(text.units().range(start, end));
    }

    /// Appends text.
    pub fn push_str(&mut self, text: &str) {
        if text.is_ascii() {
            self.push_units(Units::Latin1(text.as_bytes()));
        } else {
            for unit in text.encode_utf16() {
                self.push_unit(unit);
            }
        }
    }

    /// Appends one code unit.
    #[inline]
    pub fn push_unit(&mut self, unit: u16) {
        match u8::try_from(unit) {
            Ok(unit) => self.push_units(Units::Latin1(&[unit])),
            Err(_) => self.push_units(Units::Utf16(&[unit])),
        }
    }

    /// Appends a code point.
    pub fn push_code_point(&mut self, point: u32) {
        match char::from_u32(point) {
            Some(c) => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    self.push_unit(*unit);
                }
            }
            None => self.push_unit(u16::try_from(point).unwrap_or(0xFFFD)),
        }
    }

    /// How many code units there are so far.
    pub(crate) fn len(&self) -> usize {
        self.length
    }

    /// Drops everything after the first `length` code units.
    pub(crate) fn truncate(&mut self, length: usize) {
        self.length = self.length.min(length);
        self.is_truncated |= self.is_wide;
    }

    /// The string.
    pub fn finish(mut self) -> JsString {
        if self.is_truncated && !self.units().is_wide() {
            return JsString::joining(self.length, iter::once(self.units()));
        }
        let (size, unused) = (self.size(), self.capacity - self.size());
        if size == 0 {
            return JsString::empty();
        }
        // What is short is copied, so that it takes no more than it needs. What is long is cut.
        if unused > FIRST_CAPACITY && unused > size / 4 {
            if size <= 1024 {
                return JsString::joining(self.length, iter::once(self.units()));
            }
            let old = layout(GROWING_START + self.capacity);
            let new = layout(GROWING_START + size);
            // SAFETY: that is what the block was allocated with, and the size isn't 0.
            let block = unsafe { alloc::realloc(self.block.as_ptr(), old, new.size()) };
            self.block = NonNull::new(block).unwrap_or_else(|| alloc::handle_alloc_error(new));
            self.capacity = size;
        }
        self.into_growing()
    }

    /// The string, with all the room that this has. There is some.
    #[inline]
    pub(crate) fn into_growing(self) -> JsString {
        let this = ManuallyDrop::new(self);
        assert!(this.capacity > 0, "it has a block");
        // SAFETY: the block starts with room for both, and is the string's from here on.
        unsafe {
            let header = this.block.cast::<Header>();
            header.write(Header::new(
                this.start(),
                this.length,
                Kind::Growing,
                this.is_wide,
            ));
            payload::<Growth>(header.as_ptr()).write(Growth(this.capacity));
            JsString::from_header(header)
        }
    }
}

impl Drop for StringBuilder {
    fn drop(&mut self) {
        if self.capacity > 0 {
            // SAFETY: that is what the block was allocated with.
            unsafe {
                alloc::dealloc(self.block.as_ptr(), layout(GROWING_START + self.capacity));
            }
        }
    }
}

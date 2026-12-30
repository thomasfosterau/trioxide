//! The memory of strings: one block for each, which starts with a [`Header`].
//!
//! What follows the header depends on the [`Kind`]. Only a string that nothing else has changes,
//! except that the first use of a rope's code units puts them in memory of their own.
//!
//! Adding to a string doesn't copy it where possible. Its code units can have room after them, and
//! the first string that is made by adding to it uses that room and shares its memory, as when
//! `SpiderMonkey` flattens a rope. Otherwise the result is a rope: a node with the longer strings
//! that it is made of, and the code units of the shorter ones.

use std::{
    alloc::{self, Layout},
    iter,
    mem::{self, ManuallyDrop, MaybeUninit},
    ptr::{self, NonNull},
    slice,
};

use smallvec::SmallVec;

use super::{
    JsString, Units,
    inline::{self, Short},
};
use crate::{Completion, operations::MAX_LENGTH};

/// The start of a string's block, or of a text that is part of the program.
#[repr(C)]
#[derive(Debug)]
pub(super) struct Header {
    /// The first code unit, or null for a rope that hasn't been joined yet.
    units: *const u8,
    length: u32,
    /// 0 until something asks for it.
    hash: u32,
    /// How many references there are, [`UNCOUNTED`] or [`STACKED`].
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
/// The count of a string in a [`StackText`], of which a clone is a copy.
const STACKED: u32 = UNCOUNTED - 1;

/// What follows a header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The code units, or nothing in a text that is part of the program.
    Whole,
    /// A [`Growth`], and the code units.
    Growing,
    /// A [`Node`], its [`Child`]ren, and the code units that aren't in one of them.
    Rope,
    /// A [`Node`] that has been left, and a [`Growth`] in the place of the first child.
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

/// The memory of code units that can have room after them. In a [`Kind::Growing`] block, there can
/// be room before them too.
#[repr(C)]
#[derive(Clone, Copy)]
struct Growth {
    /// How many bytes there is room for, from the first code unit on.
    capacity: u32,
    /// How many are used, by this string or by one that shares its memory.
    used: u32,
    /// How many bytes at the start of the block are used by neither.
    front: u32,
}

/// What a rope is made of: each child follows some code units of the node's own, and the rest of
/// those come last.
#[repr(C)]
#[derive(Clone, Copy)]
struct Node {
    children: u32,
    /// How many bytes its own code units take, which are as wide as the rope.
    own: u32,
}

#[repr(C)]
struct Child {
    text: JsString,
    /// How many bytes of the node's own code units are between the child before and this one.
    before: u32,
}

/// Part of a string that is being made.
#[derive(Clone, Copy)]
pub(crate) enum Piece<'t> {
    Text(&'t JsString),
    Units(Units<'t>),
}

impl Piece<'_> {
    #[inline]
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Units(units) => units.len(),
        }
    }

    #[inline]
    fn is_wide(self) -> bool {
        match self {
            Self::Text(text) => text.is_wide(),
            Self::Units(units) => units.is_wide(),
        }
    }

    /// Its bytes, if it is short and all are at most U+00FF.
    #[expect(
        clippy::inline_always,
        reason = "what each part is is only known where it is made"
    )]
    #[inline(always)]
    fn short_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Units(Units::Latin1(units)) => Some(units),
            Self::Units(Units::Utf16(_)) => None,
            Self::Text(text) if text.is_inline() => Some(text.inline_units()),
            Self::Text(text) => {
                let header = text.header();
                // SAFETY: the header is there. Only ropes have no units yet, and those are longer.
                unsafe {
                    let length = (*header).length as usize;
                    if (*header).is_wide || length >= MIN_CHILD {
                        return None;
                    }
                    Some(slice::from_raw_parts((*header).units, length))
                }
            }
        }
    }

    /// Whether a rope keeps it rather than a copy.
    #[inline]
    fn child(&self) -> Option<&JsString> {
        match self {
            Self::Text(text) if text.len() >= MIN_CHILD => Some(text),
            _ => None,
        }
    }
}

const START: usize = size_of::<Header>();
const GROWING_START: usize = START + size_of::<Growth>();
const CHILDREN_START: usize = START + size_of::<Node>();
/// Substrings of at least so many bytes keep the string that they are part of, rather than a
/// copy.
const MIN_PART: usize = 128;
/// Strings that are added to and have at least so many code units aren't copied.
const MIN_CHILD: usize = 512;
/// Up to so many bytes, the room for a string doubles.
const MOST_DOUBLED: usize = 1 << 20;

/// How much room to give code units of `size` bytes that will likely be added to.
fn roomy(size: usize) -> usize {
    let room = size + size.min(MOST_DOUBLED).max(size / 2);
    // What fills the room can't be too long then.
    room.clamp(FIRST_CAPACITY, MAX_LENGTH.max(size))
}

/// How long it is as headers have it.
#[inline]
fn short(size: usize) -> u32 {
    u32::try_from(size).expect("strings aren't that long")
}

impl Node {
    /// How many bytes its block has.
    fn size(self) -> usize {
        CHILDREN_START + self.children as usize * size_of::<Child>() + self.own as usize
    }
}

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
            length: short(length),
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
    if length < 8 {
        return hash_of_word(inline::word_of(bytes), length);
    }
    let mut hash = mix(Header::FIRST_HASH, length as u64);
    // Words of eight bytes, the last of which can overlap the one before.
    let mut at = 0;
    while at + 8 < length {
        hash = mix(hash, word_at(bytes, at) | word_at(bytes, at + 4) << 32);
        at += 8;
    }
    let last = word_at(bytes, length - 8) | word_at(bytes, length - 4) << 32;
    hash = mix(hash, last);
    finished_hash(hash)
}

/// The hash of fewer than eight bytes, which are one number.
const fn hash_of_word(word: u64, length: usize) -> u32 {
    finished_hash(mix(Header::FIRST_HASH, word << 8 | length as u64))
}

const fn finished_hash(hash: u64) -> u32 {
    // Multiplying only carries bits upwards, and the last word's highest ones are those of the last
    // characters. So they are brought down before the low bits of the result choose a place.
    let hash = (mix(0, hash ^ hash >> 32) >> 32) as u32;
    // 0 stands for a hash that nothing asked for yet.
    if hash == 0 { 1 } else { hash }
}

impl JsString {
    /// A clone of a string that can't have another reference.
    #[cold]
    #[inline(never)]
    fn clone_uncounted(&self) -> Self {
        if !self.is_stacked() {
            // As `Rc` does. So many references take 32 GB.
            std::process::abort();
        }
        self.part(0, self.len())
    }

    /// Whether it is in a [`StackText`], and so only there for a while.
    #[inline]
    pub(crate) fn is_stacked(&self) -> bool {
        // SAFETY: a string's header is there for as long as the string.
        !self.is_inline() && unsafe { (*self.header()).count == STACKED }
    }

    /// The string whose memory has the code units, if it is there for as long as something keeps
    /// it.
    #[inline]
    fn whole(&self) -> Option<&Self> {
        if self.is_inline() {
            return None;
        }
        let header = self.header();
        // SAFETY: the header is there. A part is followed by the string that has the units.
        let whole = unsafe {
            if (*header).kind == Kind::Part {
                &*payload::<Self>(header)
            } else {
                self
            }
        };
        (!whole.is_stacked()).then_some(whole)
    }

    /// The header, which is read through this pointer because it can change meanwhile. Only
    /// strings that aren't inline have one.
    #[inline]
    fn header(&self) -> *mut Header {
        debug_assert!(!self.is_inline(), "it has a block");
        self.0.as_ptr()
    }

    /// The number of code units.
    #[inline]
    pub fn len(&self) -> usize {
        if self.is_inline() {
            return self.inline_length();
        }
        // SAFETY: a string's header is there for as long as the string.
        unsafe { (*self.header()).length as usize }
    }

    #[inline]
    fn is_wide(&self) -> bool {
        // SAFETY: as above.
        !self.is_inline() && unsafe { (*self.header()).is_wide }
    }

    /// Whether nothing else has this string.
    #[inline]
    pub(crate) fn is_only(&self) -> bool {
        // SAFETY: as above.
        !self.is_inline() && unsafe { (*self.header()).count == 1 }
    }

    /// Its code units, joined if it was made of several parts.
    #[inline]
    pub fn units(&self) -> Units<'_> {
        if self.is_inline() {
            return Units::Latin1(self.inline_units());
        }
        let header = self.header();
        // SAFETY: the header is there, and has this many units once `join` is done. They stay as
        // they are while there is a reference to the string: only `extend` changes any, which
        // has the only one.
        unsafe {
            if (*header).units.is_null() {
                join(header, 0);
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
        if length <= inline::MOST && !is_wide {
            let mut short = Short::default();
            parts.for_each(|part| short.push_any(part));
            return short.finish();
        }
        Self::joining_in_block(length, is_wide, parts)
    }

    /// [`Self::joining`] for any length, always with a block.
    #[inline]
    pub(super) fn joining_in_block<'u>(
        length: usize,
        is_wide: bool,
        parts: impl Iterator<Item = Units<'u>>,
    ) -> Self {
        let size = length << u32::from(is_wide);
        let block = allocated(layout(START + size));
        // SAFETY: the block has room for a header and `size` bytes, which `write` checks.
        unsafe {
            let units = block.add(START);
            let header = block.cast();
            header.write(Header::new(units.as_ptr(), length, Kind::Whole, is_wide));
            let mut room = Room::new(units.as_ptr(), size, is_wide);
            // Dropped if a part is longer than it said.
            let text = Self::from_header(header);
            parts.for_each(|part| room.write(part));
            assert!(room.left == 0, "the parts are as long as they say");
            text
        }
    }

    /// The string of what `change` makes of each of the code units, all at most U+00FF.
    pub(crate) fn from_changed(units: &[u8], change: impl Fn(u8) -> u8) -> Self {
        if units.len() <= inline::MOST {
            let mut short = Short::default();
            for unit in units {
                short.push(&[change(*unit)]);
            }
            return short.finish();
        }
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

    /// The string of pieces, if that is short and its code units are all at most U+00FF.
    #[inline]
    pub(crate) fn of_short_pieces<const N: usize>(pieces: &[Piece<'_>; N]) -> Option<Self> {
        let (length, all) = short_pieces(pieces)?;
        if length <= inline::MOST {
            let mut short = Short::default();
            for units in all {
                short.push(units);
            }
            return Some(short.finish());
        }
        if length >= MIN_CHILD {
            return None;
        }
        // Often nothing is before or after a text.
        for piece in pieces {
            if let Piece::Text(text) = piece
                && text.len() == length
            {
                return Some(JsString::clone(text));
            }
        }
        let block = allocated(layout(START + length));
        // SAFETY: the block has room for a header and the bytes of all pieces.
        unsafe {
            let units = block.add(START).as_ptr();
            let header = block.cast();
            header.write(Header::new(units, length, Kind::Whole, false));
            write_short(&all, units);
            Some(Self::from_header(header))
        }
    }

    /// Adds pieces to this string, if nothing else has it, there is room, and the pieces are short.
    #[expect(
        clippy::inline_always,
        reason = "what each part is is only known where it is made"
    )]
    #[inline(always)]
    pub(crate) fn append_short<const N: usize>(&mut self, pieces: &[Piece<'_>; N]) -> bool {
        let Some((added, all)) = short_pieces(pieces) else {
            return false;
        };
        if self.is_inline() {
            return false;
        }
        let header = self.header();
        // SAFETY: the header is there, and nothing else reads it if there is one reference. No
        // other string is in its memory then, which has room for the bytes of all pieces.
        unsafe {
            if (*header).count != 1 || (*header).kind != Kind::Growing || (*header).is_wide {
                return false;
            }
            let growth = payload::<Growth>(header);
            let start = (*header).length as usize;
            let length = start + added;
            if length > (*growth).capacity as usize {
                return false;
            }
            write_short(&all, (*header).units.cast_mut().add(start));
            #[expect(clippy::cast_possible_truncation, reason = "the capacity isn't more")]
            let length = length as u32;
            (*growth).used = length;
            (*header).length = length;
            (*header).hash = 0;
            (*header).ascii = Ascii::Unknown;
        }
        true
    }

    /// The string of pieces.
    pub(crate) fn of_pieces(pieces: &[Piece<'_>]) -> Self {
        // Adding to a string is what loops do.
        if let [Piece::Text(first), rest @ ..] = pieces
            && first.len() >= MIN_CHILD
            && let Some(text) = first.extended(rest)
        {
            return text;
        }
        let (mut length, mut is_wide) = (0, false);
        let (mut children, mut inside) = (0, 0);
        for piece in pieces {
            length += piece.len();
            is_wide |= piece.is_wide();
            if piece.child().is_some() {
                children += 1;
                inside += piece.len();
            }
        }
        if length <= inline::MOST && !is_wide {
            let mut short = Short::default();
            for piece in pieces {
                short.push_any(match piece {
                    Piece::Text(text) => text.units(),
                    Piece::Units(units) => *units,
                });
            }
            return short.finish();
        }
        if children > 0 {
            return Self::rope(length, length - inside, children, is_wide, pieces);
        }
        let size = length << u32::from(is_wide);
        let block = allocated(layout(START + size));
        // SAFETY: the block has room for a header and `size` bytes, which `write` checks.
        unsafe {
            let units = block.add(START).as_ptr();
            let header = block.cast();
            header.write(Header::new(units, length, Kind::Whole, is_wide));
            let text = Self::from_header(header);
            Room::new(units, size, is_wide).fill(pieces);
            text
        }
    }

    /// The rope of pieces, of which so many are its children, and with so many code units of its
    /// own.
    fn rope(
        length: usize,
        own: usize,
        children: usize,
        is_wide: bool,
        pieces: &[Piece<'_>],
    ) -> Self {
        let own = own << u32::from(is_wide);
        let node = Node {
            children: short(children),
            own: short(own),
        };
        let block = allocated(layout(node.size()));
        // SAFETY: the block has room for the header, the node, so many children, and `own` bytes,
        // which both are checked.
        unsafe {
            let mut child = block.add(CHILDREN_START).cast::<Child>();
            let units = child.add(children).cast().as_ptr();
            let mut room = Room::new(units, own, is_wide);
            let mut written = own;
            let mut left = children;
            for piece in pieces {
                let Some(text) = piece.child() else {
                    room.write_piece(*piece);
                    continue;
                };
                assert!(left > 0, "there are as many children as were counted");
                left -= 1;
                child.write(Child {
                    text: text.clone(),
                    before: short(written - room.left),
                });
                written = room.left;
                child = child.add(1);
            }
            assert!(
                room.left == 0 && left == 0,
                "the pieces are as long as they say"
            );
            block.add(START).cast().write(node);
            let header = block.cast();
            header.write(Header::new(ptr::null(), length, Kind::Rope, is_wide));
            Self::from_header(header)
        }
    }

    /// The memory that this string's code units are in, if they can have room after them, and
    /// its header.
    ///
    /// # Safety
    ///
    /// The header is a string's.
    #[inline]
    unsafe fn growth(header: *mut Header) -> Option<(*mut Header, *mut Growth)> {
        // SAFETY: this is what follows headers of these kinds. The string that a part shares is
        // there as long as the part, and isn't a part.
        unsafe {
            match (*header).kind {
                Kind::Growing => Some((header, payload(header))),
                Kind::Joined => Some((header, payload::<Node>(header).add(1).cast())),
                Kind::Part => Self::growth((*payload::<Self>(header)).header()),
                Kind::Whole | Kind::Rope => None,
            }
        }
    }

    /// Where to add `size` bytes to the code units, if nothing else did so and there is room.
    #[inline]
    fn room_after(&self, size: usize) -> Option<(*mut Header, *mut Growth, Room)> {
        let header = self.header();
        // SAFETY: the header is there. Its memory has `capacity` bytes, of which `used` ones are
        // written, and what is written after those is in no string yet.
        unsafe {
            let (owner, growth) = Self::growth(header)?;
            let Growth { capacity, used, .. } = *growth;
            let own = (*header).size();
            let end = (*header).units.add(own);
            let is_last = end == (*owner).units.add(used as usize);
            if !is_last || size > (capacity - used) as usize {
                return None;
            }
            let room = Room::new(end.cast_mut(), size, (*header).is_wide);
            Some((owner, growth, room))
        }
    }

    /// How many bytes pieces take after the code units of this string, if those are as wide.
    #[inline]
    fn size_after(&self, pieces: &[Piece<'_>]) -> Option<usize> {
        let is_wide = self.is_wide();
        let mut added = 0;
        for piece in pieces {
            if !is_wide && piece.is_wide() {
                return None;
            }
            added += piece.len();
        }
        Some(added << u32::from(is_wide))
    }

    /// The string of this and pieces, if they can follow the code units of this in memory.
    fn extended(&self, pieces: &[Piece<'_>]) -> Option<Self> {
        if self.is_inline() {
            return None;
        }
        let size = self.size_after(pieces)?;
        let header = self.header();
        // SAFETY: the header is there, and so is what its kind says. Only a rope is joined.
        unsafe {
            if (*header).units.is_null() {
                // Something was added to a string, and now to the result: there will be more.
                if (*children(header)).before > 0 {
                    return None;
                }
                join(header, roomy((*header).size() + size));
            }
            let (owner, growth, mut room) = self.room_after(size)?;
            room.fill(pieces);
            (*growth).used += short(size);
            let owner = ManuallyDrop::new(Self::from_header(NonNull::new_unchecked(owner)));
            let length = self.len() + (size >> u32::from(self.is_wide()));
            let units = (*header).units;
            Some(Self::sharing(&owner, units, length, (*header).is_wide))
        }
    }

    /// [`Self::extended`] with pieces before this string.
    fn extended_before(&self, pieces: &[Piece<'_>]) -> Option<Self> {
        if self.is_inline() {
            return None;
        }
        let size = self.size_after(pieces)?;
        let header = self.header();
        // SAFETY: the header is there. The bytes at the start of a growing string's block that
        // nothing uses are in no string yet.
        unsafe {
            if (*header).units.is_null() {
                return None;
            }
            let (owner, growth) = Self::growth(header)?;
            let front = (*growth).front as usize;
            if (*owner).kind != Kind::Growing || size > front {
                return None;
            }
            let first = payload::<Growth>(owner).add(1).cast::<u8>().add(front);
            if first.cast_const() != (*header).units {
                return None;
            }
            let units = first.sub(size);
            Room::new(units, size, (*header).is_wide).fill(pieces);
            (*growth).front -= short(size);
            let owner = ManuallyDrop::new(Self::from_header(NonNull::new_unchecked(owner)));
            let length = self.len() + (size >> u32::from(self.is_wide()));
            Some(Self::sharing(&owner, units, length, (*header).is_wide))
        }
    }

    /// The string of code units that `owner` has in its memory, and which it keeps.
    ///
    /// # Safety
    ///
    /// So many are there, of the width of the owner, which isn't a part.
    unsafe fn sharing(owner: &Self, units: *const u8, length: usize, is_wide: bool) -> Self {
        let block = allocated(layout(START + size_of::<Self>()));
        // SAFETY: the block has room for both.
        unsafe {
            let header = block.cast();
            header.write(Header::new(units, length, Kind::Part, is_wide));
            block.add(START).cast().write(owner.clone());
            Self::from_header(header)
        }
    }

    /// The code units from `start` to before `end`.
    pub(super) fn part(&self, start: usize, end: usize) -> Self {
        let units = self.units().range(start, end);
        if let Units::Latin1(units) = units
            && units.len() <= inline::MOST
        {
            return Self::inline(units);
        }
        let header = self.header();
        let shift = u32::from(self.is_wide());
        let is_shared = (end - start) << shift >= MIN_PART && (shift == 0 || units.is_wide());
        let part = match self.whole() {
            Some(whole) if is_shared => {
                // SAFETY: `units` has joined it, and `whole` has these in its memory.
                unsafe {
                    let first = (*header).units.add(start << shift);
                    Self::sharing(whole, first, end - start, shift != 0)
                }
            }
            _ => Self::joining(end - start, iter::once(units)),
        };
        // SAFETY: both headers are there. Only a part without units above U+00FF can be inline.
        unsafe {
            if (*header).ascii == Ascii::Yes && !part.is_inline() {
                (*part.header()).ascii = Ascii::Yes;
            }
        }
        part
    }

    /// Whether every code unit is ASCII.
    #[inline]
    pub(super) fn is_ascii(&self) -> bool {
        if self.is_inline() {
            return self.is_inline_ascii();
        }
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
        if self.is_inline() {
            return hash_of_word(self.inline_word() as u64, self.inline_length());
        }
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
        !self.is_inline() && unsafe { (*self.header()).is_interned }
    }

    /// Whether nothing else has the string.
    #[inline]
    pub(crate) fn is_unique(&self) -> bool {
        // SAFETY: as above.
        !self.is_inline() && unsafe { (*self.header()).count == 1 }
    }

    /// This string marked as interned, or a copy if it is part of the program, which nothing
    /// may write to.
    pub(crate) fn to_interned(&self) -> Self {
        // SAFETY: as above, and the header that is written to is that of a counted string.
        unsafe {
            let text = if self.is_inline() || (*self.header()).count == UNCOUNTED {
                Self::joining_in_block(self.len(), false, iter::once(self.units()))
            } else {
                self.clone()
            };
            (*text.header()).is_interned = true;
            text
        }
    }

    /// Adds pieces to this string.
    pub(crate) fn append(&mut self, pieces: &[Piece<'_>]) {
        if !self.append_in_place(pieces) {
            self.append_anew(pieces);
        }
    }

    /// [`Self::append`], if nothing else has this string and there is room.
    fn append_in_place(&mut self, pieces: &[Piece<'_>]) -> bool {
        if self.is_inline() {
            return false;
        }
        let header = self.header();
        // SAFETY: the header is there, and nothing else reads it if there is one reference. A
        // string with memory of its own is then the only one in there.
        unsafe {
            if (*header).count != 1 {
                return false;
            }
            if let Some((owner, growth)) = Self::growth(header)
                && owner == header
            {
                (*growth).used = short((*header).size());
            }
            let Some(size) = self.size_after(pieces) else {
                return false;
            };
            let Some((_, growth, mut room)) = self.room_after(size) else {
                return false;
            };
            room.fill(pieces);
            (*growth).used += short(size);
            (*header).length += short(size >> u32::from((*header).is_wide));
            (*header).hash = 0;
            if !(*header).is_wide {
                (*header).ascii = Ascii::Unknown;
            }
        }
        true
    }

    /// Adds short pieces before and after this string, if nothing else has it and there is room.
    #[expect(
        clippy::inline_always,
        reason = "what each part is is only known where it is made"
    )]
    #[inline(always)]
    pub(crate) fn surround_short<const N: usize, const M: usize>(
        &mut self,
        before: &[Piece<'_>; N],
        after: &[Piece<'_>; M],
    ) -> bool {
        let Some((front, first)) = short_pieces(before) else {
            return false;
        };
        let Some((back, last)) = short_pieces(after) else {
            return false;
        };
        if self.is_inline() {
            return false;
        }
        let header = self.header();
        // SAFETY: as in `append_short`. The room before the code units is in the block too.
        unsafe {
            if (*header).count != 1 || (*header).kind != Kind::Growing || (*header).is_wide {
                return false;
            }
            let growth = payload::<Growth>(header);
            let length = (*header).length as usize + back;
            if front > room_before(header) || length > (*growth).capacity as usize {
                return false;
            }
            let units = (*header).units.cast_mut();
            write_short(&last, units.add((*header).length as usize));
            write_short(&first, units.sub(front));
            #[expect(clippy::cast_possible_truncation, reason = "the block isn't larger")]
            let (front, left, length) = (
                front as u32,
                (room_before(header) - front) as u32,
                (length + front) as u32,
            );
            (*growth).capacity += front;
            (*growth).front = left;
            (*growth).used = length;
            (*header).units = units.sub(front as usize);
            (*header).length = length;
            (*header).hash = 0;
            (*header).ascii = Ascii::Unknown;
        }
        true
    }

    /// Whether nothing else has this string's block, and its kind.
    fn owned_kind(&self) -> (bool, Kind) {
        if self.is_inline() {
            return (false, Kind::Whole);
        }
        // SAFETY: the header is there.
        unsafe { ((*self.header()).count == 1, (*self.header()).kind) }
    }

    /// Adds pieces before and after this string.
    pub(crate) fn surround(&mut self, before: &[Piece<'_>], after: &[Piece<'_>]) {
        let header = self.0.as_ptr();
        let (is_own, kind) = self.owned_kind();
        // What is made by adding to a string will likely be added to again.
        if self.len() >= MIN_CHILD && (!is_own || matches!(kind, Kind::Whole | Kind::Part)) {
            let text = {
                let longer = (!after.is_empty()).then(|| self.extended(after)).flatten();
                let (text, after) = match &longer {
                    Some(longer) => (longer, &[][..]),
                    None => (&*self, after),
                };
                if after.is_empty()
                    && let Some(text) = text.extended_before(before)
                {
                    *self = text;
                    return;
                }
                let mut all: SmallVec<[Piece<'_>; 8]> = SmallVec::from_slice(before);
                all.push(Piece::Text(text));
                all.extend_from_slice(after);
                Self::of_pieces(&all)
            };
            *self = text;
            return;
        }
        // SAFETY: the header is there, with a growth if it is of that kind.
        let (has_front, has_back) = unsafe {
            if is_own && kind == Kind::Growing {
                let room = (*payload::<Growth>(header)).capacity as usize;
                (room_before(header) > 0, room > (*header).size())
            } else {
                (false, false)
            }
        };
        let around = || before.iter().chain(after);
        let is_wide = self.is_wide() || around().any(|piece| piece.is_wide());
        let length = self.len() + around().map(|piece| piece.len()).sum::<usize>();
        let size = length << u32::from(is_wide);
        let (has_front, has_back) = (
            has_front || !before.is_empty(),
            has_back || !after.is_empty(),
        );
        // Even, as a code unit can take two bytes.
        let room = (roomy(size) - size).div_ceil(if has_front && has_back { 2 } else { 1 });
        let room = room.next_multiple_of(2);
        let front = if has_front { room } else { 0 };
        let capacity = size + if has_back { room } else { 0 };
        let block = allocated(layout(GROWING_START + front + capacity));
        // SAFETY: the block has room for the header, the growth, `front` bytes, and `size` ones
        // after those, which `Room` checks.
        let text = unsafe {
            let units = block.add(GROWING_START + front).as_ptr();
            let header = block.cast::<Header>();
            header.write(Header::new(units, length, Kind::Growing, is_wide));
            payload::<Growth>(header.as_ptr()).write(Growth {
                capacity: short(capacity),
                used: short(size),
                front: short(front),
            });
            let mut room = Room::new(units, size, is_wide);
            for piece in before.iter().chain(&[Piece::Text(self)]).chain(after) {
                room.write_piece(*piece);
            }
            assert!(room.left == 0, "the pieces are as long as they say");
            Self::from_header(header)
        };
        *self = text;
    }

    /// [`Self::append`] where there isn't room, or something else has this string.
    fn append_anew(&mut self, pieces: &[Piece<'_>]) {
        let header = self.0.as_ptr();
        let (is_own, kind) = self.owned_kind();
        // SAFETY: as above, and its units are in its block.
        if is_own && kind == Kind::Growing && unsafe { room_before(header) } > 0 {
            return self.surround(&[], pieces);
        }
        if self.len() >= MIN_CHILD && !(is_own && kind == Kind::Growing) {
            let text = {
                let mut all: SmallVec<[Piece<'_>; 8]> = SmallVec::new();
                all.push(Piece::Text(self));
                all.extend_from_slice(pieces);
                Self::of_pieces(&all)
            };
            *self = text;
            return;
        }
        let added: usize = pieces.iter().map(|piece| piece.len()).sum();
        // Something that is added to once will likely be so again.
        let mut builder = if is_own && kind == Kind::Growing {
            StringBuilder::from_growing(mem::replace(self, Self::empty()))
        } else {
            let size = (self.len() + added) << u32::from(self.is_wide());
            let mut builder = StringBuilder::with_capacity(roomy(size));
            builder.push(self);
            builder
        };
        builder.reserve(added);
        for piece in pieces {
            builder.push_piece(*piece);
        }
        *self = builder.into_growing();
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

/// How many bytes the longest string has that a [`StackText`] has room for.
const MOST_STACKED: usize = 48;

/// Where a function keeps a string that it needs only for a while, without allocating.
///
/// What it gives out is as good as any other string. Something that keeps the string clones it,
/// which copies it.
#[repr(C)]
pub struct StackText {
    header: MaybeUninit<Header>,
    /// The string whose code units these are, which outlasts this. It isn't counted.
    whole: MaybeUninit<JsString>,
    /// The string that is given out: this one, or one that is allocated.
    text: MaybeUninit<JsString>,
    is_allocated: bool,
    units: MaybeUninit<[u8; MOST_STACKED]>,
}

impl Default for StackText {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl StackText {
    /// One without a string.
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self {
            header: MaybeUninit::uninit(),
            whole: MaybeUninit::uninit(),
            text: MaybeUninit::uninit(),
            is_allocated: false,
            units: MaybeUninit::uninit(),
        }
    }

    /// Keeps a string that is allocated.
    #[inline]
    pub(crate) fn allocated(&mut self, text: JsString) -> &JsString {
        self.clear();
        self.is_allocated = true;
        self.text.write(text)
    }

    /// The part of `text` from `start` to before `end`.
    #[inline]
    pub(crate) fn part<'p>(
        &'p mut self,
        text: &'p JsString,
        start: usize,
        end: usize,
    ) -> &'p JsString {
        let units = text.units().range(start, end);
        // Without any unit above U+00FF, the part isn't wide.
        let (first, is_wide) = match units {
            Units::Latin1(units) => (units.as_ptr(), false),
            Units::Utf16(all) if units.is_wide() => (all.as_ptr().cast(), true),
            Units::Utf16(_) => return self.allocated(text.substring(start, end)),
        };
        if text.is_inline() {
            return self.allocated(text.substring(start, end));
        }
        let header = text.header();
        // SAFETY: a part is followed by the string that has the units.
        let whole = unsafe {
            if (*header).kind == Kind::Part {
                (*payload::<JsString>(header)).0
            } else {
                text.0
            }
        };
        // SAFETY: that is a string's header, which outlasts this.
        self.whole.write(unsafe { JsString::from_header(whole) });
        self.give(first, end - start, Kind::Part, is_wide)
    }

    /// The string of pieces, which `allocate` makes unless all are at most U+00FF and there is room.
    #[expect(
        clippy::inline_always,
        reason = "what each part is is only known where it is made"
    )]
    #[inline(always)]
    pub(crate) fn short_or<const N: usize>(
        &mut self,
        pieces: &[Piece<'_>; N],
        allocate: impl FnOnce() -> Completion<JsString>,
    ) -> Completion<&JsString> {
        match short_pieces(pieces) {
            Some((length, all)) if length <= MOST_STACKED => {
                let units = self.units.as_mut_ptr().cast();
                // SAFETY: there is room for the bytes of all pieces.
                unsafe { write_short(&all, units) };
                Ok(self.give(units, length, Kind::Whole, false))
            }
            _ => Ok(self.allocated(allocate()?)),
        }
    }

    /// The string with these code units, which last as long as this is borrowed.
    #[inline]
    fn give(&mut self, units: *const u8, length: usize, kind: Kind, is_wide: bool) -> &JsString {
        self.clear();
        let place: *mut Self = self;
        // SAFETY: this stays where it is while the string is borrowed. What the kind says is in
        // the field after the header. The string is never dropped, as `is_allocated` isn't set.
        unsafe {
            let header = place.cast::<Header>();
            header.write(Header {
                count: STACKED,
                ..Header::new(units, length, kind, is_wide)
            });
            let text = (&raw mut (*place).text).cast::<JsString>();
            text.write(JsString::from_header(NonNull::new_unchecked(header)));
            &*text
        }
    }

    #[inline]
    fn clear(&mut self) {
        if mem::take(&mut self.is_allocated) {
            // SAFETY: there is one then, which nothing uses any more.
            unsafe { self.text.assume_init_drop() };
        }
    }
}

impl Drop for StackText {
    #[inline]
    fn drop(&mut self) {
        self.clear();
    }
}

/// The bytes of pieces, and how many those are, if every piece is short.
#[expect(
    clippy::inline_always,
    reason = "what each part is is only known where it is made"
)]
#[inline(always)]
fn short_pieces<'p, const N: usize>(pieces: &'p [Piece<'_>; N]) -> Option<(usize, [&'p [u8]; N])> {
    let (mut length, mut all) = (0, [&[][..]; N]);
    for (bytes, piece) in all.iter_mut().zip(pieces) {
        *bytes = piece.short_bytes()?;
        length += bytes.len();
    }
    Some((length, all))
}

/// How many bytes there is room for before the code units.
///
/// # Safety
///
/// The header is that of a string of the kind [`Kind::Growing`].
#[inline]
unsafe fn room_before(header: *mut Header) -> usize {
    // SAFETY: the code units are in the block, after a header and a growth.
    unsafe {
        (*header)
            .units
            .offset_from_unsigned(payload::<Growth>(header).add(1).cast())
    }
}

/// Writes bytes one after another.
///
/// # Safety
///
/// There is room for them, in no string yet.
#[inline]
unsafe fn write_short<const N: usize>(all: &[&[u8]; N], to: *mut u8) {
    let mut to = to;
    for bytes in all {
        // SAFETY: there is room.
        unsafe {
            copy(bytes, to);
            to = to.add(bytes.len());
        }
    }
}

/// A rope's first child.
fn children(header: *mut Header) -> *mut Child {
    payload::<Node>(header).wrapping_add(1).cast()
}

/// What follows a header.
fn payload<T>(header: *mut Header) -> *mut T {
    header.wrapping_add(1).cast()
}

impl Clone for JsString {
    #[inline]
    fn clone(&self) -> Self {
        if self.is_inline() {
            // SAFETY: there is no block to count references to.
            return unsafe { Self::from_header(self.0) };
        }
        let header = self.header();
        // SAFETY: the header is there, and is written to only if it is counted.
        unsafe {
            let count = (*header).count;
            if count < STACKED - 1 {
                (*header).count = count + 1;
            } else if count != UNCOUNTED {
                return self.clone_uncounted();
            }
            Self::from_header(self.0)
        }
    }
}

impl Drop for JsString {
    #[inline]
    fn drop(&mut self) {
        if self.is_inline() {
            return;
        }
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
            Kind::Growing => {
                let capacity = (*payload::<Growth>(header)).capacity as usize;
                GROWING_START + room_before(header) + capacity
            }
            Kind::Rope => return free_rope(header),
            Kind::Joined => {
                let growth = children(header).cast::<Growth>().read();
                let units = (*header).units.cast_mut();
                alloc::dealloc(units, layout(growth.capacity as usize));
                (*payload::<Node>(header)).size()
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
    let mut pending: SmallVec<[*mut Header; 16]> = SmallVec::new();
    let mut next = Some(header);
    while let Some(header) = next {
        // SAFETY: each header here is of a rope without references, which is left once.
        unsafe {
            let node = payload::<Node>(header).read();
            for index in 0..node.children as usize {
                let text = children(header).add(index).read().text;
                // Only long texts are children.
                let child = text.header();
                // The text is a reference, which counts until it is dropped.
                if (*child).count == 1 && (*child).kind == Kind::Rope {
                    mem::forget(text);
                    pending.push(child);
                }
            }
            alloc::dealloc(header.cast(), layout(node.size()));
        }
        next = pending.pop();
    }
}

/// Puts the code units of a rope in memory of their own, which has at least `capacity` bytes.
///
/// # Safety
///
/// The header is that of a rope, which has a reference.
#[cold]
#[inline(never)]
unsafe fn join(header: *mut Header, capacity: usize) {
    // SAFETY: nothing changes the ropes meanwhile, and each keeps its children. The room is as
    // large as their code units together.
    unsafe {
        let size = (*header).size();
        let capacity = capacity.max(size);
        let units = allocated(layout(capacity)).as_ptr();
        let mut room = Room::new(units, size, (*header).is_wide);
        room.write_rope(header);
        assert!(room.left == 0, "the rope is as long as it says");
        let node = payload::<Node>(header).read();
        let first = children(header);
        let left: SmallVec<[Child; 4]> = (0..node.children as usize)
            .map(|index| first.add(index).read())
            .collect();
        first.cast::<Growth>().write(Growth {
            capacity: short(capacity),
            used: short(size),
            front: 0,
        });
        (*header).kind = Kind::Joined;
        (*header).units = units;
        // This can free many other strings, but none of them has this one.
        drop(left);
    }
}

/// Memory for code units that haven't been written yet.
struct Room {
    next: *mut u8,
    /// How many bytes there are.
    left: usize,
    is_wide: bool,
}

/// Where a rope is being read.
struct Place {
    rope: *mut Header,
    /// The next child.
    child: usize,
    /// The next of the code units that the node has itself.
    own: *const u8,
}

impl Room {
    #[inline]
    const fn new(next: *mut u8, left: usize, is_wide: bool) -> Self {
        Self {
            next,
            left,
            is_wide,
        }
    }

    /// Writes pieces that take all of it.
    #[inline]
    fn fill(&mut self, pieces: &[Piece<'_>]) {
        for piece in pieces {
            self.write_piece(*piece);
        }
        assert!(self.left == 0, "the pieces are as long as they say");
    }

    #[inline]
    fn write_piece(&mut self, piece: Piece<'_>) {
        match piece {
            Piece::Units(units) => self.write(units),
            Piece::Text(text) if text.is_inline() => self.write(text.units()),
            Piece::Text(text) => {
                let header = text.header();
                // SAFETY: the header is there.
                if unsafe { (*header).units.is_null() } {
                    // SAFETY: only a rope has no units yet.
                    unsafe { self.write_rope(header) };
                } else {
                    self.write(text.units());
                }
            }
        }
    }

    /// Writes what a rope is made of, without joining it.
    ///
    /// # Safety
    ///
    /// The header is that of a rope that hasn't been joined, which has a reference.
    #[inline(never)]
    unsafe fn write_rope(&mut self, header: *mut Header) {
        // SAFETY: a rope keeps its children, and has as many as it says, and then its own units.
        let start = |rope| unsafe {
            let count = (*payload::<Node>(rope)).children as usize;
            Place {
                rope,
                child: 0,
                own: children(rope).add(count).cast(),
            }
        };
        let mut pending: SmallVec<[Place; 8]> = SmallVec::new();
        let mut place = start(header);
        loop {
            let rope = place.rope;
            // SAFETY: as above. The code units are as wide as the rope.
            unsafe {
                let node = payload::<Node>(rope).read();
                let end = children(rope).add(node.children as usize);
                let end = end.cast::<u8>().add(node.own as usize).cast_const();
                let write_own = |room: &mut Self, place: &mut Place, size: usize| {
                    if (*rope).is_wide {
                        #[expect(clippy::cast_ptr_alignment, reason = "wide units are aligned")]
                        let units = slice::from_raw_parts(place.own.cast::<u16>(), size / 2);
                        room.write(Units::Utf16(units));
                    } else {
                        room.write(Units::Latin1(slice::from_raw_parts(place.own, size)));
                    }
                    place.own = place.own.add(size);
                };
                if place.child < node.children as usize {
                    let child = &*children(rope).add(place.child);
                    write_own(self, &mut place, child.before as usize);
                    place.child += 1;
                    let text = child.text.header();
                    if !(*text).units.is_null() {
                        self.write(child.text.units());
                        continue;
                    }
                    let is_done = place.child == node.children as usize && place.own == end;
                    let left = mem::replace(&mut place, start(text));
                    if !is_done {
                        pending.push(left);
                    }
                    continue;
                }
                let rest = end.offset_from_unsigned(place.own);
                write_own(self, &mut place, rest);
            }
            let Some(next) = pending.pop() else {
                return;
            };
            place = next;
        }
    }

    /// Writes code units, all at most U+00FF if there is only a byte for each.
    #[expect(clippy::cast_possible_truncation, reason = "the units fit")]
    #[inline]
    fn write(&mut self, units: Units<'_>) {
        let size = units.len() << u32::from(self.is_wide);
        assert!(size <= self.left, "there is room");
        // SAFETY: there is, and what was allocated just now is apart from every string.
        unsafe {
            match units {
                Units::Latin1(units) if !self.is_wide => copy(units, self.next),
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

/// Copies bytes, without a call if there are few.
///
/// # Safety
///
/// There is room for them, apart from where they are.
#[inline]
unsafe fn copy(bytes: &[u8], to: *mut u8) {
    let (from, size) = (bytes.as_ptr(), bytes.len());
    // SAFETY: each of the two copies is inside, and they can overlap.
    unsafe {
        let both = |half: usize| {
            let (last, to_last) = (from.add(size - half), to.add(size - half));
            (last, to_last)
        };
        match size {
            0 => {}
            1 => to.write(*from),
            2..4 => {
                let (last, to_last) = both(2);
                let (a, b) = (from.cast::<[u8; 2]>().read(), last.cast::<[u8; 2]>().read());
                to.cast::<[u8; 2]>().write(a);
                to_last.cast::<[u8; 2]>().write(b);
            }
            4..8 => {
                let (last, to_last) = both(4);
                let (a, b) = (from.cast::<[u8; 4]>().read(), last.cast::<[u8; 4]>().read());
                to.cast::<[u8; 4]>().write(a);
                to_last.cast::<[u8; 4]>().write(b);
            }
            8..=16 => {
                let (last, to_last) = both(8);
                let (a, b) = (from.cast::<[u8; 8]>().read(), last.cast::<[u8; 8]>().read());
                to.cast::<[u8; 8]>().write(a);
                to_last.cast::<[u8; 8]>().write(b);
            }
            17..=32 => {
                let (last, to_last) = both(16);
                let (a, b) = (
                    from.cast::<[u8; 16]>().read(),
                    last.cast::<[u8; 16]>().read(),
                );
                to.cast::<[u8; 16]>().write(a);
                to_last.cast::<[u8; 16]>().write(b);
            }
            _ => to.copy_from_nonoverlapping(from, size),
        }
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

    /// One that goes on with a growing string that nothing else has.
    fn from_growing(text: JsString) -> Self {
        let text = ManuallyDrop::new(text);
        let header = text.header();
        // SAFETY: the header is there. The block is the builder's now.
        unsafe {
            assert!(
                (*header).kind == Kind::Growing && (*header).count == 1 && room_before(header) == 0,
                "nothing else has it"
            );
            Self {
                block: text.0.cast(),
                capacity: (*payload::<Growth>(header)).capacity as usize,
                length: (*header).length as usize,
                is_wide: (*header).is_wide,
                is_truncated: false,
            }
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
        let capacity = size.max(roomy(self.capacity));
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
    pub(crate) fn units(&self) -> Units<'_> {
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
        self.push_piece(Piece::Text(text));
    }

    /// Appends a piece.
    fn push_piece(&mut self, piece: Piece<'_>) {
        if piece.len() == 0 {
            return;
        }
        if !self.is_wide && piece.is_wide() {
            self.widen(piece.len());
        }
        self.reserve(piece.len());
        let mut room = self.room();
        room.write_piece(piece);
        self.length += piece.len();
    }

    /// Appends several pieces, which are likely short.
    #[inline]
    pub(crate) fn push_pieces<const N: usize>(&mut self, pieces: &[Piece<'_>; N]) {
        let mut all: [&[u8]; N] = [&[]; N];
        for (bytes, piece) in all.iter_mut().zip(pieces) {
            let Some(short) = piece.short_bytes() else {
                return self.push_any_pieces(pieces);
            };
            *bytes = short;
        }
        self.push_bytes(&all);
    }

    #[inline(never)]
    fn push_any_pieces(&mut self, pieces: &[Piece<'_>]) {
        for piece in pieces {
            self.push_piece(*piece);
        }
    }

    /// What is left of the room.
    #[inline]
    fn room(&self) -> Room {
        let size = self.size();
        // SAFETY: that is at most where the block ends.
        let next = unsafe { self.start().add(size) };
        Room::new(next, self.capacity - size, self.is_wide)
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
        let mut room = self.room();
        room.write(units);
        self.length += units.len();
    }

    /// Appends several texts of code units up to U+00FF, which are likely short.
    #[inline]
    pub(crate) fn push_bytes<const N: usize>(&mut self, all: &[&[u8]; N]) {
        let added = all.iter().map(|bytes| bytes.len()).sum::<usize>();
        if self.is_wide || self.length + added > self.capacity {
            return self.push_bytes_anew(all);
        }
        if added > 0 {
            // SAFETY: there is a block then, with room for them after the code units.
            unsafe { write_short(all, self.start().add(self.length)) };
            self.length += added;
        }
    }

    /// Appends such a text between double quotes.
    #[inline]
    pub(crate) fn push_quoted(&mut self, bytes: &[u8]) {
        let added = bytes.len() + 2;
        if self.is_wide || self.length + added > self.capacity {
            return self.push_bytes_anew(&[b"\"", bytes, b"\""]);
        }
        // SAFETY: there is a block then, with room for them after the code units.
        unsafe {
            let start = self.start().add(self.length);
            start.write(b'"');
            copy(bytes, start.add(1));
            start.add(added - 1).write(b'"');
        }
        self.length += added;
    }

    #[cold]
    #[inline(never)]
    fn push_bytes_anew(&mut self, all: &[&[u8]]) {
        for bytes in all {
            self.push_units(Units::Latin1(bytes));
        }
    }

    /// Appends the part of a string from `start` to before `end`.
    #[inline]
    pub(crate) fn push_range(&mut self, text: &JsString, start: usize, end: usize) {
        self.push_units(text.units().range(start, end));
    }

    /// Appends text.
    pub fn push_str(&mut self, text: &str) {
        if text.is_ascii() {
            self.push_bytes(&[text.as_bytes()]);
        } else {
            self.push(&JsString::from(text));
        }
    }

    /// Appends one code unit.
    #[inline]
    pub fn push_unit(&mut self, unit: u16) {
        match u8::try_from(unit) {
            Ok(unit) => self.push_bytes(&[&[unit]]),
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

    /// One that goes on with a text, which is empty until [`Self::into_text`] gives it back.
    pub(crate) fn taking(text: &mut JsString) -> Self {
        let is_growing = text.owned_kind() == (true, Kind::Growing) && {
            // SAFETY: a growing string has a header.
            unsafe { room_before(text.header()) == 0 }
        };
        if is_growing {
            return Self::from_growing(mem::replace(text, JsString::empty()));
        }
        let size = text.len() << u32::from(text.units().is_wide());
        let mut builder = Self::with_capacity(roomy(size).max(FIRST_CAPACITY));
        builder.push_units(text.units());
        *text = JsString::empty();
        builder
    }

    /// The string, with room for more.
    #[inline]
    pub(crate) fn into_text(self) -> JsString {
        if self.length == 0 || self.is_truncated {
            return self.finish();
        }
        self.into_growing()
    }

    /// A string of what there is, with no more memory than that needs.
    #[inline]
    pub(crate) fn copy(&self) -> JsString {
        match self.length {
            0 => JsString::empty(),
            length => JsString::joining(length, iter::once(self.units())),
        }
    }

    /// Drops everything, and keeps the memory.
    #[inline]
    pub(crate) fn clear(&mut self) {
        (self.length, self.is_wide, self.is_truncated) = (0, false, false);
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
        if size <= inline::MOST && !self.is_wide {
            return JsString::joining(self.length, iter::once(self.units()));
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
            payload::<Growth>(header.as_ptr()).write(Growth {
                capacity: short(this.capacity),
                used: short(this.size()),
                front: 0,
            });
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

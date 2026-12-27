//! `ArrayBuffer`, `DataView` and the typed arrays (ECMA-262 §23.2, §25.1, §25.3).

use std::{
    cell::{Cell, RefCell, RefMut},
    ops::{Deref, DerefMut, Range},
    ptr::{self, NonNull},
    sync::{Arc, atomic::Ordering},
};

use crate::{
    Attributes, BigInt, Call, Completion, JsString, ListKey, Object, PropertyKey, Symbol, Value,
    builtins::{Slots, array, callback, incompatible_receiver, shared_memory::SharedBlock},
    call, error,
    function::{get_prototype_from_constructor, named_closure},
    get_iterator_from_method, get_v, get_v_at, index_or, is_strictly_equal, key,
    length_of_array_like, number_to_uint32,
    object::version,
    operations::{Method, get_method_at},
    realm::{Intrinsics, intrinsics, is_original},
    relative_index, site,
    site::{Site, symbol_site},
    species_constructor, string_to_number, to_bigint, to_boolean, to_index, to_integer_or_infinity,
    to_number, to_object, to_string,
    trace::{Trace, Tracer},
    value::length_to_number,
};

#[derive(Debug)]
pub(crate) struct Buffer {
    /// `[[ArrayBufferData]]`: `None` when detached, and for a `SharedArrayBuffer`. That way only
    /// what finds no bytes here has to look for shared ones.
    bytes: RefCell<Option<Vec<u8>>>,
    /// Where those bytes are, and how many. 0 while they change, and always for a buffer that is
    /// immutable, so that quick ways to write an element find none.
    first: Cell<*mut u8>,
    count: Cell<usize>,
    /// `[[ArrayBufferMaxByteLength]]`, of a resizable buffer.
    max_length: Option<usize>,
    /// The memory of a `SharedArrayBuffer`.
    shared: Option<Arc<SharedBlock>>,
    /// `[[ArrayBufferIsImmutable]]`.
    is_immutable: bool,
}

impl Buffer {
    fn slots(mut bytes: Vec<u8>, max_length: Option<usize>) -> Slots {
        Slots::ArrayBuffer(Box::new(Self {
            first: Cell::new(bytes.as_mut_ptr()),
            count: Cell::new(bytes.len()),
            bytes: RefCell::new(Some(bytes)),
            max_length,
            shared: None,
            is_immutable: false,
        }))
    }

    fn immutable(bytes: Vec<u8>) -> Slots {
        Slots::ArrayBuffer(Box::new(Self {
            bytes: RefCell::new(Some(bytes)),
            first: Cell::new(ptr::null_mut()),
            count: Cell::new(0),
            max_length: None,
            shared: None,
            is_immutable: true,
        }))
    }

    fn shared(block: Arc<SharedBlock>, max_length: Option<usize>) -> Slots {
        Slots::ArrayBuffer(Box::new(Self {
            bytes: RefCell::new(None),
            first: Cell::new(ptr::null_mut()),
            count: Cell::new(0),
            max_length,
            shared: Some(block),
            is_immutable: false,
        }))
    }

    /// The bytes, for changing them, which an immutable buffer's never do.
    fn change(&self) -> Change<'_> {
        debug_assert!(!self.is_immutable, "checked by the caller");
        let bytes = self.bytes.borrow_mut();
        self.count.set(0);
        Change {
            buffer: self,
            bytes,
        }
    }

    /// Takes the bytes, which leaves it detached.
    fn take(&self) -> Option<Vec<u8>> {
        self.change().take()
    }

    /// The most bytes it can have, if its length can change.
    pub(crate) fn max_length(&self) -> Option<usize> {
        self.max_length
    }

    /// Whether it is a `SharedArrayBuffer`.
    pub(crate) fn is_shared(&self) -> bool {
        self.shared.is_some()
    }

    /// `IsImmutableBuffer`.
    #[inline]
    pub(crate) fn is_immutable(&self) -> bool {
        self.is_immutable
    }

    #[inline]
    pub(crate) fn len(&self) -> Option<usize> {
        match &*self.bytes.borrow() {
            Some(bytes) => Some(bytes.len()),
            None => self.shared_len(),
        }
    }

    #[cold]
    fn shared_len(&self) -> Option<usize> {
        self.shared.as_ref().map(|block| block.len())
    }

    /// A copy of the bytes.
    pub(crate) fn to_vec(&self) -> Vec<u8> {
        self.read(0..self.len().unwrap_or(0))
    }

    /// A copy of part of the bytes. None if it is detached.
    fn read(&self, range: Range<usize>) -> Vec<u8> {
        match (&*self.bytes.borrow(), &self.shared) {
            (Some(bytes), _) => bytes[range].to_vec(),
            (None, Some(block)) => block.read(range),
            (None, None) => Vec::new(),
        }
    }

    /// Changes part of the bytes, unless it is detached.
    fn write(&self, start: usize, new: &[u8]) {
        match (&mut *self.change(), &self.shared) {
            (Some(bytes), _) => bytes[start..start + new.len()].copy_from_slice(new),
            (None, Some(block)) => block.write(start, new),
            (None, None) => {}
        }
    }

    /// Writes the same element of `new.len()` bytes over and over from `start` to `end`.
    fn fill(&self, start: usize, end: usize, new: &[u8]) {
        match (&mut *self.change(), &self.shared) {
            (Some(bytes), _) => {
                let bytes = &mut bytes[start..end];
                if let [byte] = new {
                    bytes.fill(*byte);
                    return;
                }
                for element in bytes.chunks_exact_mut(new.len()) {
                    element.copy_from_slice(new);
                }
            }
            (None, Some(block)) => {
                for start in (start..end).step_by(new.len()) {
                    block.write(start, new);
                }
            }
            (None, None) => {}
        }
    }

    /// The bytes of an element, unless the buffer is detached.
    #[inline]
    fn element(&self, start: usize, size: usize) -> Option<[u8; 8]> {
        let bytes = self.bytes.borrow();
        let Some(bytes) = &*bytes else {
            return self.load_shared(start, size);
        };
        let mut value = [0; 8];
        value[..size].copy_from_slice(&bytes[start..start + size]);
        Some(value)
    }

    /// Reads an element of shared memory.
    #[cold]
    fn load_shared(&self, start: usize, size: usize) -> Option<[u8; 8]> {
        let block = self.shared.as_ref()?;
        Some(block.load(start, size, Ordering::Relaxed))
    }

    #[cold]
    fn store_shared(&self, start: usize, size: usize, value: [u8; 8]) {
        if let Some(block) = &self.shared {
            block.store(start, size, value, Ordering::Relaxed);
        }
    }
}

/// The bytes of a buffer while they change.
struct Change<'b> {
    buffer: &'b Buffer,
    bytes: RefMut<'b, Option<Vec<u8>>>,
}

impl Deref for Change<'_> {
    type Target = Option<Vec<u8>>;

    fn deref(&self) -> &Self::Target {
        &self.bytes
    }
}

impl DerefMut for Change<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.bytes
    }
}

impl Drop for Change<'_> {
    fn drop(&mut self) {
        if let Some(bytes) = &mut *self.bytes {
            self.buffer.first.set(bytes.as_mut_ptr());
            self.buffer.count.set(bytes.len());
        }
    }
}

fn buffer(object: &Object) -> &Buffer {
    match object.slots() {
        Slots::ArrayBuffer(buffer) => buffer,
        _ => unreachable!("views are over buffers"),
    }
}

/// Part of a buffer: `None` as length tracks the buffer's.
#[derive(Debug)]
pub(crate) struct View {
    buffer: Object,
    offset: usize,
    length: Option<usize>,
}

impl Trace for View {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.buffer.trace(tracer);
    }
}

impl View {
    /// The length in bytes, unless the view is out of the buffer's bounds.
    fn byte_length(&self) -> Option<usize> {
        let available = buffer(&self.buffer).len()?.checked_sub(self.offset)?;
        match self.length {
            Some(length) => (length <= available).then_some(length),
            None => Some(available),
        }
    }

    /// The bytes of an element, unless they are shared or out of bounds.
    #[inline]
    fn bytes_at<const N: usize>(&self, index: impl ListKey) -> Option<[u8; N]> {
        let start = index.index()?;
        self.load(start as usize)
    }

    /// The bytes that start `start` bytes into the view, unless they are shared or out of bounds.
    #[inline]
    fn load<const N: usize>(&self, start: usize) -> Option<[u8; N]> {
        let bytes = buffer(&self.buffer).bytes.borrow();
        let bytes = bytes.as_ref()?.get(self.offset..)?;
        let bytes = match self.length {
            Some(length) => bytes.get(..length)?,
            None => bytes,
        };
        bytes.get(start..)?.first_chunk().copied()
    }

    /// Replaces the bytes that `load` reads. Returns whether there are such bytes.
    #[inline]
    fn store<const N: usize>(&self, start: usize, new: [u8; N]) -> bool {
        let buffer = buffer(&self.buffer);
        if buffer.is_immutable {
            return false;
        }
        let mut bytes = buffer.change();
        let Some(bytes) = bytes
            .as_mut()
            .and_then(|bytes| bytes.get_mut(self.offset..))
        else {
            return false;
        };
        let bytes = match self.length {
            Some(length) => bytes.get_mut(..length),
            None => Some(bytes),
        };
        let place = bytes.and_then(|bytes| bytes.get_mut(start..)?.first_chunk_mut());
        place.map(|place| *place = new).is_some()
    }
}

/// The element types of Table 73.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Element {
    Int8,
    Uint8,
    Uint8Clamped,
    Int16,
    Uint16,
    Int32,
    Uint32,
    BigInt64,
    BigUint64,
    Float16,
    Float32,
    Float64,
}

impl Element {
    pub(super) const ALL: [Self; 12] = [
        Self::Int8,
        Self::Uint8,
        Self::Uint8Clamped,
        Self::Int16,
        Self::Uint16,
        Self::Int32,
        Self::Uint32,
        Self::BigInt64,
        Self::BigUint64,
        Self::Float16,
        Self::Float32,
        Self::Float64,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Int8 => "Int8Array",
            Self::Uint8 => "Uint8Array",
            Self::Uint8Clamped => "Uint8ClampedArray",
            Self::Int16 => "Int16Array",
            Self::Uint16 => "Uint16Array",
            Self::Int32 => "Int32Array",
            Self::Uint32 => "Uint32Array",
            Self::BigInt64 => "BigInt64Array",
            Self::BigUint64 => "BigUint64Array",
            Self::Float16 => "Float16Array",
            Self::Float32 => "Float32Array",
            Self::Float64 => "Float64Array",
        }
    }

    #[inline]
    pub(super) fn size(self) -> usize {
        match self {
            Self::Int8 | Self::Uint8 | Self::Uint8Clamped => 1,
            Self::Int16 | Self::Uint16 | Self::Float16 => 2,
            Self::Int32 | Self::Uint32 | Self::Float32 => 4,
            Self::BigInt64 | Self::BigUint64 | Self::Float64 => 8,
        }
    }

    pub(super) fn is_bigint(self) -> bool {
        matches!(self, Self::BigInt64 | Self::BigUint64)
    }

    /// `RawBytesToNumeric`, from little-endian bytes.
    #[inline]
    pub(super) fn read(self, bytes: &[u8]) -> Value {
        fn array<const N: usize>(bytes: &[u8]) -> [u8; N] {
            bytes.try_into().expect("as many bytes as the element has")
        }
        match self {
            Self::Int8 => i32::from(i8::from_le_bytes(array(bytes))).into(),
            Self::Uint8 | Self::Uint8Clamped => u32::from(bytes[0]).into(),
            Self::Int16 => i32::from(i16::from_le_bytes(array(bytes))).into(),
            Self::Uint16 => u32::from(u16::from_le_bytes(array(bytes))).into(),
            Self::Int32 => i32::from_le_bytes(array(bytes)).into(),
            Self::Uint32 => u32::from_le_bytes(array(bytes)).into(),
            Self::BigInt64 => BigInt::from(i64::from_le_bytes(array(bytes))).into(),
            Self::BigUint64 => BigInt::from(u64::from_le_bytes(array(bytes))).into(),
            Self::Float16 => half_to_number(u16::from_le_bytes(array(bytes))).into(),
            Self::Float32 => f64::from(f32::from_le_bytes(array(bytes))).into(),
            Self::Float64 => f64::from_le_bytes(array(bytes)).into(),
        }
    }

    /// `NumericToRawBytes`: little-endian, in the first `size` bytes.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the conversions of the element types truncate"
    )]
    pub(super) fn to_bytes(self, value: &Value) -> Completion<[u8; 8]> {
        let mut bytes = [0; 8];
        let mut put = |source: &[u8]| bytes[..source.len()].copy_from_slice(source);
        if self.is_bigint() {
            put(&to_bigint(value)?.low_bits().to_le_bytes());
            return Ok(bytes);
        }
        let number = to_number(value)?;
        match self {
            Self::Int8 | Self::Uint8 => put(&[number_to_uint32(number) as u8]),
            Self::Uint8Clamped => put(&[number.clamp(0.0, 255.0).round_ties_even() as u8]),
            Self::Int16 | Self::Uint16 => {
                put(&(number_to_uint32(number) as u16).to_le_bytes());
            }
            Self::Int32 | Self::Uint32 => put(&number_to_uint32(number).to_le_bytes()),
            Self::Float16 => put(&number_to_half(number).to_le_bytes()),
            Self::Float32 => put(&(number as f32).to_le_bytes()),
            Self::Float64 | Self::BigInt64 | Self::BigUint64 => put(&number.to_le_bytes()),
        }
        Ok(bytes)
    }
}

/// A binary16 number's value.
pub(super) fn half_to_number(bits: u16) -> f64 {
    let sign = if bits >> 15 == 1 { -1.0 } else { 1.0 };
    let exponent = i32::from(bits >> 10 & 0x1f);
    let fraction = f64::from(bits & 0x3ff);
    sign * match exponent {
        0 => fraction * 2_f64.powi(-24),
        31 if fraction == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        _ => (1024.0 + fraction) * 2_f64.powi(exponent - 25),
    }
}

/// The nearest binary16 number, ties to even.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "in range by then"
)]
pub(super) fn number_to_half(number: f64) -> u16 {
    let sign = if number.is_sign_negative() { 0x8000 } else { 0 };
    let magnitude = number.abs();
    if number.is_nan() {
        return 0x7e00;
    }
    if magnitude >= 65520.0 {
        return sign | 0x7c00;
    }
    if magnitude < 2_f64.powi(-14) {
        // Subnormal; rounding up to 1024 gives the smallest normal number.
        return sign | (magnitude * 2_f64.powi(24)).round_ties_even() as u16;
    }
    let exponent = (magnitude.to_bits() >> 52) as i32 - 1023;
    let significand = (magnitude * 2_f64.powi(10 - exponent)).round_ties_even() as u16;
    // A significand rounded up to 2048 carries into the exponent.
    sign | ((((exponent + 14) as u16) << 10) + significand)
}

/// More elements than any buffer has room for, whose bytes can still be counted.
const MOST_ELEMENTS: usize = usize::MAX >> 5;

/// A typed array's internal slots.
#[derive(Debug)]
pub(crate) struct TypedArray {
    pub(crate) element: Element,
    view: View,
    /// What `view` is of.
    buffer: NonNull<Buffer>,
    /// How many elements it has if all are in the buffer's bounds, or more than any buffer has
    /// room for if that depends on the buffer.
    count: usize,
    /// What the buffer's length has to be for that.
    end: usize,
    /// The address of the prototype that arrays of this type usually have.
    home: usize,
}

impl Trace for TypedArray {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.view.trace(tracer);
    }
}

impl TypedArray {
    fn slots(element: Element, view: View) -> Slots {
        let (count, end) = match view.length {
            Some(length) => (length / element.size(), view.offset + length),
            None => (MOST_ELEMENTS, usize::MAX),
        };
        Slots::TypedArray(Box::new(Self {
            element,
            buffer: NonNull::from(buffer(&view.buffer)),
            count,
            end,
            home: if intrinsics().is_first() {
                kind(element).0.address()
            } else {
                0
            },
            view,
        }))
    }

    /// Where an element is, unless it is in shared memory or there is none. `T` has to be as large
    /// as the elements are.
    #[inline]
    pub(super) fn place<T>(&self, index: usize) -> Option<*mut T> {
        if index >= self.count {
            return None;
        }
        // SAFETY: `view` keeps the buffer alive, whose slots never change.
        let buffer = unsafe { self.buffer.as_ref() };
        let start = self.view.offset + index * size_of::<T>();
        // SAFETY: the element is among the buffer's bytes.
        (start + size_of::<T>() <= buffer.count.get())
            .then(|| unsafe { buffer.first.get().add(start).cast() })
    }

    /// Where its first element is, and how many there are, unless they are in shared memory. `T` has
    /// to be as large as the elements are.
    pub(super) fn elements<T>(&self) -> Option<(*mut T, usize)> {
        // SAFETY: as in `place`.
        let buffer = unsafe { self.buffer.as_ref() };
        if buffer.is_shared() || buffer.is_immutable {
            return None;
        }
        let count = self.length().unwrap_or(0);
        if count == 0 {
            return Some((ptr::null_mut(), 0));
        }
        // SAFETY: the view is inside the buffer, as it has a length.
        let first = unsafe { buffer.first.get().add(self.view.offset) };
        Some((first.cast(), count))
    }

    /// The `length` of this one, which is `object`, if all elements are there and `object` is known
    /// to inherit that from the language's prototypes.
    #[inline]
    pub(crate) fn known_length(&self, object: &Object) -> Option<usize> {
        // SAFETY: as in `place`.
        let is_whole = self.end <= unsafe { self.buffer.as_ref() }.count.get();
        let is_known = object.is_heir_of(self.home)
            && object.has_no_properties()
            && LENGTHS.with(|it| it[self.element as usize].get() == version());
        (is_whole && is_known).then_some(self.count)
    }

    /// Notes that arrays of this type inherit the `length` that the language gives them, as long
    /// as nothing changes a prototype.
    pub(crate) fn note_length(&self, object: &Object) {
        if object.is_heir_of(self.home) {
            LENGTHS.with(|it| it[self.element as usize].set(version()));
        }
    }

    /// `TypedArrayLength`, or `None` when it is out of bounds or detached.
    #[inline]
    pub(crate) fn length(&self) -> Option<usize> {
        // SAFETY: as in `place`.
        let room = unsafe { self.buffer.as_ref() }.count.get();
        if self.end <= room && self.end != 0 {
            return Some(self.count);
        }
        self.view
            .byte_length()
            .map(|bytes| bytes / self.element.size())
    }

    /// Whether its elements can't change.
    pub(crate) fn is_immutable(&self) -> bool {
        // SAFETY: as in `place`.
        unsafe { self.buffer.as_ref() }.is_immutable
    }

    /// `IsTypedArrayFixedLength`.
    pub(crate) fn has_fixed_length(&self) -> bool {
        // SAFETY: as in `place`.
        let buffer = unsafe { self.buffer.as_ref() };
        self.view.length.is_some() && (buffer.max_length.is_none() || buffer.is_shared())
    }

    /// `TypedArrayGetElement`.
    pub(crate) fn get(&self, index: usize) -> Option<Value> {
        if index >= self.length()? {
            return None;
        }
        let size = self.element.size();
        let start = self.view.offset + index * size;
        let buffer = buffer(&self.view.buffer);
        match &*buffer.bytes.borrow() {
            Some(bytes) => Some(self.element.read(&bytes[start..start + size])),
            None => Some(self.element.read(&buffer.load_shared(start, size)?[..size])),
        }
    }

    /// `TypedArrayGetElement` of an element that is a Number. `None` for a `BigInt`, for one in
    /// shared memory and if there is no such element.
    #[inline]
    pub(crate) fn number(&self, index: u32) -> Option<f64> {
        let start = index as usize * self.element.size();
        Some(match self.element {
            Element::Int8 => i8::from_le_bytes(self.view.load(start)?).into(),
            Element::Uint8 | Element::Uint8Clamped => {
                u8::from_le_bytes(self.view.load(start)?).into()
            }
            Element::Int16 => i16::from_le_bytes(self.view.load(start)?).into(),
            Element::Uint16 => u16::from_le_bytes(self.view.load(start)?).into(),
            Element::Int32 => i32::from_le_bytes(self.view.load(start)?).into(),
            Element::Uint32 => u32::from_le_bytes(self.view.load(start)?).into(),
            Element::Float16 => half_to_number(u16::from_le_bytes(self.view.load(start)?)),
            Element::Float32 => f32::from_le_bytes(self.view.load(start)?).into(),
            Element::Float64 => f64::from_le_bytes(self.view.load(start)?),
            Element::BigInt64 | Element::BigUint64 => return None,
        })
    }

    /// `TypedArraySetElement` with a Number, for the elements that `number` reads. Returns
    /// whether it is one.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the conversions of the element types truncate"
    )]
    #[inline]
    pub(crate) fn set_number(&self, index: u32, new: f64) -> bool {
        let start = index as usize * self.element.size();
        match self.element {
            Element::Int8 | Element::Uint8 => self.view.store(start, [number_to_uint32(new) as u8]),
            Element::Uint8Clamped => {
                let new = new.clamp(0.0, 255.0).round_ties_even() as u8;
                self.view.store(start, [new])
            }
            Element::Int16 | Element::Uint16 => {
                let new = number_to_uint32(new) as u16;
                self.view.store(start, new.to_le_bytes())
            }
            Element::Int32 | Element::Uint32 => {
                self.view.store(start, number_to_uint32(new).to_le_bytes())
            }
            Element::Float16 => self.view.store(start, number_to_half(new).to_le_bytes()),
            Element::Float32 => self.view.store(start, (new as f32).to_le_bytes()),
            Element::Float64 => self.view.store(start, new.to_le_bytes()),
            Element::BigInt64 | Element::BigUint64 => false,
        }
    }

    /// `TypedArraySetElement`.
    pub(crate) fn set(&self, index: usize, value: &Value) -> Completion<()> {
        let value = self.element.to_bytes(value)?;
        self.set_bytes(index, value);
        Ok(())
    }

    /// Stores an element that is already in its raw form, unless there is no such element.
    pub(super) fn set_bytes(&self, index: usize, value: [u8; 8]) {
        if !self.is_immutable() && self.length().is_some_and(|length| index < length) {
            let size = self.element.size();
            let start = self.view.offset + index * size;
            let buffer = buffer(&self.view.buffer);
            match &mut *buffer.change() {
                Some(bytes) => bytes[start..start + size].copy_from_slice(&value[..size]),
                None => buffer.store_shared(start, size, value),
            }
        }
    }

    /// The shared memory an element is in, and where it is there.
    #[inline]
    pub(super) fn shared(&self, index: usize) -> Option<(&Arc<SharedBlock>, usize)> {
        let block = buffer(&self.view.buffer).shared.as_ref()?;
        Some((block, self.view.offset + index * self.element.size()))
    }

    /// The bytes of its elements.
    fn to_bytes(&self) -> Vec<u8> {
        let length = self.length().unwrap_or(0) * self.element.size();
        let start = self.view.offset;
        buffer(&self.view.buffer).read(start..start + length)
    }

    /// The bytes of the elements in `range`, which are all there.
    fn part(&self, range: Range<usize>) -> Vec<u8> {
        let size = self.element.size();
        let start = self.view.offset;
        buffer(&self.view.buffer).read(start + range.start * size..start + range.end * size)
    }

    pub(crate) fn element_size(&self) -> usize {
        self.element.size()
    }

    /// Whether it is a `Uint8Array`.
    pub(super) fn is_bytes(&self) -> bool {
        self.element == Element::Uint8
    }

    /// Stores the bytes of elements of the same type, as many as there is room for.
    pub(super) fn write_bytes(&self, index: usize, elements: &[u8]) {
        let size = self.element.size();
        let room = self.length().unwrap_or(0).saturating_sub(index) * size;
        let elements = &elements[..elements.len().min(room)];
        let start = self.view.offset + index * size;
        if !elements.is_empty() {
            buffer(&self.view.buffer).write(start, elements);
        }
    }

    /// Stores the elements in a range of an array of the same type, as many as there is room for.
    fn copy_from(&self, index: usize, source: &Self, range: Range<usize>) {
        let own = buffer(&source.view.buffer);
        if !ptr::eq(own, buffer(&self.view.buffer))
            && let Some(bytes) = &*own.bytes.borrow()
        {
            let size = source.element.size();
            let start = source.view.offset;
            let range = start + range.start * size..start + range.end * size;
            self.write_bytes(index, &bytes[range]);
        } else {
            self.write_bytes(index, &source.part(range));
        }
    }

    fn values(&self) -> Vec<Value> {
        (0..self.length().unwrap_or(0))
            .filter_map(|index| self.get(index))
            .collect()
    }
}

/// What `indexOf` returns for this value among the elements in `range`, in an array of integers up
/// to 32 bits. `None` for other objects and values, and for memory that threads share.
fn find_integer(object: &Object, range: Range<usize>, search: &Value) -> Option<f64> {
    let Slots::TypedArray(array) = object.slots() else {
        return None;
    };
    let is_integer = matches!(
        array.element,
        Element::Int8
            | Element::Uint8
            | Element::Uint8Clamped
            | Element::Int16
            | Element::Uint16
            | Element::Int32
            | Element::Uint32
    );
    let buffer = buffer(&array.view.buffer);
    if !is_integer || buffer.shared.is_some() || !matches!(search, Value::Number(_)) {
        return None;
    }
    let size = array.element.size();
    let wanted = array.element.to_bytes(search).ok()?;
    let wanted = &wanted[..size];
    if !is_strictly_equal(&array.element.read(wanted), search) {
        return Some(-1.0);
    }
    // Converting the arguments can have changed the length.
    let start = range.start;
    let end = range.end.min(array.length().unwrap_or(0));
    if start >= end {
        return Some(-1.0);
    }
    let bytes = buffer.bytes.borrow();
    let elements = &bytes.as_ref()?[array.view.offset..][start * size..end * size];
    let found = if let [byte] = wanted {
        elements.iter().position(|it| it == byte)
    } else {
        elements.chunks_exact(size).position(|it| it == wanted)
    };
    Some(found.map_or(-1.0, |index| length_to_number(start + index)))
}

/// `CanonicalNumericIndexString`: the element a key names, `usize::MAX` for one no array has.
pub(crate) fn numeric_index(key: &PropertyKey) -> Option<usize> {
    match key {
        PropertyKey::Index(index) => Some(*index as usize),
        PropertyKey::Symbol(_) => None,
        PropertyKey::String(_) => {
            let text = key.to_js_string();
            // Every numeric string starts with one of these.
            let first = text.code_unit_at(0)?;
            if !matches!(u8::try_from(first), Ok(b'-' | b'0'..=b'9' | b'I' | b'N')) {
                return None;
            }
            let canonical =
                text == *"-0" || crate::number_to_string(string_to_number(&text)) == text;
            canonical.then_some(usize::MAX)
        }
    }
}

thread_local! {
    /// For each element type, the `version` when its arrays of the first realm were last known to
    /// inherit the `length` that the language gives them.
    static LENGTHS: [Cell<u64>; 12] = const { [const { Cell::new(u64::MAX) }; 12] };
}

/// Whether a getter is the one that every typed array inherits its `length` from.
#[inline]
pub(crate) fn is_length_getter(getter: &Value) -> bool {
    is_original(&intrinsics().originals.typed_array_length, getter)
}

fn kind(element: Element) -> (Object, Object) {
    let kinds = intrinsics().typed_arrays.get();
    kinds.expect("set up with the realm")[element as usize].clone()
}

/// The most bytes a buffer can have.
const LARGEST_BUFFER: usize = (usize::MAX >> if usize::BITS > 32 { 24 } else { 2 }) + 1;

/// `AllocateArrayBuffer`.
fn allocate(length: usize) -> Completion<Vec<u8>> {
    let mut bytes = Vec::new();
    if length > LARGEST_BUFFER || bytes.try_reserve_exact(length).is_err() {
        return Err(error::range_error("Array buffer allocation failed"));
    }
    bytes.resize(length, 0);
    Ok(bytes)
}

fn new_buffer(bytes: Vec<u8>) -> Object {
    Object::with_slots(
        Some(intrinsics().array_buffer_prototype.clone()),
        Buffer::slots(bytes, None),
    )
}

/// A `Uint8Array` of its own buffer.
pub fn from_bytes(bytes: Vec<u8>) -> Object {
    uint8_array(bytes, kind(Element::Uint8).0)
}

/// A `Uint8Array` of its own buffer, with another prototype.
pub fn uint8_array(bytes: Vec<u8>, prototype: Object) -> Object {
    of_bytes(Element::Uint8, bytes, prototype)
}

/// An array of its own buffer, which holds whole elements.
fn of_bytes(element: Element, bytes: Vec<u8>, prototype: Object) -> Object {
    let length = bytes.len();
    Object::with_slots(
        Some(prototype),
        TypedArray::slots(
            element,
            View {
                buffer: new_buffer(bytes),
                offset: 0,
                length: Some(length),
            },
        ),
    )
}

/// `%Uint8Array%`.
pub fn uint8_array_constructor() -> Object {
    kind(Element::Uint8).1
}

/// Whether a value is a `Uint8Array`, or of a class that extends it.
#[inline]
pub fn is_uint8_array(value: &Value) -> bool {
    matches!(value, Value::Object(object)
        if matches!(object.slots(), Slots::TypedArray(array) if array.is_bytes()))
}

/// The `ArrayBuffer` or `SharedArrayBuffer` that a view is of, where it starts there and how many
/// bytes it shows. `None` for other values.
pub fn viewed_part(value: &Value) -> Option<(Object, usize, usize)> {
    let view = view_of(value.as_object()?.slots())?;
    Some((
        view.buffer.clone(),
        view.offset,
        view.byte_length().unwrap_or(0),
    ))
}

/// A `Uint8Array` of a part of an `ArrayBuffer` or a `SharedArrayBuffer`, which has to be in
/// bounds, with another prototype.
pub fn uint8_view(of: Object, offset: usize, length: usize, prototype: Object) -> Object {
    let view = View {
        buffer: of,
        offset,
        length: Some(length),
    };
    Object::with_slots(Some(prototype), TypedArray::slots(Element::Uint8, view))
}

/// `new Uint8Array(of, offset, length)`, which has to be in bounds.
pub fn uint8_part(of: &Value, offset: usize, length: usize) -> Value {
    let Value::Object(of) = of else {
        unreachable!("only buffers have parts")
    };
    uint8_view(of.clone(), offset, length, kind(Element::Uint8).0).into()
}

/// A new `ArrayBuffer` with these bytes.
pub fn array_buffer(bytes: Vec<u8>) -> Value {
    new_buffer(bytes).into()
}

/// How many bytes an `ArrayBuffer` or `SharedArrayBuffer` has. `None` for one that is detached, and
/// for other values.
pub fn buffer_length(value: &Value) -> Option<usize> {
    match value.as_object()?.slots() {
        Slots::ArrayBuffer(buffer) => buffer.len(),
        _ => None,
    }
}

/// `value.transfer()` of an `ArrayBuffer`.
///
/// # Errors
///
/// If it is something else, detached or immutable.
pub fn transfer_buffer(value: &Value) -> Completion {
    let method = "ArrayBuffer.prototype.transfer";
    let buffer = match value.as_object().map(Object::slots) {
        Some(Slots::ArrayBuffer(buffer)) if !buffer.is_shared() => buffer,
        _ => return Err(incompatible_receiver(method, value)),
    };
    if buffer.is_immutable {
        return Err(immutable(method));
    }
    let bytes = buffer.take().ok_or_else(|| detached(method))?;
    Ok(create_buffer(bytes, buffer.max_length).into())
}

/// The buffer behind an `ArrayBuffer` or a view, and the part of it that shows.
fn byte_range(value: &Value) -> Option<(&Buffer, Range<usize>)> {
    Some(match value.as_object()?.slots() {
        Slots::ArrayBuffer(own) => (own, 0..own.len().unwrap_or(0)),
        slots => {
            let view = view_of(slots)?;
            let length = view.byte_length().unwrap_or(0);
            (buffer(&view.buffer), view.offset..view.offset + length)
        }
    })
}

/// Reads the bytes of an `ArrayBuffer`, or of the part of one that a view shows. `None` if
/// `value` is neither. `read` can't run code of the program. What it gets of shared memory is a
/// copy.
pub fn with_bytes<T>(value: &Value, read: impl FnOnce(&[u8]) -> T) -> Option<T> {
    let (own, range) = byte_range(value)?;
    if let Some(block) = &own.shared {
        return Some(read(&block.read(range)));
    }
    let bytes = own.bytes.borrow();
    let bytes = bytes.as_deref().unwrap_or(&[]);
    Some(read(bytes.get(range).unwrap_or(&[])))
}

/// Changes the bytes [`with_bytes`] reads. `None` if they can't change, too.
pub fn with_bytes_mut<T>(value: &Value, write: impl FnOnce(&mut [u8]) -> T) -> Option<T> {
    let (own, range) = byte_range(value)?;
    if let Some(block) = &own.shared {
        let before = block.read(range.clone());
        let mut after = before.clone();
        let result = write(&mut after);
        block.write_changed(range.start, &before, &after);
        return Some(result);
    }
    if own.is_immutable {
        return None;
    }
    let mut bytes = own.change();
    let bytes = bytes.as_deref_mut().unwrap_or(&mut []);
    Some(write(bytes.get_mut(range).unwrap_or(&mut [])))
}

/// A copy of what [`with_bytes`] reads.
pub(crate) fn bytes_of(value: &Value) -> Option<Vec<u8>> {
    with_bytes(value, <[u8]>::to_vec)
}

/// A buffer like an `ArrayBuffer`, for its bytes to move to. `None` if they can't, as it is
/// detached or immutable.
pub(crate) fn empty_copy(object: &Object) -> Option<Object> {
    let own = buffer(object);
    own.len().filter(|_| !own.is_immutable)?;
    Some(Object::with_slots(
        Some(intrinsics().array_buffer_prototype.clone()),
        Buffer::slots(Vec::new(), own.max_length),
    ))
}

/// Moves an `ArrayBuffer`'s bytes to another, which leaves it detached.
pub(crate) fn move_buffer(object: &Object, target: &Object) {
    let bytes = buffer(object).take();
    *buffer(target).change() = bytes;
}

/// A copy of an `ArrayBuffer`, unless it is detached.
pub(crate) fn copy_buffer(object: &Object) -> Option<Object> {
    let own = buffer(object);
    let bytes = own.bytes.borrow().clone()?;
    Some(if own.is_immutable {
        immutable_buffer(bytes)
    } else {
        create_buffer(bytes, own.max_length)
    })
}

/// Takes the bytes out of an `ArrayBuffer` that nothing else will use, and its maximum length.
pub(crate) fn take_buffer(buffer: &Buffer) -> (Vec<u8>, Option<usize>) {
    let bytes = if buffer.is_immutable {
        buffer.bytes.borrow_mut().take()
    } else {
        buffer.take()
    };
    (bytes.unwrap_or_default(), buffer.max_length)
}

/// An `ArrayBuffer` of these bytes.
pub(crate) fn create_buffer(bytes: Vec<u8>, max_length: Option<usize>) -> Object {
    Object::with_slots(
        Some(intrinsics().array_buffer_prototype.clone()),
        Buffer::slots(bytes, max_length),
    )
}

/// `AllocateImmutableArrayBuffer`, of these bytes.
pub(crate) fn immutable_buffer(bytes: Vec<u8>) -> Object {
    Object::with_slots(
        Some(intrinsics().array_buffer_prototype.clone()),
        Buffer::immutable(bytes),
    )
}

/// The memory of a `SharedArrayBuffer`, and its maximum length.
pub(crate) fn shared_block(buffer: &Buffer) -> Option<(Arc<SharedBlock>, Option<usize>)> {
    Some((buffer.shared.clone()?, buffer.max_length))
}

/// A `SharedArrayBuffer` of memory that others may have too.
pub(crate) fn create_shared_buffer(block: Arc<SharedBlock>, max_length: Option<usize>) -> Object {
    Object::with_slots(
        Some(intrinsics().shared_array_buffer_prototype.clone()),
        Buffer::shared(block, max_length),
    )
}

/// The kind, the offset and the length of a typed array or a `DataView`.
pub(crate) fn view_parts(object: &Object) -> Option<(Option<Element>, usize, Option<usize>)> {
    match object.slots() {
        Slots::TypedArray(array) => {
            Some((Some(array.element), array.view.offset, array.view.length))
        }
        Slots::DataView(view) => Some((None, view.offset, view.length)),
        _ => None,
    }
}

/// The view that [`view_parts`] describes.
pub(crate) fn create_view(
    element: Option<Element>,
    offset: usize,
    length: Option<usize>,
    buffer: Object,
) -> Object {
    let view = View {
        buffer,
        offset,
        length,
    };
    match element {
        Some(element) => {
            Object::with_slots(Some(kind(element).0), TypedArray::slots(element, view))
        }
        None => Object::with_slots(
            Some(intrinsics().data_view_prototype.clone()),
            Slots::DataView(view),
        ),
    }
}

/// The buffer of a typed array or a `DataView`.
pub(crate) fn buffer_of(object: &Object) -> Option<Object> {
    view_of(object.slots()).map(|view| view.buffer.clone())
}

fn view_of(slots: &Slots) -> Option<&View> {
    match slots {
        Slots::TypedArray(array) => Some(&array.view),
        Slots::DataView(view) => Some(view),
        _ => None,
    }
}

pub(super) fn detached(method: &str) -> crate::Throw {
    error::type_error(&format!(
        "Cannot perform {method} on a detached ArrayBuffer"
    ))
}

/// The error for changing an `ArrayBuffer` that is immutable.
#[cold]
pub(super) fn immutable(method: &str) -> crate::Throw {
    error::type_error(&format!(
        "Cannot perform {method} on an immutable ArrayBuffer"
    ))
}

pub(super) fn set_up(realm: &Intrinsics) {
    set_up_buffer(realm);
    set_up_shared_buffer(realm);
    set_up_typed_arrays(realm);
    set_up_data_view(realm);
}

fn this_buffer<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Buffer> {
    match call.this.as_object().map(Object::slots) {
        Some(Slots::ArrayBuffer(buffer)) if !buffer.is_shared() => Ok(buffer),
        _ => Err(incompatible_receiver(
            &format!("ArrayBuffer.prototype.{method}"),
            call.this,
        )),
    }
}

fn set_up_buffer(realm: &Intrinsics) {
    let prototype = &realm.array_buffer_prototype;
    let constructor = realm.constructor("ArrayBuffer", 1, prototype, |call| {
        let Some(new_target) = call.new_target else {
            return Err(error::type_error("Constructor ArrayBuffer requires 'new'"));
        };
        let length = index_or(call.borrowed(0), || {
            error::range_error("Invalid array buffer length")
        })?;
        let max_length = max_length_option(call.borrowed(1), length)?;
        let default = &intrinsics().array_buffer_prototype;
        let prototype = get_prototype_from_constructor(new_target, default)?;
        if max_length.is_some_and(|max| max > LARGEST_BUFFER) {
            return Err(error::range_error("Array buffer allocation failed"));
        }
        let slots = Buffer::slots(allocate(length)?, max_length);
        Ok(Object::with_slots(Some(prototype), slots).into())
    });
    constructor.methods(&[("isView", 1, |call| {
        Ok(call
            .argument(0)
            .as_object()
            .is_some_and(|object| {
                matches!(object.slots(), Slots::TypedArray(_) | Slots::DataView(_))
            })
            .into())
    })]);
    constructor.getter(Symbol::species(), |call| Ok(call.this.clone()));
    prototype.getter(key!("byteLength"), |call| {
        Ok(this_buffer(call, "byteLength")?.len().unwrap_or(0).into())
    });
    prototype.getter(key!("maxByteLength"), |call| {
        let buffer = this_buffer(call, "maxByteLength")?;
        let length = buffer.len();
        Ok(length
            .map_or(0, |length| buffer.max_length.unwrap_or(length))
            .into())
    });
    prototype.getter(key!("resizable"), |call| {
        Ok(this_buffer(call, "resizable")?.max_length.is_some().into())
    });
    prototype.getter(key!("immutable"), |call| {
        Ok(this_buffer(call, "immutable")?.is_immutable.into())
    });
    prototype.getter(key!("detached"), |call| {
        Ok(this_buffer(call, "detached")?.len().is_none().into())
    });
    prototype.methods(&[
        ("slice", 2, |call| {
            let own = this_buffer(call, "slice")?;
            let method = "ArrayBuffer.prototype.slice";
            let length = own.len().ok_or_else(|| detached(method))?;
            let start = relative_index(call.borrowed(0), length, 0)?;
            let end = relative_index(call.borrowed(1), length, length)?.max(start);
            let default = &intrinsics().array_buffer_prototype;
            let default = get_v(&default.into(), &key!("constructor"))?;
            let default = default.as_object().expect("a built-in constructor");
            let constructor = species_constructor(this_object(call), default)?;
            let created = constructor.construct(&[(end - start).into()], &constructor)?;
            let target = match created.slots() {
                Slots::ArrayBuffer(buffer) if !buffer.is_shared() => buffer,
                _ => return Err(incompatible_receiver(method, &created.into())),
            };
            let room = target.len().ok_or_else(|| detached(method))?;
            if target.is_immutable {
                return Err(immutable(method));
            }
            if created == *this_object(call) {
                return Err(error::type_error(
                    "ArrayBuffer subclass returned this from species constructor",
                ));
            }
            if room < end - start {
                return Err(error::type_error(
                    "Derived ArrayBuffer constructor created a buffer which was too small",
                ));
            }
            // That constructor can have changed this buffer.
            let length = own.len().ok_or_else(|| detached(method))?;
            let part = own.read(start.min(length)..end.min(length));
            if !part.is_empty() {
                target.write(0, &part);
            }
            Ok(created.into())
        }),
        ("resize", 1, |call| {
            let buffer = this_buffer(call, "resize")?;
            let Some(max) = buffer.max_length else {
                return Err(incompatible_receiver(
                    "ArrayBuffer.prototype.resize",
                    call.this,
                ));
            };
            let length = to_index(call.borrowed(0))?;
            let mut bytes = buffer.change();
            let bytes = bytes
                .as_mut()
                .ok_or_else(|| detached("ArrayBuffer.prototype.resize"))?;
            if length > max {
                return Err(error::range_error(
                    "ArrayBuffer.prototype.resize: Invalid length parameter",
                ));
            }
            bytes.resize(length, 0);
            Ok(Value::Undefined)
        }),
        ("sliceToImmutable", 2, |call| {
            let own = this_buffer(call, "sliceToImmutable")?;
            let detached = || detached("ArrayBuffer.prototype.sliceToImmutable");
            let length = own.len().ok_or_else(detached)?;
            let start = relative_index(call.borrowed(0), length, 0)?;
            let end = relative_index(call.borrowed(1), length, length)?;
            // The arguments' conversions can have changed the length.
            if own.len().ok_or_else(detached)? < end {
                return Err(error::range_error(
                    "ArrayBuffer.prototype.sliceToImmutable: Invalid length",
                ));
            }
            Ok(immutable_buffer(own.read(start..end.max(start))).into())
        }),
        ("transfer", 0, |call| {
            let (bytes, max_length) = transfer(call, "transfer")?;
            Ok(create_buffer(bytes, max_length).into())
        }),
        ("transferToFixedLength", 0, |call| {
            let (bytes, _) = transfer(call, "transferToFixedLength")?;
            Ok(create_buffer(bytes, None).into())
        }),
        ("transferToImmutable", 0, |call| {
            let (bytes, _) = transfer(call, "transferToImmutable")?;
            Ok(immutable_buffer(bytes).into())
        }),
    ]);
    prototype.to_string_tag("ArrayBuffer");
}

/// `GetArrayBufferMaxByteLengthOption`, checked against the length.
fn max_length_option(options: &Value, length: usize) -> Completion<Option<usize>> {
    let Value::Object(_) = options else {
        return Ok(None);
    };
    let max_length = match get_v_at(options, site!("maxByteLength"))? {
        Value::Undefined => return Ok(None),
        max => to_index(&max)?,
    };
    if length > max_length {
        return Err(error::range_error("Invalid array buffer max length"));
    }
    Ok(Some(max_length))
}

fn this_shared_buffer<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Buffer> {
    match call.this.as_object().map(Object::slots) {
        Some(Slots::ArrayBuffer(buffer)) if buffer.is_shared() => Ok(buffer),
        _ => {
            let (kind, name) = method.split_once(' ').unwrap_or(("", method));
            let space = if kind.is_empty() { "" } else { " " };
            Err(incompatible_receiver(
                &format!("{kind}{space}SharedArrayBuffer.prototype.{name}"),
                call.this,
            ))
        }
    }
}

/// `SharedArrayBuffer` (§25.2), whose memory other threads can have too.
fn set_up_shared_buffer(realm: &Intrinsics) {
    let prototype = &realm.shared_array_buffer_prototype;
    let constructor = realm.constructor("SharedArrayBuffer", 1, prototype, |call| {
        let Some(new_target) = call.new_target else {
            return Err(error::type_error(
                "Constructor SharedArrayBuffer requires 'new'",
            ));
        };
        let length = index_or(call.borrowed(0), || {
            error::range_error("Invalid array buffer length")
        })?;
        let max_length = max_length_option(call.borrowed(1), length)?;
        let default = &intrinsics().shared_array_buffer_prototype;
        let prototype = get_prototype_from_constructor(new_target, default)?;
        // Memory that isn't used yet costs nothing, so all it may ever need is there at once.
        let size = max_length.unwrap_or(length);
        let block = (size <= LARGEST_BUFFER).then(|| SharedBlock::new(length, size));
        let block = block
            .flatten()
            .ok_or_else(|| error::range_error("Array buffer allocation failed"))?;
        let slots = Buffer::shared(Arc::new(block), max_length);
        Ok(Object::with_slots(Some(prototype), slots).into())
    });
    constructor.getter(Symbol::species(), |call| Ok(call.this.clone()));
    prototype.getter(key!("byteLength"), |call| {
        let buffer = this_shared_buffer(call, "get byteLength")?;
        Ok(buffer.len().unwrap_or(0).into())
    });
    prototype.getter(key!("maxByteLength"), |call| {
        let buffer = this_shared_buffer(call, "get maxByteLength")?;
        let length = buffer.len().unwrap_or(0);
        Ok(buffer.max_length.unwrap_or(length).into())
    });
    prototype.getter(key!("growable"), |call| {
        let buffer = this_shared_buffer(call, "get growable")?;
        Ok(buffer.max_length.is_some().into())
    });
    prototype.methods(&[
        ("slice", 2, |call| {
            let own = this_shared_buffer(call, "slice")?;
            let length = own.len().unwrap_or(0);
            let start = relative_index(call.borrowed(0), length, 0)?;
            let end = relative_index(call.borrowed(1), length, length)?.max(start);
            let default = get_v(
                &(&intrinsics().shared_array_buffer_prototype).into(),
                &key!("constructor"),
            )?;
            let default = default.as_object().expect("a built-in constructor");
            let constructor = species_constructor(this_object(call), default)?;
            let created = constructor.construct(&[(end - start).into()], &constructor)?;
            let target = match created.slots() {
                Slots::ArrayBuffer(buffer) if buffer.is_shared() => buffer,
                _ => {
                    return Err(incompatible_receiver(
                        "SharedArrayBuffer.prototype.slice",
                        &created.into(),
                    ));
                }
            };
            if created == *this_object(call) || target.len().unwrap_or(0) < end - start {
                return Err(error::type_error(
                    "Species constructor returned an unusable SharedArrayBuffer",
                ));
            }
            target.write(0, &own.read(start..end));
            Ok(created.into())
        }),
        ("grow", 1, |call| {
            let buffer = this_shared_buffer(call, "grow")?;
            let Some(max) = buffer.max_length else {
                return Err(incompatible_receiver(
                    "SharedArrayBuffer.prototype.grow",
                    call.this,
                ));
            };
            let length = to_index(call.borrowed(0))?;
            let grow = |block: &Arc<SharedBlock>| length <= max && block.grow(length);
            if !buffer.shared.as_ref().is_some_and(grow) {
                return Err(error::range_error(
                    "SharedArrayBuffer.prototype.grow: Invalid length parameter",
                ));
            }
            Ok(Value::Undefined)
        }),
    ]);
    prototype.to_string_tag("SharedArrayBuffer");
}

/// `ArrayBufferCopyAndDetach`: the bytes of the new buffer, and the maximum length of the old.
fn transfer(call: &Call<'_>, method: &str) -> Completion<(Vec<u8>, Option<usize>)> {
    let buffer = this_buffer(call, method)?;
    let length = match call.argument(0) {
        Value::Undefined => None,
        length => Some(to_index(&length)?),
    };
    if buffer.is_immutable {
        return Err(immutable(&format!("ArrayBuffer.prototype.{method}")));
    }
    if length.is_some_and(|length| length > LARGEST_BUFFER) {
        return Err(error::range_error("Array buffer allocation failed"));
    }
    let Some(mut bytes) = buffer.take() else {
        return Err(detached(&format!("ArrayBuffer.prototype.{method}")));
    };
    if let Some(length) = length {
        bytes.resize(length, 0);
    }
    Ok((bytes, buffer.max_length))
}

/// `ValidateTypedArray`, with the length.
fn validate<'v>(call: &Call<'v>) -> Completion<(&'v TypedArray, usize)> {
    validate_for(call.this, || method_name(call))
}

/// `ValidateTypedArray` of one that will be written to, with the length.
fn validate_writable<'v>(call: &Call<'v>) -> Completion<(&'v TypedArray, usize)> {
    check_writable(call.this, || method_name(call))?;
    validate(call)
}

fn method_name(call: &Call<'_>) -> String {
    let name = call.function.get(&key!("name"), &Value::Undefined);
    let name = name.and_then(|name| to_string(&name));
    let name = name.unwrap_or_else(|_| JsString::empty());
    format!("%TypedArray%.prototype.{name}")
}

/// Throws for a typed array whose elements can't change.
pub(super) fn check_writable(value: &Value, method: impl FnOnce() -> String) -> Completion<()> {
    match value.as_object().map(Object::slots) {
        Some(Slots::TypedArray(array)) if array.is_immutable() => Err(immutable(&method())),
        _ => Ok(()),
    }
}

fn validate_for(
    value: &Value,
    method: impl FnOnce() -> String,
) -> Completion<(&TypedArray, usize)> {
    match value.as_object().map(Object::slots) {
        Some(Slots::TypedArray(array)) => {
            let length = array.length().ok_or_else(|| detached(&method()))?;
            Ok((array, length))
        }
        _ => Err(error::type_error("this is not a typed array.")),
    }
}

/// `TypedArrayCreateSameType`.
fn create_same_type(element: Element, values: &[Value]) -> Completion {
    let (prototype, _) = kind(element);
    from_values(element, prototype, values)
}

fn from_values(element: Element, prototype: Object, values: &[Value]) -> Completion {
    let array = allocate_array(element, prototype, values.len())?;
    if let Slots::TypedArray(target) = array.slots() {
        for (index, value) in values.iter().enumerate() {
            target.set(index, value)?;
        }
    }
    Ok(array.into())
}

/// `AllocateTypedArrayBuffer`.
fn allocate_array(element: Element, prototype: Object, length: usize) -> Completion<Object> {
    let bytes = length
        .checked_mul(element.size())
        .filter(|&bytes| bytes <= LARGEST_BUFFER)
        .ok_or_else(|| {
            error::range_error(&format!(
                "Invalid typed array length: {}",
                length_to_number(length)
            ))
        })?;
    Ok(Object::with_slots(
        Some(prototype),
        TypedArray::slots(
            element,
            View {
                buffer: new_buffer(allocate(bytes)?),
                offset: 0,
                length: Some(bytes),
            },
        ),
    ))
}

/// The prototype for a new array like `this`, if nothing in the program had a say in which
/// constructor `TypedArraySpeciesCreate` finds.
fn usual_prototype(this: &Object, element: Element) -> Option<Object> {
    let (prototype, constructor) = kind(element);
    let base = constructor.get_prototype_of().ok()??;
    let is_usual = this.has_only_inherited(&prototype)
        && constructor.is_as_set_up()
        && base.is_as_set_up()
        && base.inherits_from(&intrinsics().function_prototype);
    is_usual.then_some(prototype)
}

/// `TypedArraySpeciesCreate`, of one that will be written to.
fn species_create(this: &Object, element: Element, length: usize) -> Completion<Object> {
    let constructor = species_constructor(this, &kind(element).1)?;
    let created = create_from(&constructor, length)?;
    check_content(&created, element)?;
    Ok(created)
}

fn check_content(created: &Object, element: Element) -> Completion<()> {
    if let Slots::TypedArray(array) = created.slots()
        && array.element.is_bigint() != element.is_bigint()
    {
        return Err(error::type_error("Content type mismatch"));
    }
    Ok(())
}

/// `TypedArrayCreateFromConstructor`, of one that will be written to.
fn create_from(constructor: &Object, wanted: usize) -> Completion<Object> {
    let created = constructor.construct(&[wanted.into()], constructor)?;
    let created_value = Value::from(&created);
    check_writable(&created_value, || "Construct".to_owned())?;
    let (_, length) = validate_for(&created_value, || "Construct".to_owned())?;
    if length < wanted {
        return Err(error::type_error(
            "Derived TypedArray constructor created an array which was too small",
        ));
    }
    Ok(created)
}

/// A typed array constructor.
fn construct(call: &Call<'_>, element: Element) -> Completion {
    let Some(new_target) = call.new_target else {
        return Err(error::type_error(&format!(
            "Constructor {} requires 'new'",
            element.name()
        )));
    };
    let first = call.argument(0);
    let prototype = || get_prototype_from_constructor(new_target, &kind(element).0);
    let Value::Object(source) = &first else {
        let length = index_or(&first, || {
            error::range_error(&format!(
                "Invalid typed array length: {}",
                error::describe(&first)
            ))
        })?;
        return Ok(allocate_array(element, prototype()?, length)?.into());
    };
    let prototype = prototype()?;
    match source.slots() {
        Slots::ArrayBuffer(own) => {
            let (offset, length) = view_range(call, own, element.size(), element.name())?;
            Ok(Object::with_slots(
                Some(prototype),
                TypedArray::slots(
                    element,
                    View {
                        buffer: source.clone(),
                        offset,
                        length,
                    },
                ),
            )
            .into())
        }
        Slots::TypedArray(array) => {
            if array.length().is_none() {
                return Err(detached("Construct"));
            }
            if array.element.is_bigint() != element.is_bigint() {
                return Err(error::type_error(
                    "Cannot mix BigInt and other types, use explicit conversions",
                ));
            }
            if array.element == element {
                return Ok(of_bytes(element, array.to_bytes(), prototype).into());
            }
            from_values(element, prototype, &array.values())
        }
        _ => from_object(element, prototype, &first, source),
    }
}

/// `InitializeTypedArrayFromList` or `InitializeTypedArrayFromArrayLike`.
fn from_object(element: Element, prototype: Object, source: &Value, object: &Object) -> Completion {
    let method = get_method_at(source, symbol_site!(iterator))?;
    if !method.is_undefined() {
        return from_values(element, prototype, &iterated(source, &method)?);
    }
    let length = length_of_array_like(object)?;
    if length > LARGEST_BUFFER {
        return Err(error::range_error("Array buffer allocation failed"));
    }
    let created = allocate_array(element, prototype, length)?;
    if let Slots::TypedArray(target) = created.slots() {
        for index in 0..length {
            let value = object.get(&PropertyKey::from_index(index), source)?;
            target.set(index, &value)?;
        }
    }
    Ok(created.into())
}

/// The values of an iterable object.
fn iterated(source: &Value, method: &Value) -> Completion<Vec<Value>> {
    let mut iterator = get_iterator_from_method(source, method)?;
    let mut values = Vec::new();
    while let Some(value) = iterator.step_value()? {
        values.push(value);
    }
    Ok(values)
}

/// The offset and length a view's constructor is given: arguments 1 and 2.
fn view_range(
    call: &Call<'_>,
    buffer: &Buffer,
    size: usize,
    name: &str,
) -> Completion<(usize, Option<usize>)> {
    let offset = index_or(call.borrowed(1), || {
        error::range_error(&format!("Start offset is too large for {name}"))
    })?;
    if offset % size != 0 {
        return Err(error::range_error(&format!(
            "start offset of {name} should be a multiple of {size}"
        )));
    }
    let length = match call.argument(2) {
        Value::Undefined => None,
        length => Some(to_index(&length)?),
    };
    let available = buffer.len().ok_or_else(|| detached("Construct"))?;
    let outside = || {
        error::range_error(&format!(
            "Start offset {offset} is outside the bounds of the buffer"
        ))
    };
    match length {
        None if buffer.max_length.is_some() => {
            if offset > available {
                return Err(outside());
            }
            Ok((offset, None))
        }
        None => {
            if available % size != 0 {
                return Err(error::range_error(&format!(
                    "byte length of {name} should be a multiple of {size}"
                )));
            }
            let length = available.checked_sub(offset).ok_or_else(outside)?;
            Ok((offset, Some(length)))
        }
        Some(length) => {
            let bytes = length.saturating_mul(size);
            if bytes.saturating_add(offset) > available {
                return Err(error::range_error(&format!(
                    "Invalid typed array length: {length}"
                )));
            }
            Ok((offset, Some(bytes)))
        }
    }
}

fn set_up_typed_arrays(realm: &Intrinsics) {
    macro_rules! constructors {
        ($($element:ident)*) => {
            [$(|call: &Call<'_>| construct(call, Element::$element),)*]
        };
    }
    let base_prototype = &realm.typed_array_prototype;
    let base = crate::function::builtin_constructor("TypedArray", 0, |_| {
        Err(error::type_error(
            "Abstract class TypedArray not directly constructable",
        ))
    });
    base.define(key!("prototype"), base_prototype.into(), Attributes::NONE);
    base_prototype.define(key!("constructor"), (&base).into(), Attributes::HIDDEN);
    base.getter(Symbol::species(), |call| Ok(call.this.clone()));

    let codes: [crate::Code; 12] = constructors!(Int8 Uint8 Uint8Clamped Int16 Uint16 Int32 Uint32
        BigInt64 BigUint64 Float16 Float32 Float64);
    let mut kinds = Vec::new();
    for (element, code) in Element::ALL.into_iter().zip(codes) {
        let prototype = Object::create(Some(base_prototype.clone()));
        let constructor = realm.constructor(element.name(), 3, &prototype, code);
        let _ = constructor.set_prototype_of(Some(base.clone()));
        for object in [&prototype, &constructor] {
            object.define(
                key!("BYTES_PER_ELEMENT"),
                element.size().into(),
                Attributes::NONE,
            );
        }
        if element == Element::Uint8 {
            super::base64::set_up(&constructor, &prototype);
        }
        kinds.push((prototype, constructor));
    }
    base.methods(&[
        ("from", 1, |call| {
            let Some(constructor) = call.this.as_constructor() else {
                return Err(error::type_error(&format!(
                    "{} is not a constructor",
                    error::describe(call.this)
                )));
            };
            let mapper = match call.argument(1) {
                Value::Undefined => None,
                _ => Some(callback(call, 1)?),
            };
            let source = call.borrowed(0);
            let method = get_method_at(source, symbol_site!(iterator))?;
            // What isn't iterable is read once there is something to write to.
            let (values, object) = if method.is_undefined() {
                (None, to_object(source)?)
            } else {
                (Some(iterated(source, &method)?), Object::new())
            };
            let length = match &values {
                Some(values) => values.len(),
                None => length_of_array_like(&object)?,
            };
            let created = create_from(constructor, length)?;
            let mut values = values.map(Vec::into_iter);
            for index in 0..length {
                let key = PropertyKey::from_index(index);
                let mut value = match &mut values {
                    Some(values) => values.next().unwrap_or_default(),
                    None => object.get(&key, &(&object).into())?,
                };
                if let Some(mapper) = &mapper {
                    value = self::call(mapper, call.borrowed(2), &[value, index.into()])?;
                }
                crate::set(&created, &key, value)?;
            }
            Ok(created.into())
        }),
        ("of", 0, |call| {
            let Some(constructor) = call.this.as_constructor() else {
                return Err(error::type_error(&format!(
                    "{} is not a constructor",
                    error::describe(call.this)
                )));
            };
            let created = create_from(constructor, call.arguments.len())?;
            for (index, value) in call.arguments.iter().enumerate() {
                crate::set(&created, &PropertyKey::from_index(index), value.clone())?;
            }
            Ok(created.into())
        }),
    ]);

    base_prototype.methods(&array::shared_methods::<Validated>());
    // The ones that make iterators, which look at the length themselves.
    for name in ["entries", "keys", "values"] {
        let original = realm
            .array_prototype
            .get(&name.into(), &Value::Undefined)
            .expect("just defined");
        let method = named_closure(name, 0, move |call| {
            validate(call)?;
            self::call(&original, call.this, call.arguments)
        });
        base_prototype.define(name, (&method).into(), Attributes::HIDDEN);
        if name == "values" {
            base_prototype.define(Symbol::iterator(), method.into(), Attributes::HIDDEN);
        }
    }
    let to_string = realm
        .array_prototype
        .get(&key!("toString"), &Value::Undefined)
        .expect("just defined");
    base_prototype.define(key!("toString"), to_string, Attributes::HIDDEN);
    set_up_own_methods(realm);
    base.settle();
    for (prototype, constructor) in &kinds {
        prototype.settle();
        constructor.settle();
    }
    realm.typed_arrays.set(kinds).expect("set up once");
}

/// A typed array that `ValidateTypedArray` finds nothing wrong with.
struct Validated;

impl array::Receiver for Validated {
    fn writable(call: &Call<'_>) -> Completion<(Object, usize)> {
        let (_, length) = validate_writable(call)?;
        Ok((this_object(call).clone(), length))
    }

    fn receiver(call: &Call<'_>) -> Completion<(Object, usize)> {
        let (_, length) = validate(call)?;
        Ok((this_object(call).clone(), length))
    }

    /// `undefined` for an element that isn't there any more.
    fn element(object: &Object, index: usize) -> Completion<Option<Value>> {
        let element = match object.slots() {
            Slots::TypedArray(array) => array.get(index),
            _ => None,
        };
        Ok(Some(element.unwrap_or_default()))
    }

    fn find(object: &Object, range: Range<usize>, search: &Value) -> Option<f64> {
        find_integer(object, range, search)
    }
}

/// The element type and prototype methods that differ from arrays'.
fn set_up_own_methods(realm: &Intrinsics) {
    fn this<'v>(call: &Call<'v>) -> Completion<&'v TypedArray> {
        match call.this.as_object().map(Object::slots) {
            Some(Slots::TypedArray(array)) => Ok(array),
            _ => Err(incompatible_receiver("TypedArray.prototype", call.this)),
        }
    }
    let prototype = &realm.typed_array_prototype;
    prototype.getter(key!("buffer"), |call| Ok((&this(call)?.view.buffer).into()));
    prototype.getter(key!("byteLength"), |call| {
        let array = this(call)?;
        Ok((array.length().unwrap_or(0) * array.element.size()).into())
    });
    prototype.getter(key!("byteOffset"), |call| {
        let array = this(call)?;
        Ok(array.length().map_or(0, |_| array.view.offset).into())
    });
    prototype.getter(key!("length"), |call| {
        Ok(this(call)?.length().unwrap_or(0).into())
    });
    let length = prototype.own_getter(&key!("length"));
    let _ = realm.originals.typed_array_length.set(length);
    prototype.getter(Symbol::to_string_tag(), |call| {
        Ok(this(call).ok().map(|array| array.element.name()).into())
    });
    prototype.methods(&[
        ("copyWithin", 2, |call| {
            let (array, length) = validate_writable(call)?;
            let target = relative_index(call.borrowed(0), length, 0)?;
            let start = relative_index(call.borrowed(1), length, 0)?;
            let end = relative_index(call.borrowed(2), length, length)?;
            let count = end.saturating_sub(start).min(length - target);
            if count > 0 {
                // The arguments' conversions can have changed the length.
                let (_, length) = validate(call)?;
                let part = start.min(length)..(start + count).min(length);
                array.write_bytes(target, &array.part(part));
            }
            Ok(call.this.clone())
        }),
        ("fill", 1, |call| {
            let (array, length) = validate_writable(call)?;
            let value: Value = if array.element.is_bigint() {
                to_bigint(call.borrowed(0))?.into()
            } else {
                to_number(call.borrowed(0))?.into()
            };
            let start = relative_index(call.borrowed(1), length, 0)?;
            let end = relative_index(call.borrowed(2), length, length)?;
            // The arguments' conversions can have changed the length.
            let (_, length) = validate(call)?;
            let end = end.min(length);
            if start < end {
                let size = array.element.size();
                let bytes = array.element.to_bytes(&value)?;
                let [start, end] = [start, end].map(|index| array.view.offset + index * size);
                buffer(&array.view.buffer).fill(start, end, &bytes[..size]);
            }
            Ok(call.this.clone())
        }),
        ("filter", 1, |call| {
            let (array, length) = validate(call)?;
            let predicate = callback(call, 0)?;
            let mut kept = Vec::new();
            for index in 0..length {
                let value = array.get(index).unwrap_or_default();
                let arguments = [value.clone(), index.into(), call.this.clone()];
                if to_boolean(&self::call(&predicate, call.borrowed(1), &arguments)?) {
                    kept.push(value);
                }
            }
            let created = species_create(this_object(call), array.element, kept.len())?;
            for (index, value) in kept.into_iter().enumerate() {
                crate::set(&created, &PropertyKey::from_index(index), value)?;
            }
            Ok(created.into())
        }),
        ("map", 1, |call| {
            let (array, length) = validate(call)?;
            let mapper = callback(call, 0)?;
            let created = species_create(this_object(call), array.element, length)?;
            for index in 0..length {
                let value = array.get(index).unwrap_or_default();
                let arguments = [value, index.into(), call.this.clone()];
                let mapped = self::call(&mapper, call.borrowed(1), &arguments)?;
                crate::set(&created, &PropertyKey::from_index(index), mapped)?;
            }
            Ok(created.into())
        }),
        ("set", 1, |call| {
            let array = this(call)?;
            check_writable(call.this, || method_name(call))?;
            let offset = to_integer_or_infinity(call.borrowed(1))?;
            if offset < 0.0 {
                return Err(error::range_error("offset is out of bounds"));
            }
            let length = array
                .length()
                .ok_or_else(|| detached("%TypedArray%.prototype.set"))?;
            let source = to_object(call.borrowed(0))?;
            let outside = || error::range_error("offset is out of bounds");
            let Slots::TypedArray(source) = source.slots() else {
                let count = length_of_array_like(&source)?;
                if length_to_number(count) + offset > length_to_number(length) {
                    return Err(outside());
                }
                let offset = crate::number_to_index(offset);
                for index in 0..count {
                    let value = source.get(&PropertyKey::from_index(index), &(&source).into())?;
                    array.set(offset + index, &value)?;
                }
                return Ok(Value::Undefined);
            };
            let count = source
                .length()
                .ok_or_else(|| detached("%TypedArray%.prototype.set"))?;
            if source.element.is_bigint() != array.element.is_bigint() {
                return Err(error::type_error(
                    "Cannot mix BigInt and other types, use explicit conversions",
                ));
            }
            if length_to_number(count) + offset > length_to_number(length) {
                return Err(outside());
            }
            let offset = crate::number_to_index(offset);
            if source.element == array.element {
                array.copy_from(offset, source, 0..count);
                return Ok(Value::Undefined);
            }
            for (index, value) in source.values().iter().enumerate() {
                array.set(offset + index, value)?;
            }
            Ok(Value::Undefined)
        }),
        ("slice", 2, |call| {
            let (array, length) = validate(call)?;
            let start = relative_index(call.borrowed(0), length, 0)?;
            let end = relative_index(call.borrowed(1), length, length)?.max(start);
            let count = end - start;
            // Working out the indexes can run code that detaches or shrinks the buffer.
            if array.length() == Some(length)
                && let Some(prototype) = usual_prototype(this_object(call), array.element)
            {
                return Ok(of_bytes(array.element, array.part(start..end), prototype).into());
            }
            let created = species_create(this_object(call), array.element, count)?;
            if count == 0 {
                return Ok(created.into());
            }
            // Creating the target can have changed the length.
            let (_, length) = validate(call)?;
            let end = end.min(length);
            if end <= start {
                return Ok(created.into());
            }
            if let Slots::TypedArray(target) = created.slots()
                && target.element == array.element
                && !ptr::eq(target.view.buffer.slots(), array.view.buffer.slots())
            {
                target.copy_from(0, array, start..end);
                return Ok(created.into());
            }
            for index in start..end {
                if let Some(value) = array.get(index) {
                    crate::set(&created, &PropertyKey::from_index(index - start), value)?;
                }
            }
            Ok(created.into())
        }),
        ("sort", 1, |call| {
            let comparator = comparator(call)?;
            let (array, _) = validate_writable(call)?;
            for (index, value) in sorted(array, &comparator)?.iter().enumerate() {
                array.set(index, value)?;
            }
            Ok(call.this.clone())
        }),
        ("subarray", 2, |call| {
            let array = this(call)?;
            let length = array.length().unwrap_or(0);
            let start = relative_index(call.borrowed(0), length, 0)?;
            let end = call.argument(1);
            let tracks = array.view.length.is_none() && end.is_undefined();
            let end = relative_index(&end, length, length)?.max(start);
            // Working out the indexes can run code that detaches or shrinks the buffer.
            if array.view.length.is_some()
                && array.length() == Some(length)
                && let Some(prototype) = usual_prototype(this_object(call), array.element)
            {
                let size = array.element.size();
                let view = View {
                    buffer: array.view.buffer.clone(),
                    offset: array.view.offset + start * size,
                    length: Some((end - start) * size),
                };
                let slots = TypedArray::slots(array.element, view);
                return Ok(Object::with_slots(Some(prototype), slots).into());
            }
            let mut arguments = vec![
                (&array.view.buffer).into(),
                (array.view.offset + start * array.element.size()).into(),
            ];
            if !tracks {
                arguments.push((end - start).into());
            }
            let constructor = species_constructor(this_object(call), &kind(array.element).1)?;
            let created = constructor.construct(&arguments, &constructor)?;
            validate_for(&(&created).into(), || "Construct".to_owned())?;
            check_content(&created, array.element)?;
            Ok(created.into())
        }),
        ("toReversed", 0, |call| {
            let (array, _) = validate(call)?;
            let mut values = array.values();
            values.reverse();
            create_same_type(array.element, &values)
        }),
        ("toSorted", 1, |call| {
            let comparator = comparator(call)?;
            let (array, _) = validate(call)?;
            create_same_type(array.element, &sorted(array, &comparator)?)
        }),
        ("with", 2, |call| {
            let (array, length) = validate(call)?;
            let relative = to_integer_or_infinity(call.borrowed(0))?;
            let index = if relative < 0.0 {
                length_to_number(length) + relative
            } else {
                relative
            };
            let value: Value = if array.element.is_bigint() {
                to_bigint(call.borrowed(1))?.into()
            } else {
                to_number(call.borrowed(1))?.into()
            };
            // Converting the value can have changed the length, but not that of the result.
            let length_now = array.length().unwrap_or(0);
            if index < 0.0 || index >= length_to_number(length_now) {
                return Err(error::range_error("Invalid typed array index"));
            }
            let replaced = crate::number_to_index(index);
            let values: Vec<Value> = (0..length)
                .map(|index| {
                    if index == replaced {
                        value.clone()
                    } else {
                        array.get(index).unwrap_or_default()
                    }
                })
                .collect();
            create_same_type(array.element, &values)
        }),
    ]);
}

fn this_object<'v>(call: &Call<'v>) -> &'v Object {
    call.this.as_object().expect("already validated")
}

fn comparator(call: &Call<'_>) -> Completion {
    let comparator = call.argument(0);
    if !comparator.is_undefined() && comparator.as_callable().is_none() {
        return Err(error::type_error(
            "The comparison function must be either a function or undefined",
        ));
    }
    Ok(comparator)
}

fn sorted(array: &TypedArray, comparator: &Value) -> Completion<Vec<Value>> {
    let mut values = array.values();
    if !comparator.is_undefined() {
        return array::sort(values, comparator);
    }
    values.sort_by(|a, b| match (a, b) {
        // -0 comes before +0, and NaN last.
        (Value::Number(a), Value::Number(b)) => a
            .get()
            .is_nan()
            .cmp(&b.get().is_nan())
            .then_with(|| a.get().total_cmp(&b.get())),
        (Value::BigInt(a), Value::BigInt(b)) => a.cmp(b),
        _ => std::cmp::Ordering::Equal,
    });
    Ok(values)
}

fn set_up_data_view(realm: &Intrinsics) {
    let prototype = &realm.data_view_prototype;
    realm.constructor("DataView", 1, prototype, |call| {
        let Some(new_target) = call.new_target else {
            return Err(error::type_error("Constructor DataView requires 'new'"));
        };
        let Value::Object(source) = call.argument(0) else {
            return Err(error::type_error(
                "First argument to DataView constructor must be an ArrayBuffer",
            ));
        };
        let Slots::ArrayBuffer(buffer) = source.slots() else {
            return Err(error::type_error(
                "First argument to DataView constructor must be an ArrayBuffer",
            ));
        };
        let (offset, length) = view_range(call, buffer, 1, "DataView")?;
        let default = &intrinsics().data_view_prototype;
        let prototype = get_prototype_from_constructor(new_target, default)?;
        let view = View {
            buffer: source.clone(),
            offset,
            length,
        };
        // Finding the prototype can have changed the buffer.
        if view.byte_length().is_none() {
            let available = buffer
                .len()
                .ok_or_else(|| detached("DataView constructor"))?;
            return Err(error::range_error(&if offset > available {
                format!("Start offset {offset} is outside the bounds of the buffer")
            } else {
                format!(
                    "Invalid DataView length {}",
                    error::describe(call.borrowed(2))
                )
            }));
        }
        Ok(Object::with_slots(Some(prototype), Slots::DataView(view)).into())
    });
    prototype.getter(key!("buffer"), |call| Ok((&view(call)?.buffer).into()));
    // V8 throws where the view isn't within its buffer, and Test262 expects 0.
    prototype.getter(key!("byteLength"), |call| {
        Ok(view(call)?.byte_length().unwrap_or(0).into())
    });
    prototype.getter(key!("byteOffset"), |call| {
        let view = view(call)?;
        Ok(view.byte_length().map_or(0, |_| view.offset).into())
    });
    prototype.to_string_tag("DataView");

    macro_rules! accessors {
        ($($element:ident)*) => {
            prototype.methods(&[$(
                (concat!("get", stringify!($element)), 1, |call| get_view_value(call, Element::$element)),
                (concat!("set", stringify!($element)), 2, |call| set_view_value(call, Element::$element)),
            )*]);
        };
    }
    accessors!(Int8 Uint8 Int16 Uint16 Int32 Uint32 BigInt64 BigUint64 Float16 Float32 Float64);
}

fn view<'v>(call: &Call<'v>) -> Completion<&'v View> {
    match call.this.as_object().map(Object::slots) {
        Some(Slots::DataView(view)) => Ok(view),
        _ => Err(incompatible_receiver("DataView.prototype", call.this)),
    }
}

fn get_view_value(call: &Call<'_>, element: Element) -> Completion {
    let view = view(call)?;
    let index = view_index(call.borrowed(0))?;
    read_at(view, index, to_boolean(call.borrowed(1)), element)
}

/// `GetViewValue`, of an index that is a Number.
#[cold]
fn read_view(view: &View, index: f64, little_endian: bool, element: Element) -> Completion {
    read_at(view, view_index(&index.into())?, little_endian, element)
}

#[inline]
fn read_at(view: &View, index: usize, little_endian: bool, element: Element) -> Completion {
    let start = position(view, index, element, "get")?;
    let mut value = buffer(&view.buffer)
        .element(start, element.size())
        .expect("not detached, as its length is known");
    let bytes = &mut value[..element.size()];
    if !little_endian {
        bytes.reverse();
    }
    Ok(element.read(bytes))
}

fn set_view_value(call: &Call<'_>, element: Element) -> Completion {
    write_view(view(call)?, call.arguments, element)
}

/// `SetViewValue`.
fn write_view(view: &View, arguments: &[Value], element: Element) -> Completion {
    let buffer = buffer(&view.buffer);
    if buffer.is_immutable {
        return Err(immutable(&format!("DataView.prototype.set{element:?}")));
    }
    let argument = |index| arguments.get(index).unwrap_or(&Value::Undefined);
    let index = view_index(argument(0))?;
    let mut value = element.to_bytes(argument(1))?;
    let little_endian = to_boolean(argument(2));
    let start = position(view, index, element, "set")?;
    let bytes = &mut value[..element.size()];
    if !little_endian {
        bytes.reverse();
    }
    buffer.write(start, bytes);
    Ok(Value::Undefined)
}

/// The function of a call that reads or writes a `DataView`, such as `view.getInt32(…)`.
#[derive(Debug)]
pub enum ViewMethod<'v> {
    /// The built-in method of a `DataView`, as nothing changed those.
    BuiltIn(ViewReference<'v>),
    /// Any other function.
    Other(Method<'v>),
}

/// A `DataView`.
#[derive(Debug)]
pub struct ViewReference<'v>(&'v View);

impl<'v> ViewMethod<'v> {
    /// `value.key`, where `site` is the access to one of `DataView`'s methods.
    #[inline]
    pub fn member(value: &'v Value, site: &'static Site) -> Completion<Self> {
        if let Value::Object(object) = value
            && let Slots::DataView(view) = object.slots()
            && object.has_only_inherited(&intrinsics().data_view_prototype)
        {
            return Ok(Self::BuiltIn(ViewReference(view)));
        }
        Method::member(value, site).map(Self::Other)
    }
}

/// The bytes at `index` in a `DataView` whose methods are the built-in ones, if they are there.
#[inline]
pub fn view_bytes<const N: usize>(value: &Value, index: impl ListKey) -> Option<[u8; N]> {
    let Value::Object(object) = value else {
        return None;
    };
    let Slots::DataView(view) = object.slots() else {
        return None;
    };
    let bytes = view.bytes_at(index)?;
    object
        .has_only_inherited(&intrinsics().data_view_prototype)
        .then_some(bytes)
}

/// Writes bytes at `index` in such a `DataView`. Returns whether they were there.
#[inline]
pub fn put_view_bytes<const N: usize>(value: &Value, index: impl ListKey, bytes: [u8; N]) -> bool {
    if let Value::Object(object) = value
        && let Slots::DataView(view) = object.slots()
        && let Some(start) = index.index()
    {
        object.has_only_inherited(&intrinsics().data_view_prototype)
            && view.store(start as usize, bytes)
    } else {
        false
    }
}

/// Where the bytes of a `DataView` are, for a loop that runs no code but its own.
///
/// The compiler only makes one of these where, until the loop ends, nothing can detach or resize a
/// buffer, and what holds the view keeps it.
#[derive(Debug, Clone, Copy)]
pub struct ViewBytes {
    first: *const u8,
    /// How many bytes there are, or 0 if that isn't known.
    count: usize,
    is_known: bool,
}

impl ViewBytes {
    /// Looks at what the program declares to be a `DataView`.
    pub fn of(value: &Value) -> Self {
        let found = if let Value::Object(object) = value
            && let Slots::DataView(view) = object.slots()
            && !buffer(&view.buffer).is_shared()
            && object.has_only_inherited(&intrinsics().data_view_prototype)
        {
            view.byte_length().map(|count| (view, count))
        } else {
            None
        };
        let Some((view, count)) = found else {
            return Self {
                first: ptr::null(),
                count: 0,
                is_known: false,
            };
        };
        let first = buffer(&view.buffer).first.get();
        Self {
            // SAFETY: the view is inside the buffer, as it has a length.
            first: unsafe { first.add(view.offset) },
            count,
            is_known: true,
        }
    }

    /// Whether it is such a view, of memory that isn't shared, whose methods are the language's.
    #[inline]
    #[must_use]
    pub fn is_known(&self) -> bool {
        self.is_known
    }

    /// Makes all of this look at the view again each time, because using something else that isn't
    /// known can run code.
    #[inline]
    pub fn forget(&mut self) {
        self.count = 0;
        self.is_known = false;
    }

    /// The bytes at `index`, if they are known to be there.
    #[expect(
        clippy::inline_always,
        reason = "loops are only fast if this check is part of them"
    )]
    #[inline(always)]
    pub fn read<const N: usize>(&self, index: impl ListKey) -> Option<[u8; N]> {
        let index = index.place()?;
        // One comparison is enough, as the compiler knows that no index is large enough to overflow.
        if index.checked_add(N)? > self.count {
            return None;
        }
        // SAFETY: there are `N` bytes from there on, and any are such an array.
        Some(unsafe { self.first.add(index).cast::<[u8; N]>().read() })
    }
}

/// `value.getInt32(index, is_little_endian)` or another method that reads a Rust number, whose
/// type and the method's names follow.
#[macro_export]
macro_rules! view_read {
    ($bytes:ident of $value:expr, $index:expr, $is_little_endian:expr, $number:ident, $($method:tt)*) => {
        match ($index, $is_little_endian) {
            (index, is_little_endian) => match $bytes.read(index) {
                Some(bytes) if is_little_endian => Ok($number::from_le_bytes(bytes).into()),
                Some(bytes) => Ok($number::from_be_bytes(bytes).into()),
                None => {
                    $crate::view_read!($value, index, is_little_endian, $number, $($method)*)
                }
            },
        }
    };
    ($value:expr, $index:expr, $is_little_endian:expr, $number:ident, $read:ident, $method:literal, $code:literal) => {
        match ($value, $index, $is_little_endian) {
            (value, index, is_little_endian) => match $crate::view_bytes(value, index) {
                Some(bytes) if is_little_endian => Ok($number::from_le_bytes(bytes).into()),
                Some(bytes) => Ok($number::from_be_bytes(bytes).into()),
                None => {
                    $crate::ViewMethod::member(value, $crate::site!($method)).and_then(|method| {
                        method.$read($crate::ListKey::number(index), is_little_endian, $code)
                    })
                }
            },
        }
    };
}

/// `value.setInt32(index, number, is_little_endian)` or another method that writes a Rust number,
/// whose type and the method's names follow. The first argument is how many the call has.
#[macro_export]
macro_rules! view_write {
    ($count:literal of $value:expr, $index:expr, $new:expr, $is_little_endian:expr, $number:ident, $set:ident, $method:literal, $code:literal) => {
        match ($value, $index, $new, $is_little_endian) {
            (value, index, new, is_little_endian) => {
                let element = $crate::TypedValue::<$number>::element(new);
                let bytes = if is_little_endian {
                    element.to_le_bytes()
                } else {
                    element.to_be_bytes()
                };
                if $crate::put_view_bytes(value, index, bytes) {
                    Ok($crate::Value::Undefined)
                } else {
                    $crate::ViewMethod::member(value, $crate::site!($method)).and_then(|method| {
                        method.$set(
                            &[
                                $crate::ListKey::value(index),
                                $crate::ListKey::value(new),
                                $crate::Value::boolean(is_little_endian),
                            ][..$count],
                            $code,
                        )
                    })
                }
            }
        }
    };
}

macro_rules! view_methods {
    ($($get:ident $get_at:ident $read:ident $set:ident $element:ident $number:ident $result:ident)*) => {
        impl ViewMethod<'_> {
            $(
                /// Calls the method that reads elements of this type.
                #[inline]
                pub fn $get(&self, arguments: &[Value], source: &str) -> Completion {
                    match (self, arguments) {
                        (Self::BuiltIn(_), [Value::Number(index)]) => {
                            self.$get_at(index.get(), false, source)
                        }
                        (Self::BuiltIn(view), _) => {
                            let index = view_index(arguments.first().unwrap_or(&Value::Undefined))?;
                            let little_endian = arguments.get(1).is_some_and(to_boolean);
                            read_at(view.0, index, little_endian, Element::$element)
                        }
                        (Self::Other(method), _) => method.call(arguments, source),
                    }
                }

                /// Calls the method that reads elements of this type with two arguments.
                #[inline]
                pub fn $get_at(&self, index: f64, little_endian: bool, source: &str) -> Completion {
                    match self {
                        Self::BuiltIn(view) => match view.0.bytes_at(index) {
                            Some(bytes) => Ok(Value::number(f64::from(if little_endian {
                                $number::from_le_bytes(bytes)
                            } else {
                                $number::from_be_bytes(bytes)
                            }))),
                            None => read_view(view.0, index, little_endian, Element::$element),
                        },
                        Self::Other(method) => {
                            method.call(&[index.into(), little_endian.into()], source)
                        }
                    }
                }

                /// The same, as a Rust number.
                #[inline]
                pub fn $read(
                    &self,
                    index: f64,
                    little_endian: bool,
                    source: &str,
                ) -> Completion<$result> {
                    if let Self::BuiltIn(view) = self
                        && let Some(bytes) = view.0.bytes_at(index)
                    {
                        return Ok($result::from(if little_endian {
                            $number::from_le_bytes(bytes)
                        } else {
                            $number::from_be_bytes(bytes)
                        }));
                    }
                    view_number(&self.$get_at(index, little_endian, source)?)
                }

                /// Calls the method that writes elements of this type.
                #[inline]
                pub fn $set(&self, arguments: &[Value], source: &str) -> Completion {
                    match self {
                        Self::BuiltIn(view) => write_view(view.0, arguments, Element::$element),
                        Self::Other(method) => method.call(arguments, source),
                    }
                }
            )*
        }
    };
}
view_methods! {
    get_int8 get_int8_at read_int8 set_int8 Int8 i8 i32
    get_uint8 get_uint8_at read_uint8 set_uint8 Uint8 u8 u32
    get_int16 get_int16_at read_int16 set_int16 Int16 i16 i32
    get_uint16 get_uint16_at read_uint16 set_uint16 Uint16 u16 u32
    get_int32 get_int32_at read_int32 set_int32 Int32 i32 i32
    get_uint32 get_uint32_at read_uint32 set_uint32 Uint32 u32 u32
    get_float32 get_float32_at read_float32 set_float32 Float32 f32 f64
    get_float64 get_float64_at read_float64 set_float64 Float64 f64 f64
}

/// What a method of a `DataView` returned, as a number of the type that it reads.
///
/// # Errors
///
/// A method that the program replaced can return something else, which is a `TypeError`.
pub fn view_number<T: ViewNumber>(value: &Value) -> Completion<T> {
    let number = match value {
        Value::Number(number) => T::of(number.get()),
        _ => None,
    };
    number.ok_or_else(|| {
        error::type_error(
            "A method of a DataView returned something else than a number of its type",
        )
    })
}

/// A Rust number that a method of a `DataView` gives.
pub trait ViewNumber: Sized {
    /// The same number, if this type has it.
    fn of(number: f64) -> Option<Self>;
}

impl ViewNumber for f64 {
    fn of(number: f64) -> Option<Self> {
        Some(number)
    }
}

impl ViewNumber for i32 {
    fn of(number: f64) -> Option<Self> {
        let whole = crate::number_to_int32(number);
        (f64::from(whole).to_bits() == number.to_bits()).then_some(whole)
    }
}

impl ViewNumber for u32 {
    fn of(number: f64) -> Option<Self> {
        let whole = number_to_uint32(number);
        (f64::from(whole).to_bits() == number.to_bits()).then_some(whole)
    }
}

fn view_index(value: &Value) -> Completion<usize> {
    let index = to_number(value)?;
    to_index(&index.into()).map_err(|_| outside_view())
}

#[inline]
fn position(view: &View, index: usize, element: Element, verb: &str) -> Completion<usize> {
    let length = view
        .byte_length()
        .ok_or_else(|| detached(&format!("DataView.prototype.{verb}{element:?}")))?;
    if index.saturating_add(element.size()) > length {
        return Err(outside_view());
    }
    Ok(view.offset + index)
}

#[cold]
fn outside_view() -> crate::Throw {
    error::range_error("Offset is outside the bounds of the DataView")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_precision_round_trips() {
        for bits in (0..=0x7c00_u16).chain(0x8000..=0xfc00) {
            assert_eq!(number_to_half(half_to_number(bits)), bits, "{bits:#x}");
        }
        assert_eq!(
            number_to_half(1.0 + 2_f64.powi(-11)),
            0x3c00,
            "ties to even"
        );
        assert_eq!(number_to_half(65519.0), 0x7bff);
    }
}

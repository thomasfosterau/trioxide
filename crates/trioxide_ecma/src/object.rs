//! The Object type and its internal methods (ECMA-262 §6.1.7.2, §10).
//!
//! Every object has the ordinary internal methods; the exotic ones differ by [`Slots`], the
//! object's internal slots.

use std::{
    cell::{Cell, OnceCell, RefCell, UnsafeCell},
    fmt,
    mem::ManuallyDrop,
    ops::Deref,
    ptr::{self, NonNull},
    thread::LocalKey,
};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Binding, Call, Completion, JsString, Literal, ModuleRecord, Property, PropertyKey,
    PropertyValue, Symbol, Throw, Value,
    array::{Array, Elements},
    builtins::{INLINE_SLOTS, Slots, typed_array},
    class::{ClassElements, PrivateElement, PrivateName},
    error,
    face::FacedInstance,
    heap::{self, Header},
    key,
    operations::exact_index,
    properties::{Extended, Layout, Names, Properties, Shape, Slot},
    proxy,
    realm::{intrinsics, is_intrinsic},
    site::{Chain, InstanceSite, Known, Place, ReadRun, Run, Site},
    trace::{Reference, Trace, Tracer},
    value::{Number, length_to_number},
};

/// Sentinel strong refcount for realm intrinsics that live for the rest of the program.
const IMMORTAL: u32 = u32::MAX;
/// Lower 24 bits of `ObjectBox::weak` store the weak reference count.
const WEAK_MASK: u32 = 0x00FF_FFFF;
/// Top 8 bits of `ObjectBox::weak` store the number of trailing inline property slots.
const TRAILING_SHIFT: u32 = 24;
/// Maximum trailing slots so `size_of::<ObjectBox>() + MAX_TRAILING_SLOTS * size_of::<Slot>() <= 1024`.
const MAX_TRAILING_SLOTS: usize = 56;

/// Allocator layout for an [`ObjectBox`] followed by `trailing` inline [`Slot`]s.
#[inline]
fn object_box_layout(trailing: usize) -> std::alloc::Layout {
    debug_assert!(trailing <= MAX_TRAILING_SLOTS);
    let size = size_of::<ObjectBox>() + trailing * size_of::<Slot>();
    std::alloc::Layout::from_size_align(size, align_of::<ObjectBox>()).expect("valid object layout")
}

/// Heap allocation backing an [`Object`] with `u32` strong count, packed weak count + trailing
/// slot count, and cache-line-0 header, properties, and prototype.
#[repr(C)]
struct ObjectBox {
    strong: Cell<u32>,
    weak: Cell<u32>,
    data: ManuallyDrop<Data>,
}

/// Single-threaded reference-counted pointer to [`ObjectBox`] with zero-write clones and drops for
/// [`IMMORTAL`] realm intrinsics.
struct ObjectRc(NonNull<ObjectBox>);

impl ObjectRc {
    #[inline]
    fn alloc_raw(data: Data, trailing: usize) -> NonNull<ObjectBox> {
        let layout = object_box_layout(trailing);
        // SAFETY: `layout` has non-zero size (`size_of::<ObjectBox>() > 0`).
        let raw = unsafe { std::alloc::alloc(layout) };
        let Some(ptr) = NonNull::new(raw).map(NonNull::cast::<ObjectBox>) else {
            std::alloc::handle_alloc_error(layout);
        };
        let strong = if heap::is_immortal() { IMMORTAL } else { 1 };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "trailing <= MAX_TRAILING_SLOTS <= u8::MAX"
        )]
        let weak = 1 | ((trailing as u32) << TRAILING_SHIFT);
        // SAFETY: `ptr` is properly aligned and allocated for `ObjectBox`.
        unsafe {
            ptr.as_ptr().write(ObjectBox {
                strong: Cell::new(strong),
                weak: Cell::new(weak),
                data: ManuallyDrop::new(data),
            });
        }
        ptr
    }

    #[inline]
    fn new(data: Data) -> Self {
        let ptr = Self::alloc_raw(data, 0);
        // SAFETY: `ptr` points to a freshly allocated, uniquely owned `ObjectBox`. Raw-pointer
        // field projections avoid forming `&Data`/`&mut Data` while linking `properties` to
        // `slots`'s `InlineSlots`.
        unsafe {
            let data_ptr = (&raw mut (*ptr.as_ptr()).data).cast::<Data>();
            let kept =
                UnsafeCell::raw_get((&raw mut (*data_ptr).slots).cast::<UnsafeCell<Slots>>());
            if let Slots::Ordinary(inline) = &*kept {
                let properties = &mut *(*data_ptr).properties.as_ptr();
                if properties.is_empty() && properties.capacity() == 0 {
                    properties.attach_inline(inline.as_mut_ptr(), 0, INLINE_SLOTS);
                }
            }
        }
        Self(ptr)
    }

    /// Allocates an ordinary object with `values` stored in `InlineSlots` or trailing slots.
    #[inline]
    fn new_ordinary_array<const N: usize>(
        prototype: Prototype,
        shape: &'static Shape,
        values: [Value; N],
        total: usize,
    ) -> Self {
        if total > MAX_TRAILING_SLOTS {
            let properties = if total > N {
                Properties::starting(shape, values)
            } else {
                Properties::with_shape(shape, values)
            };
            return Self::new(Data {
                header: Header::new(),
                prototype,
                properties: RefCell::new(properties),
                rare: OnceCell::new(),
                slots: Kept::new(Slots::ordinary()),
            });
        }
        let slots = values.map(Slot::Data);
        let use_inline = total <= INLINE_SLOTS;
        let (trailing, capacity) = if use_inline {
            (0, INLINE_SLOTS)
        } else {
            (total, total)
        };
        let ptr = Self::alloc_raw(
            Data {
                header: Header::new(),
                prototype,
                properties: RefCell::new(Properties::with_shape_empty(shape)),
                rare: OnceCell::new(),
                slots: Kept::new(Slots::ordinary()),
            },
            trailing,
        );
        // SAFETY: `ptr` is uniquely owned and properly sized/aligned for `capacity` slots in
        // `InlineSlots` (when `use_inline`) or immediately after `ObjectBox` (when trailing).
        unsafe {
            let data_ptr = (&raw mut (*ptr.as_ptr()).data).cast::<Data>();
            let start = if use_inline {
                let kept =
                    UnsafeCell::raw_get((&raw mut (*data_ptr).slots).cast::<UnsafeCell<Slots>>());
                let Slots::Ordinary(inline) = &*kept else {
                    unreachable!("just initialized as Ordinary");
                };
                inline.as_mut_ptr()
            } else {
                ptr.byte_add(size_of::<ObjectBox>()).cast::<Slot>()
            };
            if N > 0 {
                start.cast::<[Slot; N]>().write(slots);
            }
            let properties = &mut *(*data_ptr).properties.as_ptr();
            properties.attach_inline(start, N, capacity);
        }
        Self(ptr)
    }

    /// Allocates an ordinary object with empty inline or trailing storage for `capacity` slots.
    #[inline]
    fn new_ordinary_reserved(
        prototype: Prototype,
        rare: OnceCell<Box<RefCell<Rare>>>,
        trailing: usize,
        capacity: usize,
    ) -> Self {
        let ptr = Self::alloc_raw(
            Data {
                header: Header::new(),
                prototype,
                properties: RefCell::new(Properties::default()),
                rare,
                slots: Kept::new(Slots::ordinary()),
            },
            trailing,
        );
        // SAFETY: `ptr` is uniquely owned and sized for `capacity` uninitialized slots.
        unsafe {
            let data_ptr = (&raw mut (*ptr.as_ptr()).data).cast::<Data>();
            let start = if trailing == 0 {
                let kept =
                    UnsafeCell::raw_get((&raw mut (*data_ptr).slots).cast::<UnsafeCell<Slots>>());
                let Slots::Ordinary(inline) = &*kept else {
                    unreachable!("just initialized as Ordinary");
                };
                inline.as_mut_ptr()
            } else {
                ptr.byte_add(size_of::<ObjectBox>()).cast::<Slot>()
            };
            let properties = &mut *(*data_ptr).properties.as_ptr();
            properties.attach_inline(start, 0, capacity);
        }
        Self(ptr)
    }

    #[inline]
    fn as_ptr(&self) -> *const Data {
        // SAFETY: `self.0` points to a live `ObjectBox` whose `data` is initialized while any
        // strong reference exists; `&raw const` avoids forming a shared reference over `data`.
        unsafe { (&raw const (*self.0.as_ptr()).data).cast::<Data>() }
    }

    #[inline]
    fn ptr_eq(this: &Self, other: &Self) -> bool {
        this.0 == other.0
    }

    #[inline]
    fn strong_count(&self) -> usize {
        // SAFETY: `self.0` points to a live `ObjectBox`.
        unsafe { (*self.0.as_ptr()).strong.get() as usize }
    }

    #[cfg(test)]
    #[inline]
    fn is_immortal(&self) -> bool {
        // SAFETY: `self.0` points to a live `ObjectBox`.
        unsafe { (*self.0.as_ptr()).strong.get() == IMMORTAL }
    }

    #[inline]
    fn downgrade(&self) -> WeakObject {
        // SAFETY: `self.0` points to a live `ObjectBox`. Project fields directly without forming
        // `&ObjectBox` over `data`.
        let strong = unsafe { (*self.0.as_ptr()).strong.get() };
        if strong != IMMORTAL {
            // SAFETY: `self.0` points to a live `ObjectBox`.
            let weak_cell = unsafe { &(*self.0.as_ptr()).weak };
            let raw = weak_cell.get();
            let weak = raw & WEAK_MASK;
            assert!(weak < WEAK_MASK, "weak reference count overflow");
            weak_cell.set((raw & !WEAK_MASK) | (weak + 1));
        }
        WeakObject(self.0)
    }

    #[cold]
    #[inline(never)]
    fn drop_slow(&mut self) {
        // Compile-time check that every field of `Data` is handled by `drop_slow`.
        let _ = |Data {
                     header: _,
                     properties: _,
                     prototype: _,
                     slots: _,
                     rare: _,
                 }: Data| {};

        // SAFETY: strong count just dropped to 0, so no other strong reference exists. Project each
        // field via raw pointers so `&mut Data` is never formed while `properties` points into
        // `slots`'s inline storage, and `properties` drops its inline slots before `slots` drops.
        unsafe {
            let data = (&raw mut (*self.0.as_ptr()).data).cast::<Data>();
            if (*data).header.is_watched.get() {
                forget_chains();
            }
            if heap::is_stack_deep() {
                (*data).header.leave();
                let properties = &mut *(*data).properties.as_ptr();
                properties.spill_inline();
                let taken_properties = std::mem::take(properties);
                let prototype = (*data).prototype.replace(None);
                let rare = (*data).rare.take();
                let kept =
                    UnsafeCell::raw_get((&raw mut (*data).slots).cast::<UnsafeCell<Slots>>());
                let slots = std::mem::replace(&mut *kept, Slots::ordinary());
                ptr::drop_in_place(&raw mut (*data).header);
                ptr::drop_in_place(&raw mut (*data).properties);
                ptr::drop_in_place(&raw mut (*data).prototype);
                ptr::drop_in_place(&raw mut (*data).slots);
                ptr::drop_in_place(&raw mut (*data).rare);
                heap::free_later(heap::Freed::Contents(Contents {
                    _prototype: prototype,
                    _properties: taken_properties,
                    _rare: rare,
                    _slots: slots,
                }));
            } else {
                ptr::drop_in_place(&raw mut (*data).header);
                ptr::drop_in_place(&raw mut (*data).properties);
                ptr::drop_in_place(&raw mut (*data).prototype);
                ptr::drop_in_place(&raw mut (*data).slots);
                ptr::drop_in_place(&raw mut (*data).rare);
            }
            drop_weak(self.0);
        }
    }
}

impl Deref for ObjectRc {
    type Target = Data;

    #[inline]
    fn deref(&self) -> &Self::Target {
        // SAFETY: `self` owns a strong reference, so `data` is initialized and valid for `&self`.
        unsafe { &*self.as_ptr() }
    }
}

impl Clone for ObjectRc {
    #[inline]
    fn clone(&self) -> Self {
        // SAFETY: `self.0` points to a live `ObjectBox`.
        let strong = unsafe { &(*self.0.as_ptr()).strong };
        let count = strong.get();
        if count != IMMORTAL {
            // Saturating to IMMORTAL avoids wrapping to 0 and keeps the allocation live safely.
            strong.set(count.saturating_add(1));
        }
        Self(self.0)
    }
}

impl Drop for ObjectRc {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: `self.0` points to a live `ObjectBox`.
        let strong = unsafe { &(*self.0.as_ptr()).strong };
        let count = strong.get();
        if count == IMMORTAL {
            return;
        }
        let next = count - 1;
        strong.set(next);
        if next == 0 {
            self.drop_slow();
        }
    }
}

/// Releases one weak reference to a non-immortal `ObjectBox`, freeing the allocation when the
/// weak count reaches zero.
///
/// # Safety
///
/// Caller must own one weak reference to a live, non-immortal `ObjectBox`.
unsafe fn drop_weak(ptr: NonNull<ObjectBox>) {
    // SAFETY: caller guarantees `ptr` is valid and its weak count >= 1.
    let weak = unsafe { &(*ptr.as_ptr()).weak };
    let raw = weak.get();
    let count = (raw & WEAK_MASK) - 1;
    let trailing = (raw >> TRAILING_SHIFT) as usize;
    weak.set((raw & !WEAK_MASK) | count);
    if count == 0 {
        // SAFETY: last weak reference dropped after `Data`'s fields were dropped in place;
        // `ManuallyDrop<Data>` prevents double drop.
        unsafe {
            std::alloc::dealloc(ptr.as_ptr().cast::<u8>(), object_box_layout(trailing));
        }
    }
}

/// An object. Clones refer to the same object.
#[derive(Clone)]
pub struct Object(ObjectRc);

thread_local! {
    /// How often something changed that an access may have found in a prototype chain.
    static VERSION: Cell<u64> = const { Cell::new(0) };
}

/// Kinds of keys whose properties an object may have elsewhere than in its [`Properties`], and
/// whether it can get more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Special(u8);

impl Special {
    pub(crate) const NONE: Self = Self(0);
    pub(crate) const LENGTH: Self = Self(1);
    /// What a typed array takes for an index.
    pub(crate) const NUMERIC: Self = Self(2);
    const ANY: Self = Self(4);
    /// Not a kind of key, but there is room for it here: `[[Extensible]]` is `false`.
    const FIXED: Self = Self(16);

    #[inline]
    fn of(slots: &Slots) -> Self {
        match slots {
            // Only their indices and `length` are special, and a site's key is no index.
            Slots::Array(_) | Slots::String(_) => Self::LENGTH,
            Slots::TypedArray(_) => Self::NUMERIC,
            // Functions get their first properties when they are needed.
            Slots::Function(_)
            | Slots::BoundFunction(_)
            | Slots::Arguments(_)
            | Slots::Boxed(_)
            | Slots::Proxy(_)
            | Slots::Namespace(_)
            | Slots::Instance(_) => Self::ANY,
            _ => Self::NONE,
        }
    }

    /// Whether such an object can have something else under a key than what its [`Properties`] have
    /// there or inherit, other than under `length` or a number.
    #[inline]
    const fn is_apart(self) -> bool {
        self.0 & Self::ANY.0 != 0
    }

    /// Whether what such a key finds in the prototype chain of one object says nothing of others
    /// with the same shape and prototype.
    pub(crate) const fn is_of_some_objects(self) -> bool {
        self.0 & (Self::LENGTH.0 | Self::NUMERIC.0) != 0
    }

    /// Those that a key can be among.
    pub(crate) const fn of_key(is_length: bool, is_numeric: bool) -> Self {
        let length = if is_length { Self::LENGTH.0 } else { 0 };
        let numeric = if is_numeric { Self::NUMERIC.0 } else { 0 };
        Self(Self::ANY.0 | length | numeric)
    }

    /// The special key classes covered by either mask.
    pub(crate) const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// It changes whenever what accesses found in a prototype chain may no longer be there.
#[inline]
pub(crate) fn version() -> u64 {
    VERSION.get()
}

/// Makes every access look again for what it found in a prototype chain.
#[cold]
#[inline(never)]
fn forget_chains() {
    VERSION.set(VERSION.get() + 1);
}

/// With its reference counts, all that reading a property needs is in the first 64 bytes, which is
/// what processors read from memory at a time.
#[repr(C)]
pub(crate) struct Data {
    header: Header,
    properties: RefCell<Properties>,
    /// `[[Prototype]]`.
    prototype: Prototype,
    slots: Kept,
    rare: OnceCell<Box<RefCell<Rare>>>,
}

impl Data {
    /// `[[Extensible]]`.
    #[inline]
    const fn is_extensible(&self) -> bool {
        self.header.special.get().0 & Special::FIXED.0 == 0
    }

    /// The properties, for the shortest paths. Nothing but the few steps of a change borrows them
    /// for longer than it looks at them, and those run no code of the program and read nothing by
    /// a [`Site`], so this needn't ask whether one is under way.
    ///
    /// # Safety
    ///
    /// Nothing may change them while the reference is used.
    #[inline]
    unsafe fn properties_now(&self) -> &Properties {
        // SAFETY: only for the check, which looks at nothing else.
        debug_assert!(
            unsafe { self.properties.try_borrow_unguarded() }.is_ok(),
            "nothing reads properties while they change"
        );
        // SAFETY: nothing is changing them, and the caller sees to it that nothing will.
        unsafe { &*self.properties.as_ptr() }
    }
    /// Replaces ordinary slots with exotic `slots`, spilling any inline property slots first so
    /// overwriting `Slots::Ordinary` cannot dangle `Properties`.
    fn fill_slots(&self, slots: Slots) {
        self.properties.borrow_mut().spill_inline();
        self.slots.fill(slots);
    }
}

/// Objects are the most common allocation, so what every one has should stay small (<= 128 bytes),
/// keep its refcounts, header, properties, and prototype in the first 64-byte cache line, and keep
/// trailing inline slots aligned up to the allocator's 1024-byte ceiling.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<ObjectBox>() <= 128);
    assert!(size_of::<ObjectBox>().is_multiple_of(align_of::<Slot>()));
    assert!(align_of::<ObjectBox>() >= align_of::<Slot>());
    assert!(MAX_TRAILING_SLOTS <= u8::MAX as usize);
    assert!(size_of::<ObjectBox>() + MAX_TRAILING_SLOTS * size_of::<Slot>() <= 1024);
    assert!(std::mem::offset_of!(ObjectBox, data) + std::mem::offset_of!(Data, slots) <= 64);
};

/// What an object inherits from. No reference to it leaves here, so that takes no space to count
/// them.
struct Prototype(UnsafeCell<Option<Object>>);

impl Prototype {
    #[inline]
    const fn new(object: Option<Object>) -> Self {
        Self(UnsafeCell::new(object))
    }

    /// The object, for as long as nothing calls [`replace`](Self::replace).
    #[inline]
    unsafe fn look(&self) -> Option<&Object> {
        // SAFETY: the caller sees to it.
        unsafe { &*self.0.get() }.as_ref()
    }

    #[inline]
    fn get(&self) -> Option<Object> {
        // SAFETY: counting another reference runs no other code.
        unsafe { self.look() }.cloned()
    }

    #[inline]
    fn is(&self, object: &Object) -> bool {
        // SAFETY: comparing objects only looks at pointers.
        let own = unsafe { self.look() };
        own == Some(object)
    }

    /// A number that only this object has, to compare. Unlike its address, there is nothing to
    /// calculate.
    #[inline]
    fn identity(&self) -> usize {
        const { assert!(size_of::<Option<Object>>() == size_of::<usize>()) };
        // SAFETY: an object is a pointer, whose bits this copies without counting a reference.
        unsafe { self.0.get().cast::<*const ()>().read() }.addr()
    }

    /// The object's address, or 0.
    #[inline]
    fn address(&self) -> usize {
        // SAFETY: this only looks at the pointer.
        unsafe { self.look() }.map_or(0, Object::address)
    }

    /// Puts another object here. Dropping what this returns can run other code.
    #[inline]
    #[must_use]
    fn replace(&self, object: Option<Object>) -> Option<Object> {
        // SAFETY: `look` allows no reference while this runs, and this drops nothing.
        std::mem::replace(unsafe { &mut *self.0.get() }, object)
    }

    /// Traces the object, or drops it.
    fn trace(&self, tracer: &mut Tracer<'_>) {
        if !tracer.is_clearing() {
            // SAFETY: visiting what nodes refer to changes none of them.
            if let Some(object) = unsafe { self.look() } {
                object.trace(tracer);
            }
            return;
        }
        let _taken = self.replace(None);
    }
}

/// The internal slots of an object. They are the same for good, but an ordinary object can become the
/// face of an instance.
///
/// Of the many kinds, most objects have one of two: freeing those needs no search for what to do.
#[repr(transparent)]
struct Kept(ManuallyDrop<UnsafeCell<Slots>>);

impl Kept {
    #[inline]
    const fn new(slots: Slots) -> Self {
        Self(ManuallyDrop::new(UnsafeCell::new(slots)))
    }

    #[inline]
    fn get(&self) -> &Slots {
        // SAFETY: only `fill` changes them, when they are `Slots::Ordinary`, and callers spill
        // inline property slots first.
        unsafe { &*self.0.get() }
    }

    /// Gives an ordinary object internal slots. Caller must have spilled any inline property slots.
    fn fill(&self, slots: Slots) {
        assert!(
            matches!(self.get(), Slots::Ordinary(_)),
            "an object's slots stay"
        );
        // SAFETY: no reference to what is inside `Slots::Ordinary` exists, and it needs no drop.
        unsafe { self.0.get().write(slots) };
    }
}

impl Drop for Kept {
    #[inline]
    fn drop(&mut self) {
        #[inline(never)]
        fn free(slots: &mut Kept) {
            // SAFETY: only `drop` calls this, after which nothing uses the slots.
            unsafe { ManuallyDrop::drop(&mut slots.0) };
        }

        match self.0.get_mut() {
            Slots::Ordinary(_) => {}
            // SAFETY: nothing uses the slots after this.
            Slots::Function(function) => unsafe { ptr::drop_in_place(function) },
            _ => free(self),
        }
    }
}

/// What a freed object referred to.
pub(crate) struct Contents {
    _prototype: Option<Object>,
    _properties: Properties,
    _rare: Option<Box<RefCell<Rare>>>,
    _slots: Slots,
}

/// What few objects have.
#[derive(Default)]
struct Rare {
    /// The `[[PrivateElements]]` that the object was made with.
    class: Option<ClassElements>,
    /// The other `[[PrivateElements]]`.
    private: Vec<(PrivateName, PrivateElement)>,
    /// The values weak maps (by id) hold for this object as their key. Kept here so that they
    /// go when the object does.
    weak: FxHashMap<u64, Value>,
}

impl Trace for Rare {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        if let Some(class) = &self.class {
            class.trace(tracer);
        }
        for (_, element) in &self.private {
            element.trace(tracer);
        }
        for value in self.weak.values() {
            value.trace(tracer);
        }
    }
}

/// A reference that doesn't keep its object alive.
pub(crate) struct WeakObject(NonNull<ObjectBox>);

impl WeakObject {
    pub(crate) fn upgrade(&self) -> Option<Object> {
        // SAFETY: `self` owns a weak reference, so `ObjectBox` remains allocated.
        let strong = unsafe { &(*self.0.as_ptr()).strong };
        let count = strong.get();
        if count == 0 {
            return None;
        }
        if count != IMMORTAL {
            strong.set(count.saturating_add(1));
        }
        Some(Object(ObjectRc(self.0)))
    }
}

impl Clone for WeakObject {
    #[inline]
    fn clone(&self) -> Self {
        // SAFETY: `self` owns a weak reference, so `ObjectBox` remains allocated. Project fields
        // directly without forming `&ObjectBox` over `data`.
        let strong = unsafe { (*self.0.as_ptr()).strong.get() };
        if strong != IMMORTAL {
            // SAFETY: `self` owns a weak reference, so `ObjectBox` remains allocated.
            let weak_cell = unsafe { &(*self.0.as_ptr()).weak };
            let raw = weak_cell.get();
            let weak = raw & WEAK_MASK;
            assert!(weak < WEAK_MASK, "weak reference count overflow");
            weak_cell.set((raw & !WEAK_MASK) | (weak + 1));
        }
        Self(self.0)
    }
}

impl Drop for WeakObject {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: `self` owns a weak reference, so `ObjectBox` remains allocated.
        let strong = unsafe { (*self.0.as_ptr()).strong.get() };
        if strong == IMMORTAL {
            return;
        }
        // SAFETY: `self` owns one weak reference to this non-immortal `ObjectBox`.
        unsafe { drop_weak(self.0) };
    }
}

impl fmt::Debug for WeakObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WeakObject({:p})", self.0)
    }
}

impl fmt::Debug for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Object({:p})", ObjectRc::as_ptr(&self.0))
    }
}

/// Object identity.
impl PartialEq for Object {
    fn eq(&self, other: &Self) -> bool {
        ObjectRc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Object {}

/// A Property Descriptor (ECMA-262 §6.2.6), whose fields may be absent.
#[derive(Debug, Clone, Default)]
pub struct PropertyDescriptor {
    /// `[[Value]]`.
    pub value: Option<Value>,
    /// `[[Writable]]`.
    pub writable: Option<bool>,
    /// `[[Get]]`.
    pub get: Option<Value>,
    /// `[[Set]]`.
    pub set: Option<Value>,
    /// `[[Enumerable]]`.
    pub enumerable: Option<bool>,
    /// `[[Configurable]]`.
    pub configurable: Option<bool>,
}

impl PropertyDescriptor {
    /// `IsAccessorDescriptor`.
    pub fn is_accessor(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }

    /// `IsDataDescriptor`.
    pub fn is_data(&self) -> bool {
        self.value.is_some() || self.writable.is_some()
    }

    /// A data descriptor with every field.
    pub fn data(value: Value, attributes: Attributes) -> Self {
        Self {
            value: Some(value),
            writable: Some(attributes.writable),
            enumerable: Some(attributes.enumerable),
            configurable: Some(attributes.configurable),
            ..Self::default()
        }
    }

    /// A descriptor with only a value.
    pub fn value(value: Value) -> Self {
        Self {
            value: Some(value),
            ..Self::default()
        }
    }
}

impl From<Property> for PropertyDescriptor {
    fn from(property: Property) -> Self {
        let attributes = property.attributes;
        match property.value {
            PropertyValue::Data(value) => Self::data(value, attributes),
            PropertyValue::Accessor(get, set) => Self {
                get: Some(get),
                set: Some(set),
                enumerable: Some(attributes.enumerable),
                configurable: Some(attributes.configurable),
                ..Self::default()
            },
        }
    }
}

/// `ValidateAndApplyPropertyDescriptor`, up to storing it: the property that results from
/// applying `descriptor`, or `None` if that isn't allowed.
pub(crate) fn validate_descriptor(
    extensible: bool,
    descriptor: PropertyDescriptor,
    current: Option<&Property>,
) -> Option<Property> {
    let Some(current) = current else {
        if !extensible {
            return None;
        }
        let value = if descriptor.is_accessor() {
            PropertyValue::Accessor(
                descriptor.get.unwrap_or_default(),
                descriptor.set.unwrap_or_default(),
            )
        } else {
            PropertyValue::Data(descriptor.value.unwrap_or_default())
        };
        return Some(Property {
            value,
            attributes: Attributes {
                writable: descriptor.writable.unwrap_or(false),
                enumerable: descriptor.enumerable.unwrap_or(false),
                configurable: descriptor.configurable.unwrap_or(false),
            },
        });
    };
    let own = current.attributes;
    let was_accessor = matches!(current.value, PropertyValue::Accessor(..));
    if !own.configurable {
        if descriptor.configurable == Some(true)
            || descriptor.enumerable.is_some_and(|e| e != own.enumerable)
            || descriptor.is_accessor() && !was_accessor
            || descriptor.is_data() && was_accessor
        {
            return None;
        }
        let changes = |new: &Option<Value>, old: &Value| {
            new.as_ref().is_some_and(|new| !crate::same_value(new, old))
        };
        match &current.value {
            PropertyValue::Accessor(get, set) => {
                if changes(&descriptor.get, get) || changes(&descriptor.set, set) {
                    return None;
                }
            }
            PropertyValue::Data(value) => {
                if !own.writable
                    && (descriptor.writable == Some(true) || changes(&descriptor.value, value))
                {
                    return None;
                }
            }
        }
    }
    let mut writable = descriptor.writable.unwrap_or(own.writable);
    let value = if descriptor.is_accessor() {
        writable = false;
        let (get, set) = match &current.value {
            PropertyValue::Accessor(get, set) => (get.clone(), set.clone()),
            PropertyValue::Data(_) => Default::default(),
        };
        PropertyValue::Accessor(descriptor.get.unwrap_or(get), descriptor.set.unwrap_or(set))
    } else if descriptor.is_data() {
        let value = match &current.value {
            PropertyValue::Data(value) => value.clone(),
            PropertyValue::Accessor(..) => {
                writable = descriptor.writable.unwrap_or(false);
                Value::Undefined
            }
        };
        PropertyValue::Data(descriptor.value.unwrap_or(value))
    } else {
        current.value.clone()
    };
    Some(Property {
        value,
        attributes: Attributes {
            writable,
            enumerable: descriptor.enumerable.unwrap_or(own.enumerable),
            configurable: descriptor.configurable.unwrap_or(own.configurable),
        },
    })
}

/// What an access finds in the face of an instance.
enum FaceFound<'o> {
    /// A field of the instance, by its number.
    Field(usize),
    Other(Found<'o>),
}

/// What an access found where a property is.
enum Found<'o> {
    Value(&'o Value),
    Getter(&'o Value),
    /// What the language's own getter gives for a size.
    Size(usize),
}

impl<'o> Found<'o> {
    #[inline]
    fn of(slot: &'o Slot) -> Self {
        match slot {
            Slot::Data(value) => Self::Value(value),
            Slot::Accessor(accessor) => Self::Getter(&accessor.0),
        }
    }
}

/// Creating objects, and what the runtime keeps in them.
impl Object {
    /// `MakeBasicObject`, with internal slots.
    #[expect(
        clippy::inline_always,
        reason = "callers know the kind of slots, so all that depends on it is known there"
    )]
    #[inline(always)]
    pub(crate) fn with_slots(prototype: Option<Self>, slots: Slots) -> Self {
        // Collections get their contents later, and don't know the object they belong to.
        let is_collection = matches!(
            slots,
            Slots::Map(_)
                | Slots::Set(_)
                | Slots::WeakMap(_)
                | Slots::WeakSet(_)
                | Slots::FinalizationRegistry(_)
                | Slots::DisposableStack(_)
        );
        let special = Special::of(&slots);
        let object = Self::allocate(prototype, slots, special);
        if is_collection {
            object.add_candidate();
        }
        object
    }

    fn allocate(prototype: Option<Self>, slots: Slots, special: Special) -> Self {
        let mut properties = Properties::new();
        if special.is_apart() {
            properties.set_apart(true);
        }
        Self(ObjectRc::new(Data {
            header: Header::of_object(special),
            prototype: Prototype::new(prototype),
            properties: RefCell::new(properties),
            rare: OnceCell::new(),
            slots: Kept::new(slots),
        }))
    }

    /// `OrdinaryObjectCreate`.
    pub fn create(prototype: Option<Self>) -> Self {
        Self(ObjectRc::new(Data {
            header: Header::new(),
            prototype: Prototype::new(prototype),
            properties: RefCell::new(Properties::new()),
            rare: OnceCell::new(),
            slots: Kept::new(Slots::ordinary()),
        }))
    }

    /// An object literal's object: ordinary, inheriting from `%Object.prototype%`.
    pub fn new() -> Self {
        Self::create(Some(intrinsics().object_prototype.clone()))
    }

    /// An object literal's object with the properties of `shape`, which are plain values.
    #[inline]
    pub(crate) fn with_shape<const N: usize>(shape: &'static Shape, values: [Value; N]) -> Self {
        Self(ObjectRc::new_ordinary_array(
            Prototype::new(Some(intrinsics().object_prototype.clone())),
            shape,
            values,
            N,
        ))
    }

    /// A new object with this prototype once the assignments of `run` gave it its properties.
    #[inline]
    pub(crate) fn made<const N: usize>(
        prototype: Self,
        run: &'static Run<N>,
        values: [Value; N],
    ) -> Completion<Self> {
        let prototype = Prototype::new(Some(prototype));
        let chain = || Chain {
            first: prototype.identity(),
            version: VERSION.get(),
        };
        // The object is newer than its values, so it can't be what closes a cycle.
        if let Some(start) = Shape::start()
            && let Some(shape) = run.find(Layout::of(start), chain)
        {
            let total = N + shape.likely_more();
            return Ok(Self(ObjectRc::new_ordinary_array(
                prototype, shape, values, total,
            )));
        }
        Self::assigned(prototype.0.into_inner(), run, values)
    }

    /// The same with one assignment after the other.
    #[inline(never)]
    fn assigned<const N: usize>(
        prototype: Option<Self>,
        run: &'static Run<N>,
        values: [Value; N],
    ) -> Completion<Self> {
        let object = Value::Object(Self::create(prototype));
        crate::put_values_at(&object, run, values)?;
        let Value::Object(object) = object else {
            unreachable!("it was just made");
        };
        Ok(object)
    }

    /// The same for values whose number isn't known when the program is compiled.
    pub(crate) fn with_values(shape: &'static Shape, values: impl Iterator<Item = Value>) -> Self {
        let prototype = intrinsics().object_prototype.clone();
        Self::instance(prototype, shape, values, None)
    }

    /// An instance of a class: `values` are its properties', which `shape` names.
    pub(crate) fn instance(
        prototype: Self,
        shape: &'static Shape,
        values: impl Iterator<Item = Value>,
        class: Option<ClassElements>,
    ) -> Self {
        let rare = OnceCell::new();
        if let Some(class) = class {
            rare.get_or_init(|| {
                Box::new(RefCell::new(Rare {
                    class: Some(class),
                    ..Rare::default()
                }))
            });
        }
        let total = shape.len() + shape.likely_more();
        if total <= MAX_TRAILING_SLOTS {
            let (trailing, capacity) = if total <= INLINE_SLOTS {
                (0, INLINE_SLOTS)
            } else {
                (total, total)
            };
            let object = Self(ObjectRc::new_ordinary_reserved(
                Prototype::new(Some(prototype)),
                rare,
                trailing,
                capacity,
            ));
            object
                .0
                .properties
                .borrow_mut()
                .push_values_for_shape(shape, values);
            // The object has to be newer than what it holds.
            object.0.header.renew();
            return object;
        }
        // The object has to be newer than what it holds.
        let values = shape.list_of(values);
        Self(ObjectRc::new(Data {
            header: Header::new(),
            prototype: Prototype::new(Some(prototype)),
            properties: RefCell::new(Properties::with_values(shape, values)),
            rare,
            slots: Kept::new(Slots::ordinary()),
        }))
    }

    /// The face of an instance: its properties are `fields`, whose values the instance has.
    pub(crate) fn face(
        prototype: Self,
        slots: Slots,
        shape: Option<&'static Shape>,
        fields: &[PropertyKey],
    ) -> Self {
        let face = Self::with_slots(Some(prototype), slots);
        let mut properties = face.0.properties.borrow_mut();
        if let Some(shape) = shape {
            let values = vec![Value::Undefined; fields.len()];
            properties.replace(Properties::with_values(shape, values));
        } else {
            for key in fields {
                properties.insert(key, Property::data(Value::Undefined, Attributes::ALL));
            }
        }
        drop(properties);
        face
    }

    /// Gives the face of an instance a property that the instance has now. For a field, the value
    /// doesn't matter.
    pub(crate) fn show_property(&self, key: &PropertyKey, value: Value) {
        self.will_hold(&value);
        self.insert(key, Property::data(value, Attributes::ALL));
    }

    /// The value of an own property as an assignment leaves it: a plain value that anything can
    /// change. Only for an ordinary object.
    pub(crate) fn own_plain(&self, key: &PropertyKey) -> Option<Value> {
        let property = self.0.properties.borrow().get(key)?;
        match property.value {
            PropertyValue::Data(value) if property.attributes == Attributes::ALL => Some(value),
            _ => None,
        }
    }

    /// Makes an ordinary object the face of an instance, which has the values of the properties
    /// `fields` from now on.
    pub(crate) fn become_face(&self, slots: Slots, fields: &[PropertyKey]) {
        let special = Special::of(&slots);
        self.0.header.special.set(special);
        self.0.properties.borrow_mut().set_apart(special.is_apart());
        self.0.fill_slots(slots);
        for key in fields {
            // Nothing reads it there.
            self.show_property(key, Value::Undefined);
        }
        if self.0.header.is_watched.get() {
            forget_chains();
        }
    }

    /// The field that a property of an instance's face stands for.
    fn field(&self, key: &PropertyKey) -> Option<(&FacedInstance, usize)> {
        let Slots::Instance(instance) = self.slots() else {
            return None;
        };
        Some((instance, instance.position(key)?))
    }

    /// Has to be called when the object gets something that it can't lose, but that it would if it
    /// were made again: it may only be the face of an instance.
    #[inline]
    pub(crate) fn will_matter(&self) {
        match self.slots() {
            Slots::Instance(instance) => instance.hold(self),
            Slots::Function(function) => {
                if let Some(behind) = function.behind() {
                    behind.hold(self);
                }
            }
            _ => {}
        }
    }

    /// The shape, if the object shares its keys and has `count`.
    fn shape_with(&self, count: usize) -> Option<&'static Shape> {
        let shape = self.0.properties.borrow().shape()?;
        (shape.len() == count).then_some(shape)
    }

    pub(crate) fn header(&self) -> &Header {
        &self.0.header
    }

    /// Notes that the object may be part of a cycle.
    pub(crate) fn add_candidate(&self) {
        heap::add_candidate(Reference::Object(self));
    }

    /// Has to be called whenever the object starts to refer to `value`.
    #[inline]
    pub(crate) fn will_hold(&self, value: &Value) {
        if self.0.header.is_older_than(value) {
            self.will_hold_newer(value);
        }
    }

    #[inline(never)]
    fn will_hold_newer(&self, value: &Value) {
        if self.0.header.is_noted() {
            return;
        }
        // It doesn't refer to itself yet.
        if let Value::Object(value) = value
            && value != self
        {
            let birth = self.0.header.before();
            if value.is_from_before(birth) {
                value.0.header.predate(birth);
                return;
            }
        }
        self.add_candidate();
    }

    /// Whether the object could have been created with the number `birth`: whether all it refers to
    /// is older than that, as far as this is quick to tell.
    fn is_from_before(&self, birth: u64) -> bool {
        /// The most properties or elements that this looks at.
        const FEW: usize = 8;

        if birth == 0 || self.0.rare.get().is_some() {
            return false;
        }
        if self.0.header.is_noted() {
            // A collection finds the cycles that the object is in anyway.
            return true;
        }
        let is_older = |object: Option<&Self>| object.is_none_or(|it| !it.0.header.is_since(birth));
        // SAFETY: this only looks at the object.
        if !is_older(unsafe { self.prototype() }) {
            return false;
        }
        let elements = match self.slots() {
            Slots::Ordinary(_) => None,
            // Not if it is being changed, as in `list.push(list)`.
            Slots::Array(array) => match array.elements.try_borrow() {
                Ok(elements) => Some(elements),
                Err(_) => return false,
            },
            _ => return false,
        };
        let are_elements_older = elements.as_deref().is_none_or(|elements| {
            elements.here().is_some_and(|all| {
                let mut present = all.iter().flatten();
                all.len() <= FEW && present.all(|value| is_older(value.as_object()))
            })
        });
        let Ok(properties) = self.0.properties.try_borrow() else {
            return false;
        };
        are_elements_older
            && properties.len() <= FEW
            && (0..properties.len()).all(|position| match properties.slot_at(position) {
                Some(Slot::Data(value)) => is_older(value.as_object()),
                _ => false,
            })
    }

    fn will_hold_property(&self, property: &Property) {
        match &property.value {
            PropertyValue::Data(value) => self.will_hold(value),
            PropertyValue::Accessor(get, set) => {
                self.will_hold(get);
                self.will_hold(set);
            }
        }
    }

    pub(crate) fn slots(&self) -> &Slots {
        self.0.slots.get()
    }

    pub(crate) fn downgrade(&self) -> WeakObject {
        ObjectRc::downgrade(&self.0)
    }

    /// The object's address, unique while it lives.
    pub fn address(&self) -> usize {
        ObjectRc::as_ptr(&self.0).addr()
    }

    /// How many counted references there are to the object.
    pub(crate) fn strong_count(&self) -> usize {
        ObjectRc::strong_count(&self.0)
    }

    /// Whether this object is an immortal realm intrinsic with no refcount writes.
    #[cfg(test)]
    pub(crate) fn is_immortal(&self) -> bool {
        self.0.is_immortal()
    }

    /// Traces what the object refers to.
    pub(crate) fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        self.0.prototype.trace(tracer);
        tracer.cell(&self.0.properties);
        if let Some(rare) = self.0.rare.get() {
            tracer.cell(rare);
        }
        self.0.slots.get().trace(tracer);
    }

    /// Whether the object has a `[[Call]]` internal method.
    pub fn is_callable(&self) -> bool {
        match self.slots() {
            Slots::Function(_) | Slots::BoundFunction(_) => true,
            Slots::Proxy(proxy) => proxy.callable,
            _ => false,
        }
    }

    /// Whether the object has a `[[Construct]]` internal method.
    pub fn is_constructor(&self) -> bool {
        match self.slots() {
            Slots::Function(function) => function.is_constructor(),
            Slots::BoundFunction(bound) => bound.target.is_constructor(),
            Slots::Proxy(proxy) => proxy.constructor,
            _ => false,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&Array> {
        match self.slots() {
            Slots::Array(array) => Some(array),
            _ => None,
        }
    }

    /// Whether defining `key` comes down to storing it.
    #[inline]
    pub(crate) fn is_ordinary_without(&self, key: &PropertyKey) -> bool {
        matches!(self.slots(), Slots::Ordinary(_))
            && self.0.is_extensible()
            && self.0.properties.borrow().slot(key).is_none()
    }

    /// Gives an array an element with the attributes that assignment gives, if that comes down to
    /// storing it. Else it gives the value back.
    #[inline]
    pub(crate) fn store_element(&self, index: u32, value: Value) -> Result<(), Value> {
        let Slots::Array(array) = self.slots() else {
            return Err(value);
        };
        if !self.0.is_extensible() || !array.length_writable.get() {
            return Err(value);
        }
        self.will_hold(&value);
        array.store(index, value)
    }

    /// What `Object.keys` gives for an ordinary object without array indices, or for an array with
    /// nothing but its elements.
    #[inline]
    pub(crate) fn plain_names<T>(&self, of: impl Fn(JsString) -> T) -> Option<Vec<T>> {
        let properties = self.0.properties.borrow();
        match self.slots() {
            Slots::Ordinary(_) => properties.enumerable_names(of),
            Slots::Array(array) if properties.is_empty() => Some(array.index_names(of)),
            _ => None,
        }
    }

    /// The names that [`plain_names`](Self::plain_names) gives, without a list where that is
    /// possible.
    #[inline]
    pub(crate) fn shared_names(&self) -> Option<Names> {
        match self.slots() {
            Slots::Ordinary(_) => self.0.properties.borrow().shared_names(),
            _ => None,
        }
    }

    /// How many names [`plain_names`](Self::plain_names) gives.
    pub(crate) fn count_plain_names(&self) -> Option<u32> {
        let properties = self.0.properties.borrow();
        match self.slots() {
            Slots::Ordinary(_) => properties.count_enumerable_names(),
            Slots::Array(array) if properties.is_empty() => Some(array.count_indices()),
            _ => None,
        }
    }

    /// Whether it is an ordinary object or an array, and none of its keys is a Symbol. Only looks
    /// at objects with few properties.
    pub(crate) fn is_without_symbols(&self) -> bool {
        matches!(self.slots(), Slots::Ordinary(_) | Slots::Array(_))
            && self.0.properties.borrow().has_no_symbols()
    }

    /// Stores a property without any checks.
    pub(crate) fn store(&self, key: &PropertyKey, property: Property) {
        self.will_hold_property(&property);
        self.will_matter();
        if let (Some(array), PropertyKey::Index(index)) = (self.as_array(), key) {
            if let PropertyValue::Data(value) = &property.value
                && property.attributes == Attributes::ALL
                && array.store(*index, value.clone()).is_ok()
            {
                return;
            }
            if array.is_frozen() {
                // Only the same can be defined again.
                return;
            }
            self.make_sparse(array);
            array.grow_to(*index);
        }
        self.insert(key, property);
    }

    /// Moves an array's elements to its properties, where they can have any attributes.
    fn make_sparse(&self, array: &Array) {
        let mut elements = array.elements.borrow_mut();
        if let Elements::Dense(dense) = &mut *elements {
            let length = u32::try_from(dense.len()).unwrap_or(u32::MAX);
            let mut properties = self.0.properties.borrow_mut();
            for (index, value) in (0..).zip(std::mem::take(dense)) {
                if let Some(value) = value {
                    properties.insert(
                        &PropertyKey::Index(index),
                        Property::data(value, Attributes::ALL),
                    );
                }
            }
            *elements = Elements::Sparse(length);
        }
    }

    /// Defines a property on an object being set up, which nothing can observe yet.
    pub(crate) fn define(&self, key: impl Into<PropertyKey>, value: Value, attributes: Attributes) {
        self.materialize();
        self.store(&key.into(), Property::data(value, attributes));
    }

    /// Functions get their own properties when something first looks at them, and so do objects
    /// that hold instances.
    fn materialize(&self) {
        match self.slots() {
            Slots::Function(function) => function.materialize(self),
            Slots::BoundFunction(function) => function.materialize(self),
            Slots::Arguments(arguments) => arguments.materialize(self),
            Slots::Boxed(boxed) => {
                boxed.materialize(self);
            }
            _ => {}
        }
    }

    /// Whether it is an object that `Error` or one of its subclasses made.
    pub(crate) fn is_error(&self) -> bool {
        match self.slots() {
            Slots::Error(_) => true,
            Slots::Boxed(boxed) => boxed.is_error(),
            _ => false,
        }
    }

    /// Whether it is an object without internal slots, as programs see it.
    pub(crate) fn is_ordinary(&self) -> bool {
        match self.slots() {
            Slots::Ordinary(_) | Slots::Instance(_) => true,
            Slots::Boxed(boxed) => !boxed.is_error(),
            _ => false,
        }
    }

    /// What it inherits from, if it isn't a proxy.
    pub(crate) fn parent(&self) -> Option<Self> {
        self.0.prototype.get()
    }

    /// The value of an own property that isn't special.
    pub(crate) fn stored(&self, key: &PropertyKey) -> Option<Value> {
        match self.0.properties.borrow().get(key)?.value {
            PropertyValue::Data(value) => Some(value),
            PropertyValue::Accessor(..) => None,
        }
    }

    /// Notes that a built-in object has the properties that it should start with.
    pub(crate) fn settle(&self) {
        self.materialize();
        self.0.properties.borrow_mut().settle();
    }

    /// Whether a built-in object still has the properties that it started with.
    #[inline]
    pub(crate) fn is_as_set_up(&self) -> bool {
        !self.0.properties.borrow().is_changed()
    }

    /// Whether `prototype` is what the object inherits from.
    #[inline]
    pub(crate) fn inherits_from(&self, prototype: &Self) -> bool {
        self.0.prototype.is(prototype)
    }

    /// Whether nothing that an array inherits from has elements, which setting a new one would
    /// find: an accessor, or one that can't be written.
    #[inline]
    pub(crate) fn inherits_no_elements(&self) -> bool {
        let crate::realm::Intrinsics {
            array_prototype,
            object_prototype,
            ..
        } = intrinsics();
        self.inherits_from(array_prototype)
            && array_prototype.inherits_from(object_prototype)
            && array_prototype.has_no_elements()
            && (object_prototype.is_as_set_up() || object_prototype.has_no_elements())
            || self.inherits_no_elements_from_others()
    }

    fn has_no_elements(&self) -> bool {
        match self.slots() {
            Slots::Array(array) => {
                array.length() == 0 && (self.is_as_set_up() || self.has_no_index())
            }
            Slots::Ordinary(_) => self.has_no_index(),
            _ => false,
        }
    }

    fn has_no_index(&self) -> bool {
        let keys = self.0.properties.borrow().keys();
        !keys.iter().any(|key| matches!(key, PropertyKey::Index(_)))
    }

    #[cold]
    fn inherits_no_elements_from_others(&self) -> bool {
        let mut next = self.parent();
        while let Some(object) = next {
            if !object.has_no_elements() {
                return false;
            }
            next = object.parent();
        }
        true
    }

    /// Whether the own property `key` is enumerable, if there is one.
    pub(crate) fn is_own_enumerable(&self, key: &PropertyKey) -> Completion<Option<bool>> {
        if matches!(self.slots(), Slots::Ordinary(_)) {
            return Ok(self.0.properties.borrow().is_enumerable(key));
        }
        let property = self.get_own_property(key)?;
        Ok(property.map(|property| property.attributes.enumerable))
    }

    /// Whether the prototype chain is known to have no properties that `for…in` visits, which
    /// is so for most objects.
    pub(crate) fn inherits_no_enumerable(&self) -> bool {
        // A proxy's prototype is up to its handler.
        if matches!(self.slots(), Slots::Proxy(_)) {
            return false;
        }
        let mut next = self.0.prototype.get();
        while let Some(object) = next {
            let is_known = matches!(object.slots(), Slots::Ordinary(_))
                && !object.0.properties.borrow().has_enumerable();
            if !is_known {
                return false;
            }
            let prototype = object.0.prototype.get();
            next = prototype;
        }
        true
    }

    /// Whether the object at an [`address`](Self::address) is its prototype.
    #[inline]
    pub(crate) fn is_heir_of(&self, address: usize) -> bool {
        self.0.prototype.address() == address
    }

    /// Whether it has no properties of its own in [`Properties`].
    #[inline]
    pub(crate) fn has_no_properties(&self) -> bool {
        // SAFETY: this changes none.
        unsafe { self.properties() }.is_empty()
    }

    /// Whether all its properties are those that `prototype`, a built-in object, started with.
    #[inline]
    pub(crate) fn has_only_inherited(&self, prototype: &Self) -> bool {
        self.0.properties.borrow().is_empty()
            && self.inherits_from(prototype)
            && prototype.is_as_set_up()
    }

    /// Whether an object inherits from `prototype` and has only the first property that all of
    /// its kind start with.
    pub(crate) fn has_only_first(&self, prototype: &Self) -> bool {
        self.0.properties.borrow().len() == 1 && self.inherits_from(prototype)
    }

    /// The shape of an ordinary object, if it shares its keys and none is an array index.
    pub(crate) fn plain_shape(&self) -> Option<&'static Shape> {
        if !matches!(self.slots(), Slots::Ordinary(_)) {
            return None;
        }
        self.0.properties.borrow().shape()
    }

    /// The layout of an ordinary object.
    pub(crate) fn plain_layout(&self) -> Option<Layout> {
        matches!(self.slots(), Slots::Ordinary(_)).then(|| self.0.properties.borrow().layout())
    }

    /// The keys of an ordinary object that `for…in` visits, and its layout.
    pub(crate) fn plain_enumerable(&self) -> Option<(Vec<PropertyKey>, Layout)> {
        if !matches!(self.slots(), Slots::Ordinary(_)) {
            return None;
        }
        let properties = self.0.properties.borrow();
        Some((properties.enumerable_keys(), properties.layout()))
    }

    /// What a data property holds, by its position in the object's shape. `None` if that is no
    /// longer `shape`.
    pub(crate) fn value_in_shape(&self, shape: &'static Shape, position: usize) -> Option<Value> {
        let properties = self.0.properties.borrow();
        if !ptr::eq(properties.shape()?, shape) {
            return None;
        }
        match properties.slot_at(position)? {
            Slot::Data(value) => Some(value.clone()),
            Slot::Accessor(_) => None,
        }
    }

    /// The object's own properties, without those that its internal slots stand for.
    pub(crate) fn plain_properties(&self) -> std::cell::Ref<'_, Properties> {
        self.0.properties.borrow()
    }

    /// Gives an object without properties, which nothing refers to yet, its first one.
    pub(crate) fn start(&self, key: &PropertyKey, property: Property) {
        self.0.properties.borrow_mut().insert(key, property);
    }

    /// Gives an object without properties, which nothing refers to yet, those of a literal.
    pub(crate) fn start_with<const N: usize>(&self, literal: &'static Literal, values: [Value; N]) {
        self.0.header.renew();
        if let Some(shape) = literal.shape() {
            self.0.properties.borrow_mut().fill_shape(shape, values);
            return;
        }
        for (key, value) in literal.keys().iter().zip(values) {
            self.define(key, value, Attributes::ALL);
        }
    }

    /// Copies the enumerable properties of `source`, if that can't run any code: if it is an
    /// ordinary object without accessors or Symbols that shares its keys. Returns whether it is.
    pub(crate) fn copy_plain(&self, source: &Self, excluded: &[PropertyKey]) -> bool {
        if !matches!(source.slots(), Slots::Ordinary(_))
            || !matches!(self.slots(), Slots::Ordinary(_))
        {
            return false;
        }
        if self == source {
            return true;
        }
        if excluded.is_empty() && self.shape_with(0).is_some() {
            let source_props = source.0.properties.borrow();
            if let Some(shape) = source_props.plain_copy_shape() {
                if self.strong_count() == 1 {
                    // Nothing else can refer to the literal yet.
                    self.0.header.renew();
                } else {
                    for value in source_props.values() {
                        self.will_hold(value);
                    }
                }
                self.0
                    .properties
                    .borrow_mut()
                    .copy_from_plain(shape, &source_props);
                return true;
            }
        }
        // Only where nothing else can refer to the literal yet.
        let before = if excluded.is_empty() {
            self.literal_shape()
        } else {
            None
        };
        if before.is_some() {
            let mut own = self.0.properties.borrow_mut();
            let replaced = own.merge(&source.0.properties.borrow());
            // Freeing the old values can run into this object again.
            drop(own);
            if replaced.is_some() {
                self.0.header.renew();
                return true;
            }
        }
        let Some((shape, values)) = source.0.properties.borrow().copied() else {
            return false;
        };
        for (entry, value) in shape.entries().iter().zip(values) {
            if entry.attributes.enumerable && !excluded.contains(&entry.key) {
                self.literal_property(entry.key.clone(), value);
            }
        }
        if let Some(before) = before {
            self.0.properties.borrow().remember_merged(before, shape);
        }
        true
    }

    /// Assigns the enumerable properties of `source`, if [`copy_plain`](Self::copy_plain) can and
    /// that comes to the same: if no setter runs and every property can be written. Returns
    /// whether it did.
    pub(crate) fn assign_plain(&self, source: &Self) -> bool {
        if self == source || !matches!(self.slots(), Slots::Ordinary(_)) {
            return false;
        }
        let Some(shape) = source.plain_shape() else {
            return false;
        };
        let is_simple = {
            let own = self.0.properties.borrow();
            let entries = shape.entries().iter();
            entries
                .filter(|entry| entry.attributes.enumerable)
                .all(|entry| match own.position(&entry.key) {
                    Some(position) => {
                        own.entries()[position].attributes == Attributes::ALL
                            && !own.is_accessor(position)
                    }
                    None => self.0.is_extensible() && self.inherits_none_of(&entry.key),
                })
        };
        if !is_simple || !self.copy_plain(source, &[]) {
            return false;
        }
        self.changed();
        true
    }

    /// Whether everything that it inherits from is an ordinary object without `key`.
    fn inherits_none_of(&self, key: &PropertyKey) -> bool {
        let mut next = self.0.prototype.get();
        while let Some(object) = next {
            let is_without = matches!(object.slots(), Slots::Ordinary(_))
                && object.0.properties.borrow().position(key).is_none();
            if !is_without {
                return false;
            }
            let prototype = object.0.prototype.get();
            next = prototype;
        }
        true
    }

    /// The enumerable properties, if listing them can't run any code: if it is an ordinary object
    /// without accessors or Symbols that shares its keys.
    pub(crate) fn plain_entries(&self) -> Option<Vec<(PropertyKey, Value)>> {
        if !matches!(self.slots(), Slots::Ordinary(_)) {
            return None;
        }
        let (shape, values) = self.0.properties.borrow().copied()?;
        let entries = shape.entries().iter().zip(values);
        let enumerable = entries.filter(|(entry, _)| entry.attributes.enumerable);
        Some(
            enumerable
                .map(|(entry, value)| (entry.key.clone(), value))
                .collect(),
        )
    }

    /// Adds a property an object literal declares.
    pub fn literal_property(&self, key: PropertyKey, value: Value) {
        if self.strong_count() == 1 && self.0.header.is_older_than(&value) {
            // Nothing else can refer to the literal yet.
            self.0.header.renew();
        }
        self.define(key, value, Attributes::ALL);
    }

    /// The shape of what an object literal makes, if nothing else refers to it yet.
    #[inline]
    pub(crate) fn literal_shape(&self) -> Option<&'static Shape> {
        if self.strong_count() != 1 {
            return None;
        }
        self.0.properties.borrow().shape()
    }

    /// Adds properties an object literal declares to an object with a
    /// [`literal_shape`](Self::literal_shape).
    #[inline]
    pub(crate) fn extend_literal<const N: usize>(&self, known: &Extended, mut values: [Value; N]) {
        // Newer than the values, it can't be what closes a cycle.
        self.0.header.renew();
        self.0.properties.borrow_mut().extend(known, &mut values);
    }

    /// Adds a getter an object literal declares, which doesn't use `super`: it doesn't know its
    /// object, with which it would be a cycle.
    pub fn literal_getter(&self, key: &PropertyKey, getter: Object) {
        self.literal_accessor(key, getter.into(), |accessor| &mut accessor.0);
    }

    /// Adds a setter as [`literal_getter`](Self::literal_getter) does a getter.
    pub fn literal_setter(&self, key: &PropertyKey, setter: Object) {
        self.literal_accessor(key, setter.into(), |accessor| &mut accessor.1);
    }

    fn literal_accessor(
        &self,
        key: &PropertyKey,
        function: Value,
        half: fn(&mut (Value, Value)) -> &mut Value,
    ) {
        if self.strong_count() == 1 && self.0.header.is_older_than(&function) {
            self.0.header.renew();
        }
        self.will_hold(&function);
        let mut properties = self.0.properties.borrow_mut();
        if let Some(accessor) = properties.accessor_mut(key) {
            let old = std::mem::replace(half(accessor), function);
            drop(properties);
            drop(old);
            return;
        }
        drop(properties);
        let mut accessor = (Value::Undefined, Value::Undefined);
        *half(&mut accessor) = function;
        let property = Property {
            value: PropertyValue::Accessor(accessor.0, accessor.1),
            attributes: Attributes {
                writable: false,
                ..Attributes::ALL
            },
        };
        self.store(key, property);
    }

    /// Adds a property that the object has a copy of.
    pub fn copied_property(&self, key: PropertyKey, value: Value) {
        if matches!(self.slots(), Slots::Boxed(_)) {
            // Assigning it wouldn't change the instance.
            let attributes = Attributes {
                writable: false,
                ..Attributes::ALL
            };
            self.define(key, value, attributes);
        } else {
            self.literal_property(key, value);
        }
    }

    pub(crate) fn define_on_map(&self, key: &PropertyKey, property: Property) {
        self.will_hold_property(&property);
        self.insert(key, property);
    }

    /// Gives a function that has no properties yet its first two.
    pub(crate) fn define_length_and_name(&self, length: impl Into<Value>, name: JsString) {
        thread_local!(static SHAPE: Cell<Option<&'static Shape>> = const { Cell::new(None) });
        let (length, name) = (length.into(), Value::from(name));
        let is_empty = self.shape_with(0).is_some();
        if is_empty && let Some(shape) = SHAPE.get() {
            *self.0.properties.borrow_mut() = Properties::starting(shape, [length, name]);
            self.changed();
            return;
        }
        let define = |key, value| {
            self.define_on_map(&key, Property::data(value, Attributes::CONFIGURABLE));
        };
        define(key!("length"), length);
        define(key!("name"), name);
        if is_empty {
            SHAPE.set(self.shape_with(2));
        }
    }

    pub(crate) fn weak_entry(&self, map: u64) -> Option<Value> {
        self.0.rare.get()?.borrow().weak.get(&map).cloned()
    }

    pub(crate) fn set_weak_entry(&self, map: u64, value: Value) {
        self.will_hold(&value);
        self.will_matter();
        self.rare_mut(|rare| rare.weak.insert(map, value));
    }

    pub(crate) fn remove_weak_entry(&self, map: u64) -> bool {
        self.rare_mut(|rare| rare.weak.remove(&map).is_some())
    }

    fn rare_mut<R>(&self, change: impl FnOnce(&mut Rare) -> R) -> R {
        change(&mut self.0.rare.get_or_init(Box::default).borrow_mut())
    }

    /// `PrivateElementFind`.
    pub(crate) fn private_element(&self, name: &PrivateName) -> Option<PrivateElement> {
        let rare = self.0.rare.get()?.borrow();
        if let Some(element) = rare.class.as_ref().and_then(|it| it.element(name)) {
            return Some(element);
        }
        let (_, element) = rare.private.iter().find(|(own, _)| own == name)?;
        Some(element.clone())
    }

    /// What a private field holds, if the object has it and it is one.
    #[inline]
    pub fn private_field(&self, name: &PrivateName) -> Option<Value> {
        let rare = self.0.rare.get()?.borrow();
        if let Some(value) = rare.class.as_ref().and_then(|it| it.field(name)) {
            return Some(value.clone());
        }
        match rare.private.iter().find(|(own, _)| own == name)? {
            (_, PrivateElement::Field(value)) => Some(value.clone()),
            _ => None,
        }
    }

    /// The same where it is stored. Nothing may run while the reference is used that could change it.
    #[inline]
    pub(crate) fn peek_private_field(&self, name: &PrivateName) -> Option<&Value> {
        // SAFETY: callers keep to what this asks.
        let rare = unsafe { self.0.rare.get()?.try_borrow_unguarded() }.ok()?;
        if let Some(value) = rare.class.as_ref().and_then(|it| it.field(name)) {
            return Some(value);
        }
        match rare.private.iter().find(|(own, _)| own == name)? {
            (_, PrivateElement::Field(value)) => Some(value),
            _ => None,
        }
    }

    /// Assigns a private field, or gives the value back if there is none.
    pub(crate) fn replace_private_field(
        &self,
        name: &PrivateName,
        value: Value,
    ) -> Result<(), Value> {
        self.will_hold(&value);
        let mut rare = self.0.rare.get().map(|it| it.borrow_mut());
        let field = rare.as_mut().and_then(|rare| {
            let rare = &mut **rare;
            if let Some(value) = rare.class.as_mut().and_then(|it| it.field_mut(name)) {
                return Some(value);
            }
            match rare.private.iter_mut().find(|(own, _)| own == name)? {
                (_, PrivateElement::Field(value)) => Some(value),
                _ => None,
            }
        });
        match field {
            Some(own) => {
                let old = std::mem::replace(own, value);
                // Freeing the old value can run into this object again.
                drop(rare);
                drop(old);
                Ok(())
            }
            None => Err(value),
        }
    }

    /// Adds or replaces an element of `[[PrivateElements]]`.
    pub(crate) fn set_private_element(&self, name: &PrivateName, element: PrivateElement) {
        match &element {
            PrivateElement::Field(value) | PrivateElement::Method(value) => self.will_hold(value),
            PrivateElement::Accessor(get, set) => {
                self.will_hold(get);
                self.will_hold(set);
            }
        }
        self.will_matter();
        self.rare_mut(
            |rare| match rare.private.iter_mut().find(|(own, _)| own == name) {
                Some((_, own)) => *own = element,
                None => rare.private.push((name.clone(), element)),
            },
        );
    }

    /// Adds or replaces a private field, for the classes of a library.
    pub fn set_private_field(&self, name: &PrivateName, value: Value) {
        self.set_private_element(name, PrivateElement::Field(value));
    }

    /// The array's length, if all of its elements are in one list.
    pub(crate) fn dense_length(&self) -> Option<usize> {
        Some(self.as_array()?.elements.borrow().here()?.len())
    }

    /// Some of an array's elements, if they are all there and in one list.
    pub(crate) fn dense_range(&self, range: std::ops::Range<usize>) -> Option<Vec<Option<Value>>> {
        let elements = self.as_array()?.elements.borrow();
        let elements = elements.here()?.get(range)?;
        let is_whole = elements.iter().all(Option::is_some);
        is_whole.then(|| elements.to_vec())
    }

    /// The array's elements, if it is an array without holes or accessors.
    pub(crate) fn dense_elements(&self) -> Option<Vec<Value>> {
        let mut values = Vec::new();
        self.copy_dense_elements(&mut values, 0).then_some(values)
    }

    /// Adds the same to `values`, with room for `more` after them, and says whether it could.
    pub(crate) fn copy_dense_elements(&self, values: &mut Vec<Value>, more: usize) -> bool {
        let Some(array) = self.as_array() else {
            return false;
        };
        match array.elements.borrow().here() {
            Some(elements) if elements.iter().all(Option::is_some) => {
                values.reserve_exact(elements.len() + more);
                values.extend(elements.iter().flatten().cloned());
                true
            }
            _ => false,
        }
    }
}

impl Default for Object {
    fn default() -> Self {
        Self::new()
    }
}

/// What an own property lookup finds, without the attributes.
enum Own {
    Missing,
    Data(Value),
    Getter(Value),
}

/// What an assignment finds.
enum Target {
    Missing,
    Writable,
    ReadOnly,
    Setter(Value),
}

/// The internal methods.
impl Object {
    /// `[[GetPrototypeOf]]`.
    pub fn get_prototype_of(&self) -> Completion<Option<Self>> {
        if let Slots::Proxy(proxy) = self.slots() {
            return proxy::get_prototype_of(proxy);
        }
        Ok(self.0.prototype.get())
    }

    /// Whether another object is a prototype of this one. `None` if there is a proxy on the way,
    /// or no answer after so many prototypes.
    pub(crate) fn inherits(&self, prototype: &Self, depth: usize) -> Option<bool> {
        if depth == 0 || matches!(self.slots(), Slots::Proxy(_)) {
            return None;
        }
        // SAFETY: looking at prototypes changes none.
        match unsafe { self.0.prototype.look() } {
            Some(own) if own == prototype => Some(true),
            Some(own) => own.inherits(prototype, depth - 1),
            None => Some(false),
        }
    }

    /// The prototype that `instanceof` looks for with this function on its right. `None` if it
    /// isn't a function, or if `Symbol.hasInstance` might be another than `Function.prototype`'s.
    pub(crate) fn instance_prototype(&self) -> Option<Self> {
        if !matches!(self.slots(), Slots::Function(_)) {
            return None;
        }
        self.materialize();
        if !self.inherits_test(&crate::site::symbol_site!(has_instance).key, 32) {
            return None;
        }
        match self
            .0
            .properties
            .borrow()
            .slot(&crate::site!("prototype").key)?
        {
            Slot::Data(Value::Object(prototype)) => Some(prototype.clone()),
            _ => None,
        }
    }

    /// `value instanceof self` where `site` finds what that depends on. `None` if it can't, or if
    /// the answer takes more than looking at prototypes.
    pub(crate) fn has_instance_at(&self, value: &Value, site: &InstanceSite) -> Option<bool> {
        if !matches!(self.slots(), Slots::Function(_)) || !self.is_plain(site.prototype) {
            return None;
        }
        // SAFETY: looking for properties and at prototypes changes none.
        let properties = unsafe { self.properties() };
        let layout = properties.layout();
        let first = site.test.first_inherited(layout, || self.chain());
        let (holder, position) = match (first, site.prototype.first_own(layout)) {
            (Some((holder, _)), Some(position)) => (holder, position),
            _ => self.find_instance_parts(properties, site)?,
        };
        // `Function.prototype` can't lose or change its method. Functions of other realms take the long
        // way.
        if holder != ObjectRc::as_ptr(&intrinsics().function_prototype.0) {
            return None;
        }
        let Slot::Data(Value::Object(prototype)) = properties.slot_at(position)? else {
            return None;
        };
        match value {
            Value::Object(object) => object.inherits(prototype, 32),
            _ => Some(false),
        }
    }

    /// Which object this function inherits `Symbol.hasInstance` from, and the position of its own
    /// `prototype`.
    fn find_instance_parts(
        &self,
        properties: &Properties,
        site: &InstanceSite,
    ) -> Option<(*const Data, usize)> {
        let find = |site: &Site| self.find_known(site, properties);
        match (find(site.test)?, find(site.prototype)?) {
            (Place::Inherited { holder, .. }, Place::Own { position, .. }) => {
                Some((holder, position))
            }
            _ => None,
        }
    }

    /// Whether only `Function.prototype` has the property `test`, which it can't lose or change.
    fn inherits_test(&self, test: &PropertyKey, depth: usize) -> bool {
        if is_intrinsic(self, |realm| &realm.function_prototype) {
            return true;
        }
        if depth == 0
            || matches!(self.slots(), Slots::Proxy(_))
            || self.0.properties.borrow().position(test).is_some()
        {
            return false;
        }
        // SAFETY: looking for properties changes no prototype.
        let prototype = unsafe { self.0.prototype.look() };
        prototype.is_some_and(|it| it.inherits_test(test, depth - 1))
    }

    /// `[[SetPrototypeOf]]`.
    pub fn set_prototype_of(&self, prototype: Option<Self>) -> Completion<bool> {
        if let Slots::Proxy(proxy) = self.slots() {
            return proxy::set_prototype_of(proxy, prototype);
        }
        if self.0.prototype.get() == prototype {
            return Ok(true);
        }
        let immutable = is_intrinsic(self, |realm| &realm.object_prototype)
            || matches!(self.slots(), Slots::Namespace(_));
        if immutable || !self.0.is_extensible() {
            return Ok(false);
        }
        let mut ancestor = prototype.clone();
        while let Some(object) = ancestor {
            if object == *self {
                return Ok(false);
            }
            if matches!(object.slots(), Slots::Proxy(_)) {
                break;
            }
            let next = object.0.prototype.get();
            ancestor = next;
        }
        self.will_hold(&prototype.as_ref().into());
        self.will_matter();
        self.changed();
        // Dropped once the object has the new one.
        let _old = self.0.prototype.replace(prototype);
        Ok(true)
    }

    /// `[[IsExtensible]]`.
    pub fn is_extensible(&self) -> Completion<bool> {
        match self.slots() {
            Slots::Proxy(proxy) => proxy::is_extensible(proxy),
            Slots::Namespace(_) => Ok(false),
            _ => Ok(self.0.is_extensible()),
        }
    }

    /// `[[PreventExtensions]]`.
    pub fn prevent_extensions(&self) -> Completion<bool> {
        if let Slots::Proxy(proxy) = self.slots() {
            return proxy::prevent_extensions(proxy);
        }
        if let Slots::TypedArray(array) = self.slots()
            && !array.has_fixed_length()
        {
            return Ok(false);
        }
        self.materialize();
        if let Slots::Instance(instance) = self.slots() {
            let late = instance.late_keys().into_iter();
            let properties = self.0.properties.borrow();
            let lacks = |key: &PropertyKey| properties.position(key).is_none();
            if let Some(key) = late.into_iter().find(lacks) {
                return Err(unsupported_change(&key, "be impossible to add"));
            }
        }
        self.will_matter();
        if let Some(array) = self.as_array() {
            self.make_sparse(array);
        }
        self.0
            .header
            .special
            .set(Special(self.0.header.special.get().0 | Special::FIXED.0));
        Ok(true)
    }

    /// `SetIntegrityLevel`, if that runs no code and all properties are in lists of their own.
    /// Returns whether it is done.
    pub(crate) fn restrict(&self, frozen: bool) -> bool {
        match self.slots() {
            Slots::Ordinary(_) => {}
            Slots::Array(array) if frozen => array.freeze(),
            _ => return false,
        }
        self.changed();
        self.0.properties.borrow_mut().restrict(frozen);
        self.0
            .header
            .special
            .set(Special(self.0.header.special.get().0 | Special::FIXED.0));
        true
    }

    /// `TestIntegrityLevel` for the same objects, if this one isn't extensible.
    pub(crate) fn is_restricted(&self, frozen: bool) -> Option<bool> {
        let are_elements = match self.slots() {
            Slots::Ordinary(_) => true,
            Slots::Array(array) => {
                matches!(
                    &*array.elements.borrow(),
                    Elements::Frozen(_) | Elements::Sparse(_)
                ) && !(frozen && array.length_writable.get())
            }
            _ => return None,
        };
        Some(are_elements && self.0.properties.borrow().is_restricted(frozen))
    }

    /// `[[GetOwnProperty]]`.
    pub fn get_own_property(&self, key: &PropertyKey) -> Completion<Option<Property>> {
        self.materialize();
        match self.slots() {
            Slots::Proxy(proxy) => return proxy::get_own_property(proxy, key),
            Slots::Array(array) => {
                if let PropertyKey::Index(index) = key {
                    if let Some(value) = array.get(*index) {
                        let attributes = if array.is_frozen() {
                            Attributes::ENUMERABLE
                        } else {
                            Attributes::ALL
                        };
                        return Ok(Some(Property::data(value, attributes)));
                    }
                } else if key.is_length() {
                    return Ok(Some(Property::data(
                        array.length().into(),
                        Attributes {
                            writable: array.length_writable.get(),
                            ..Attributes::NONE
                        },
                    )));
                }
            }
            Slots::String(text) => {
                if let Some(property) = string_own_property(text, key) {
                    return Ok(Some(property));
                }
            }
            Slots::Namespace(namespace) => {
                if !namespace.has_ordinary(key) {
                    let Some(binding) = namespace.exports()?.get(key) else {
                        return Ok(None);
                    };
                    return Ok(Some(Property::data(
                        binding.get(&key.to_js_string().to_string())?,
                        Attributes {
                            configurable: false,
                            ..Attributes::ALL
                        },
                    )));
                }
            }
            Slots::TypedArray(array) => {
                if let Some(index) = typed_array::numeric_index(key) {
                    let attributes = if array.is_immutable() {
                        Attributes {
                            enumerable: true,
                            ..Attributes::NONE
                        }
                    } else {
                        Attributes::ALL
                    };
                    return Ok(array
                        .get(index)
                        .map(|value| Property::data(value, attributes)));
                }
            }
            Slots::Arguments(_) => {
                if let Some(binding) = self.parameter(key) {
                    let own = self.0.properties.borrow().get(key);
                    return Ok(own.map(|own| Property {
                        value: PropertyValue::Data(binding.value()),
                        ..own
                    }));
                }
            }
            Slots::Instance(instance) => {
                if let Some(field) = instance.position(key) {
                    let own = self.0.properties.borrow().get(key);
                    return Ok(own.map(|own| Property {
                        value: PropertyValue::Data(instance.read(field)),
                        ..own
                    }));
                }
            }
            _ => {}
        }
        Ok(self.0.properties.borrow().get(key))
    }

    /// The parameter that a property of a sloppy function's `arguments` stands for.
    fn parameter(&self, key: &PropertyKey) -> Option<Binding> {
        let (Slots::Arguments(arguments), PropertyKey::Index(index)) = (self.slots(), key) else {
            return None;
        };
        arguments.mapped.borrow().get(*index as usize)?.clone()
    }

    /// Unties a property of `arguments` from its parameter.
    fn unmap(&self, key: &PropertyKey) {
        if let (Slots::Arguments(arguments), PropertyKey::Index(index)) = (self.slots(), key)
            && let Some(parameter) = arguments.mapped.borrow_mut().get_mut(*index as usize)
        {
            *parameter = None;
        }
    }

    /// `[[DefineOwnProperty]]`.
    pub fn define_own_property(
        &self,
        key: &PropertyKey,
        descriptor: PropertyDescriptor,
    ) -> Completion<bool> {
        match self.slots() {
            Slots::Proxy(proxy) => return proxy::define_own_property(proxy, key, descriptor),
            Slots::Array(array) => {
                if let PropertyKey::Index(index) = key {
                    if *index >= array.length() && !array.length_writable.get() {
                        return Ok(false);
                    }
                } else if key.is_length() {
                    return self.array_set_length(array, descriptor);
                }
            }
            Slots::Namespace(namespace) if !namespace.has_ordinary(key) => {
                let Some(current) = self.get_own_property(key)? else {
                    return Ok(false);
                };
                let PropertyValue::Data(value) = &current.value else {
                    return Ok(false);
                };
                return Ok(descriptor.configurable != Some(true)
                    && descriptor.enumerable != Some(false)
                    && !descriptor.is_accessor()
                    && descriptor.writable != Some(false)
                    && descriptor
                        .value
                        .is_none_or(|new| crate::same_value(&new, value)));
            }
            Slots::TypedArray(array) => {
                if let Some(index) = typed_array::numeric_index(key) {
                    let can_change = !array.is_immutable();
                    let Some(current) = array.get(index) else {
                        return Ok(false);
                    };
                    if descriptor.configurable == Some(!can_change)
                        || descriptor.enumerable == Some(false)
                        || descriptor.is_accessor()
                        || descriptor.writable == Some(!can_change)
                    {
                        return Ok(false);
                    }
                    if !can_change {
                        let value = descriptor.value.as_ref();
                        return Ok(value.is_none_or(|new| crate::same_value(new, &current)));
                    }
                    if let Some(value) = descriptor.value {
                        array.set(index, &value)?;
                    }
                    return Ok(true);
                }
            }
            _ => {}
        }
        let current = self.get_own_property(key)?;
        if let Some((instance, field)) = self.field(key) {
            let is_same = current
                .as_ref()
                .is_some_and(|it| it.attributes == Attributes::ALL);
            let value = descriptor.value.clone();
            let property = validate_descriptor(true, descriptor, current.as_ref());
            let Some(Property {
                value: kind,
                attributes,
            }) = property
            else {
                return Ok(false);
            };
            if matches!(kind, PropertyValue::Accessor(..)) {
                return Err(unsupported_change(key, "become an accessor"));
            }
            if !attributes.writable && instance.is_assigned(field) {
                return Err(unsupported_change(key, "become read-only"));
            }
            if current.is_none() {
                // This gives it the property.
                instance.write(field, value.unwrap_or(Value::Undefined))?;
            } else if let Some(value) = value {
                instance.write(field, value)?;
            }
            if !is_same || attributes != Attributes::ALL {
                self.store(key, Property::data(Value::Undefined, attributes));
            }
            return Ok(true);
        }
        if let Slots::Instance(instance) = self.slots()
            && instance.has_method(key)
        {
            return Err(unsupported_change(key, "replace a method"));
        }
        let parameter = self.parameter(key).map(|it| (it, descriptor.value.clone()));
        match validate_descriptor(self.0.is_extensible(), descriptor, current.as_ref()) {
            Some(property) => {
                if let Some((binding, value)) = parameter {
                    if let Some(value) = value {
                        binding.initialize(value);
                    }
                    let is_data = matches!(property.value, PropertyValue::Data(_));
                    if !is_data || !property.attributes.writable {
                        self.unmap(key);
                    }
                }
                self.store(key, property);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// `ArraySetLength`.
    fn array_set_length(&self, array: &Array, descriptor: PropertyDescriptor) -> Completion<bool> {
        let current = || {
            Property::data(
                array.length().into(),
                Attributes {
                    writable: array.length_writable.get(),
                    ..Attributes::NONE
                },
            )
        };
        let writable = descriptor.writable;
        let Some(value) = &descriptor.value else {
            let allowed = validate_descriptor(true, descriptor, Some(&current())).is_some();
            if allowed && writable == Some(false) {
                array.length_writable.set(false);
            }
            return Ok(allowed);
        };
        let length = crate::to_uint32(value)?;
        #[expect(clippy::float_cmp, reason = "the specification compares exactly")]
        if f64::from(length) != crate::to_number(value)? {
            return Err(error::range_error("Invalid array length"));
        }
        let descriptor = PropertyDescriptor {
            value: Some(length.into()),
            ..descriptor
        };
        // Those conversions can have changed the array.
        if validate_descriptor(true, descriptor, Some(&current())).is_none() {
            return Ok(false);
        }
        let mut deleted_all = true;
        if !array.is_frozen() && !array.set_dense_length(length) {
            self.make_sparse(array);
            let mut last = length;
            if length < array.length() {
                self.changed();
                let mut properties = self.0.properties.borrow_mut();
                for key in properties.keys().into_iter().rev() {
                    let PropertyKey::Index(index) = key else {
                        continue;
                    };
                    if index < length {
                        break;
                    }
                    let configurable = properties
                        .get(&key)
                        .is_some_and(|property| property.attributes.configurable);
                    if !configurable {
                        last = index + 1;
                        deleted_all = false;
                        break;
                    }
                    properties.remove(&key);
                }
            }
            *array.elements.borrow_mut() = Elements::Sparse(last);
        }
        if writable == Some(false) {
            array.length_writable.set(false);
        }
        Ok(deleted_all)
    }

    /// `[[HasProperty]]`.
    pub fn has_property(&self, key: &PropertyKey) -> Completion<bool> {
        let mut object = self;
        // Nothing runs or changes until an object needs more than a look at its properties.
        while object.has_plain(key) {
            // SAFETY: as above.
            let (properties, prototype) = unsafe { (object.properties(), object.prototype()) };
            if properties.position(key).is_some() {
                return Ok(true);
            }
            match prototype {
                Some(parent) => object = parent,
                None => return Ok(false),
            }
        }
        object.clone().has_other_property(key)
    }

    /// [`has_property`](Self::has_property) that may run code.
    #[inline(never)]
    fn has_other_property(self, key: &PropertyKey) -> Completion<bool> {
        let mut object = self;
        loop {
            match object.slots() {
                Slots::Proxy(proxy) => return proxy::has_property(proxy, key),
                Slots::Namespace(namespace) if !namespace.has_ordinary(key) => {
                    return Ok(namespace.exports()?.contains_key(key));
                }
                Slots::TypedArray(array) => {
                    if let Some(index) = typed_array::numeric_index(key) {
                        return Ok(array.get(index).is_some());
                    }
                }
                _ => {}
            }
            if object.has_own(key)? {
                return Ok(true);
            }
            let Some(parent) = object.0.prototype.get() else {
                return Ok(false);
            };
            object = parent;
        }
    }

    /// Whether [`Properties`] has all there is to know of the object's own property.
    #[inline]
    fn has_plain(&self, key: &PropertyKey) -> bool {
        match self.slots() {
            Slots::Ordinary(_) => true,
            // Arrays inherit their methods from an array.
            Slots::Array(_) => !matches!(key, PropertyKey::Index(_)) && !key.is_length(),
            _ => false,
        }
    }

    /// `HasOwnProperty`.
    pub(crate) fn has_own(&self, key: &PropertyKey) -> Completion<bool> {
        if self.has_plain(key) {
            return Ok(self.0.properties.borrow().position(key).is_some());
        }
        Ok(self.get_own_property(key)?.is_some())
    }

    /// The object's own property, for an assignment.
    fn own_target(&self, key: &PropertyKey) -> Completion<Target> {
        if let (Slots::Array(array), PropertyKey::Index(index)) = (self.slots(), key)
            && array.is_without(*index)
        {
            return Ok(Target::Missing);
        }
        if self.has_plain(key) {
            let properties = self.0.properties.borrow();
            let Some(position) = properties.position(key) else {
                return Ok(Target::Missing);
            };
            return Ok(match properties.slot_at(position) {
                Some(Slot::Accessor(accessor)) => Target::Setter(accessor.1.clone()),
                _ if properties.is_writable(position) => Target::Writable,
                _ => Target::ReadOnly,
            });
        }
        Ok(match self.get_own_property(key)? {
            None => Target::Missing,
            Some(own) => match own.value {
                PropertyValue::Accessor(_, set) => Target::Setter(set),
                PropertyValue::Data(_) if own.attributes.writable => Target::Writable,
                PropertyValue::Data(_) => Target::ReadOnly,
            },
        })
    }

    /// The object's own property, if it is a data property.
    pub(crate) fn own_value(&self, key: &PropertyKey) -> Completion<Option<Value>> {
        Ok(match self.own(key)? {
            Own::Data(value) => Some(value),
            Own::Missing | Own::Getter(_) => None,
        })
    }

    fn own(&self, key: &PropertyKey) -> Completion<Own> {
        if self.has_plain(key) {
            return Ok(match self.0.properties.borrow().slot(key) {
                None => Own::Missing,
                Some(Slot::Data(value)) => Own::Data(value.clone()),
                Some(Slot::Accessor(accessor)) => Own::Getter(accessor.0.clone()),
            });
        }
        if let Slots::Arguments(arguments) = self.slots()
            && let Some(value) = arguments.first(key)
        {
            return Ok(Own::Data(value));
        }
        Ok(match self.get_own_property(key)?.map(|own| own.value) {
            None => Own::Missing,
            Some(PropertyValue::Data(value)) => Own::Data(value),
            Some(PropertyValue::Accessor(get, _)) => Own::Getter(get),
        })
    }

    /// Whether the object has no special property under a site's key, so that it is one of
    /// [`Properties`] or none.
    #[inline]
    fn is_plain(&self, site: &Site) -> bool {
        self.0.header.special.get().0 & site.special.0 == 0 || self.becomes_plain(site)
    }

    /// Whether the object may have something else under the site's key than [`Properties`] say.
    fn is_special(&self, site: &Site) -> bool {
        self.0.header.special.get().0 & site.special.0 != 0
    }

    #[cold]
    fn becomes_plain(&self, site: &Site) -> bool {
        let is_final = match self.slots() {
            Slots::Function(function) => {
                function.materialize(self);
                true
            }
            Slots::BoundFunction(function) => {
                function.materialize(self);
                true
            }
            Slots::Arguments(arguments) => {
                if arguments.first(&site.key).is_some() {
                    return false;
                }
                arguments.materialize(self);
                true
            }
            Slots::Boxed(boxed) => {
                let is_final = boxed.materialize(self);
                is_final && !boxed.is_error()
            }
            Slots::Instance(_) => return self.field_at(site).is_none(),
            _ => return false,
        };
        if is_final {
            let special = self.0.header.special.get().0 & Special::FIXED.0;
            self.0.header.special.set(Special(special));
            self.0.properties.borrow_mut().set_apart(false);
        }
        true
    }

    /// The field that the property which `site` finds stands for, if this is the face of an
    /// instance, and whether it can be assigned.
    #[inline]
    fn field_at(&self, site: &Site) -> Option<(&FacedInstance, usize, bool)> {
        let Slots::Instance(instance) = self.slots() else {
            return None;
        };
        // SAFETY: looking for a property changes none.
        let properties = unsafe { self.properties() };
        let found = site.find(properties.layout(), || self.chain());
        let (position, is_writable) = match found {
            Some(Place::Own {
                position,
                is_writable,
                ..
            }) => (position, is_writable),
            Some(_) => return None,
            None => Self::find_field(site, properties)?,
        };
        Some((instance, instance.field_at(position, site)?, is_writable))
    }

    /// What `site` finds in the face of `instance`, looking only once.
    #[inline(never)]
    fn face_at(&self, instance: &FacedInstance, site: &Site) -> Option<FaceFound<'_>> {
        // SAFETY: looking for a property changes none, and callers don't either while they use it.
        let properties = unsafe { self.properties() };
        let place = if let Some(place) = site.find(properties.layout(), || self.chain()) {
            place
        } else {
            let (position, is_writable) = Self::find_field(site, properties)?;
            Place::Own {
                position,
                is_writable,
                is_data: !properties.is_accessor(position),
            }
        };
        let slot = match place {
            Place::Own { position, .. } => {
                if let Some(field) = instance.field_at(position, site) {
                    return Some(FaceFound::Field(field));
                }
                properties.slot_at(position)?
            }
            Place::Inherited {
                holder, position, ..
            } => {
                // SAFETY: `find` checked the chain, so it still holds the object.
                let holder = unsafe { &*holder };
                // SAFETY: as above.
                let properties = unsafe { holder.properties.try_borrow_unguarded() }.ok()?;
                properties.slot_at(position)?
            }
            Place::Missing(_) => return Some(FaceFound::Other(Found::Value(&Value::Undefined))),
            Place::Added { .. } => return None,
        };
        Some(FaceFound::Other(Found::of(slot)))
    }

    #[cold]
    fn find_field(site: &Site, properties: &Properties) -> Option<(usize, bool)> {
        let position = properties.position(&site.key)?;
        let is_writable = properties.is_writable(position);
        let place = Place::Own {
            position,
            is_writable,
            is_data: !properties.is_accessor(position),
        };
        site.note(properties.layout(), place);
        Some((position, is_writable))
    }

    /// The object's properties, to read one of plain values.
    ///
    /// # Safety
    ///
    /// Nothing may change them while the reference is used, as anything that runs or frees can.
    #[inline]
    unsafe fn properties(&self) -> &Properties {
        // SAFETY: nothing is changing them now, or this would panic, and nothing will.
        let properties = unsafe { self.0.properties.try_borrow_unguarded() };
        properties.expect("nothing reads properties while they change")
    }

    /// The object's prototype, as it is stored.
    ///
    /// # Safety
    ///
    /// As for [`properties`](Self::properties).
    #[inline]
    unsafe fn prototype(&self) -> Option<&Self> {
        // SAFETY: as there.
        unsafe { self.0.prototype.look() }
    }

    /// What the object's prototype chain is like now.
    #[inline]
    fn chain(&self) -> Chain {
        Chain {
            first: self.0.prototype.identity(),
            version: VERSION.get(),
        }
    }

    /// Has to be called when the object gets other properties than it had, or another prototype.
    /// What accesses found in a prototype chain with it may no longer be there.
    #[inline]
    fn changed(&self) {
        if self.0.header.is_watched.get() {
            forget_chains();
        }
    }

    /// Whether the instance in the object has to know of an assignment.
    #[inline]
    fn has_to_note(&self, site: &Site) -> bool {
        self.0.header.special.get().0 & !Special::FIXED.0 != 0
            && matches!(self.slots(), Slots::Boxed(_))
            && (site.key == key!("stack") || site.key == key!("message"))
    }

    /// Has to be called when the program gives the object a property.
    #[inline]
    fn extended(&self, key: &PropertyKey) {
        if let Slots::Boxed(boxed) = self.slots() {
            boxed.extended(self, key);
        }
    }

    /// Adds or replaces a property without any checks.
    fn insert(&self, key: &PropertyKey, property: Property) {
        let is_accessor = matches!(property.value, PropertyValue::Accessor(..));
        let mut properties = self.0.properties.borrow_mut();
        let old = if self.0.header.is_watched.get() {
            let layout = properties.layout();
            let old = properties.insert(key, property);
            let is_same = properties.layout() == layout
                && matches!(old, Some(Slot::Accessor(_))) == is_accessor;
            if !is_same {
                self.changed();
            }
            old
        } else {
            properties.insert(key, property)
        };
        // Freeing the old value can run into this object again.
        drop(properties);
        self.extended(key);
        drop(old);
    }

    /// `[[Get]]` where `site` expects the property, or finds it now. `None` if it can't be
    /// found so.
    #[expect(
        clippy::inline_always,
        reason = "reading a property is the most frequent operation, and a call costs a fifth of it"
    )]
    #[inline(always)]
    pub(crate) fn get_at(&self, site: &Site, receiver: &Value) -> Option<Completion> {
        let found = if self.0.header.special.get().0 & site.special.0 != 0
            // Faces of instances always have something special.
            && let Slots::Instance(instance) = self.slots()
        {
            match self.face_at(instance, site) {
                Some(FaceFound::Field(field)) => return Some(Ok(instance.read(field))),
                Some(FaceFound::Other(found)) => found,
                None => self.find_value(site)?,
            }
        } else if let Some(found) = self.known_value(site) {
            found
        } else {
            self.find_value(site)?
        };
        let getter = match found {
            Found::Value(value) => return Some(Ok(value.clone())),
            Found::Size(size) => return Some(Ok(size.into())),
            Found::Getter(getter) => getter.clone(),
        };
        Some(Self::call_getter(&getter, receiver))
    }

    /// The value of a data property where it is stored, or `undefined` if there is none. `None`
    /// if `site` can't find that.
    ///
    /// Nothing may change any object while the reference is used, as anything that runs or frees
    /// can.
    #[inline]
    pub(crate) fn peek_at(&self, site: &Site) -> Option<&Value> {
        if let Some(value) = self.peek_own(site) {
            return Some(value);
        }
        self.peek_elsewhere(site)
    }

    /// The rest of [`peek_at`](Self::peek_at).
    #[inline(never)]
    pub(crate) fn peek_elsewhere(&self, site: &Site) -> Option<&Value> {
        match self.known_plain(site) {
            Some(Slot::Data(value)) => Some(value),
            Some(Slot::Accessor(_)) => None,
            None => self.peek_further(site),
        }
    }

    /// The rest of `[[Get]]` for what `site` found before in objects without anything special under
    /// its key, which is what most reads that miss the first path are.
    #[expect(
        clippy::inline_always,
        reason = "it is all that its caller does, most often"
    )]
    #[inline(always)]
    pub(crate) fn get_known(&self, site: &Site, receiver: &Value) -> Option<Completion> {
        let slot = match self.known_slot(site)? {
            Ok(slot) => slot,
            Err(position) => {
                let Slots::Instance(instance) = self.slots() else {
                    return None;
                };
                let field = instance.field_at(position, site)?;
                return Some(Ok(instance.read(field)));
            }
        };
        match slot {
            Slot::Data(value) => Some(Ok(value.clone())),
            // Typed arrays give these without a call.
            Slot::Accessor(_) if site.is_length || site.is_byte_length => None,
            Slot::Accessor(accessor) => Some(Self::call_getter(&accessor.0.clone(), receiver)),
        }
    }

    #[inline(never)]
    pub(crate) fn call_getter(getter: &Value, receiver: &Value) -> Completion {
        let Value::Object(object) = getter else {
            return Ok(Value::Undefined);
        };
        if let Slots::Function(function) = object.slots()
            && let Some(code) = function.builtin_code()
        {
            return code(&Call::getter(object, receiver));
        }
        object.call(receiver, &[])
    }

    /// [`get_known`](Self::get_known) of what the access found first, if that was in the prototype
    /// chain, in fewer steps.
    #[inline]
    pub(crate) fn get_first_inherited(&self, site: &Site, receiver: &Value) -> Option<Completion> {
        match self.first_inherited_slot(site)? {
            Slot::Data(value) => Some(Ok(value.clone())),
            // Typed arrays give this without a call.
            Slot::Accessor(_) if site.is_byte_length => None,
            Slot::Accessor(accessor) => Some(Self::call_getter(&accessor.0.clone(), receiver)),
        }
    }

    /// The getter that the access found first in the prototype chain, or `undefined` if there is
    /// only a setter.
    #[inline]
    pub(crate) fn first_inherited_getter(&self, site: &Site) -> Option<Value> {
        match self.first_inherited_slot(site)? {
            Slot::Accessor(accessor) if !site.is_byte_length => Some(accessor.0.clone()),
            _ => None,
        }
    }

    /// The property that `site` found before, if that still holds and nothing is special.
    #[expect(clippy::inline_always, reason = "as for `get_known`")]
    #[inline(always)]
    fn known_plain(&self, site: &Site) -> Option<&Slot> {
        self.known_slot(site)?.ok()
    }

    /// The same, but also the position of a property that the face of an instance has itself. It
    /// may stand for a field.
    #[expect(clippy::inline_always, reason = "as for `get_known`")]
    #[inline(always)]
    fn known_slot(&self, site: &Site) -> Option<Result<&Slot, usize>> {
        // The face of an instance is only special where the property is its own.
        let is_special = self.0.header.special.get().0 & site.special.0 != 0;
        if is_special && !matches!(self.slots(), Slots::Instance(_)) {
            return None;
        }
        // SAFETY: as in `known_value`.
        let properties = unsafe { self.properties() };
        match site.known(properties.layout(), || self.chain())? {
            Known::Own(position) if is_special => return Some(Err(position)),
            Known::Own(position) => properties.slot_at(position),
            Known::Inherited(holder, position) => {
                // SAFETY: the chain is as it was, so it still holds the object.
                let holder = unsafe { &*holder };
                // SAFETY: as in `known_value`.
                let properties = unsafe { holder.properties.try_borrow_unguarded() }.ok()?;
                properties.slot_at(position)
            }
            Known::Missing => Some(&Slot::Data(Value::Undefined)),
        }
        .map(Ok)
    }

    /// The method that `site` expects in the prototype chain, if it is a data property without
    /// anything special. As for [`peek_at`](Self::peek_at), nothing may change it while the
    /// reference is used.
    ///
    /// Nothing here can panic, so that its caller needs no stack.
    #[inline]
    pub(crate) fn known_method(&self, site: &Site) -> Option<&Self> {
        match self.first_inherited_slot(site)? {
            Slot::Data(Value::Object(method)) => Some(method),
            _ => None,
        }
    }

    /// The same for the face of an instance, whose class most often has the method.
    #[inline]
    pub(crate) fn known_method_of_class(&self, site: &Site) -> Option<&Self> {
        if !matches!(self.slots(), Slots::Instance(_)) {
            return None;
        }
        match self.known_plain(site)? {
            Slot::Data(Value::Object(method)) => Some(method),
            _ => None,
        }
    }

    /// What [`known_method`](Self::known_method) finds, for any property.
    #[inline]
    fn first_inherited_slot(&self, site: &Site) -> Option<&Slot> {
        // SAFETY: as in `known_value`.
        let properties = unsafe { self.0.properties_now() };
        let (holder, position) = site.first_method(properties, || self.chain())?;
        debug_assert!(!self.is_special(site), "set apart");
        // SAFETY: as in `known_plain`.
        let holder = unsafe { &*holder };
        // SAFETY: as in `known_value`.
        let properties = unsafe { holder.properties_now() };
        properties.slot_at(position)
    }

    /// Before `site` looks for a property that it hasn't found in such an object yet.
    #[inline]
    pub(crate) fn share_keys(&self, site: &Site) {
        if site.is_computed {
            return;
        }
        // SAFETY: as in `known_value`.
        let properties = unsafe { self.0.properties.try_borrow_unguarded() };
        if properties.is_ok_and(Properties::note_read) {
            self.share_keys_now();
        }
    }

    #[cold]
    fn share_keys_now(&self) {
        if let Ok(mut properties) = self.0.properties.try_borrow_mut() {
            properties.share_keys();
        }
    }

    #[inline(never)]
    fn peek_further(&self, site: &Site) -> Option<&Value> {
        self.share_keys(site);
        if self.0.header.special.get().0 & site.special.0 != 0
            && let Slots::Instance(instance) = self.slots()
            && let Some(found) = self.face_at(instance, site)
        {
            return match found {
                FaceFound::Other(Found::Value(value)) => Some(value),
                _ => None,
            };
        }
        match self.known_value(site).or_else(|| self.find_value(site))? {
            Found::Value(value) => Some(value),
            Found::Getter(_) | Found::Size(_) => None,
        }
    }

    /// What is where `site` found the property before, if that still holds.
    #[inline]
    fn known_value(&self, site: &Site) -> Option<Found<'_>> {
        let is_size = site.is_length || site.is_byte_length;
        if is_size && matches!(self.slots(), Slots::TypedArray(_)) {
            return None;
        }
        // The face of an instance is only special where the property is its own.
        let is_special = self.0.header.special.get().0 & site.special.0 != 0;
        if is_special && !matches!(self.slots(), Slots::Instance(_)) {
            return None;
        }
        // SAFETY: looking for a property changes none, and callers don't either while they use it.
        let properties = unsafe { self.properties() };
        let slot = match site.known(properties.layout(), || self.chain())? {
            Known::Own(_) if is_special => return None,
            Known::Own(position) => properties.slot_at(position)?,
            Known::Inherited(holder, position) => {
                // SAFETY: the chain is as it was, so it still holds the object.
                let holder = unsafe { &*holder };
                // SAFETY: as above.
                let properties = unsafe { holder.properties.try_borrow_unguarded() }.ok()?;
                properties.slot_at(position)?
            }
            Known::Missing => return Some(Found::Value(&Value::Undefined)),
        };
        Some(Found::of(slot))
    }

    /// Whether the object or one in its prototype chain has the property.
    pub(crate) fn has_at(&self, site: &Site) -> Option<bool> {
        match self.place_at(site)? {
            Place::Own { .. } | Place::Inherited { .. } => Some(true),
            Place::Missing(_) => Some(false),
            Place::Added { .. } => None,
        }
    }

    /// Where `site` expects the property, or finds it now.
    fn place_at(&self, site: &Site) -> Option<Place> {
        if !self.is_plain(site) {
            return None;
        }
        // SAFETY: looking for a property changes none.
        let properties = unsafe { self.properties() };
        site.find(properties.layout(), || self.chain())
            .or_else(|| self.find_at(site, properties))
    }

    /// What `length` or `byteLength` of a typed array returns, if that is what `site` reads and
    /// the getter is the one that all typed arrays start with.
    #[inline]
    fn find_size(&self, site: &Site) -> Option<usize> {
        if site.is_length || site.is_byte_length {
            self.find_typed_size(site)
        } else {
            None
        }
    }

    /// The rest of [`find_size`](Self::find_size), out of the way of all other reads.
    #[inline(never)]
    fn find_typed_size(&self, site: &Site) -> Option<usize> {
        let Slots::TypedArray(array) = self.slots() else {
            return None;
        };
        // SAFETY: as in `known_value`.
        let properties = unsafe { self.properties() };
        let holder = match site.first_inherited(properties.layout(), || self.chain()) {
            Some((holder, _)) => holder,
            None => match self.find_known(site, properties)? {
                Place::Inherited { holder, .. } => holder,
                _ => return None,
            },
        };
        let base = &intrinsics().typed_array_prototype;
        if ObjectRc::as_ptr(&base.0) != holder || !base.is_as_set_up() {
            return None;
        }
        let size = if site.is_length {
            1
        } else {
            array.element_size()
        };
        Some(array.length().unwrap_or(0) * size)
    }

    /// Where `site` expects the property, or finds it now.
    #[expect(clippy::inline_always, reason = "as for `Site::find`")]
    #[inline(always)]
    fn find_known(&self, site: &Site, properties: &Properties) -> Option<Place> {
        let known = site.find(properties.layout(), || self.chain());
        known.or_else(|| self.find_at(site, properties))
    }

    /// What is where `site` expects the property, or finds it now.
    #[inline(never)]
    fn find_value(&self, site: &Site) -> Option<Found<'_>> {
        if let Some(size) = self.find_size(site) {
            return Some(Found::Size(size));
        }
        if !self.is_plain(site) {
            return None;
        }
        // SAFETY: as in `known_value`.
        let properties = unsafe { self.properties() };
        let slot = match self.find_known(site, properties)? {
            Place::Own { position, .. } => properties.slot_at(position)?,
            Place::Inherited {
                holder, position, ..
            } => {
                // SAFETY: `find` checked the chain, so it still holds the object.
                let holder = unsafe { &*holder };
                // SAFETY: as above.
                let properties = unsafe { holder.properties.try_borrow_unguarded() }.ok()?;
                properties.slot_at(position)?
            }
            Place::Missing(_) => return Some(Found::Value(&Value::Undefined)),
            Place::Added { .. } => return None,
        };
        Some(Found::of(slot))
    }

    /// Looks for the property itself, and notes where it is.
    fn find_at(&self, site: &Site, properties: &Properties) -> Option<Place> {
        let is_crowded = site.is_crowded();
        if is_crowded
            && let Some(place) = site.find_shared(properties.layout(), || self.chain(), true)
        {
            site.note_repeated(properties.layout(), place);
            return Some(place);
        }
        let place = match properties.position(&site.key) {
            Some(position) => Place::Own {
                position,
                is_writable: properties.is_writable(position),
                is_data: !properties.is_accessor(position),
            },
            None => self.find_inherited(site)?,
        };
        if is_crowded {
            site.note_shared(properties.layout(), place, true);
        } else {
            site.note(properties.layout(), place);
        }
        Some(place)
    }

    /// Looks for a property that isn't the object's own.
    fn find_inherited(&self, site: &Site) -> Option<Place> {
        let mut found = None;
        // SAFETY: this only looks at the objects in the chain, and changes none.
        let mut next = unsafe { self.prototype() };
        while let Some(object) = next {
            if !object.is_plain(site) {
                return None;
            }
            object.0.header.is_watched.set(true);
            if let Some(position) = object.0.properties.borrow().position(&site.key) {
                found = Some((ObjectRc::as_ptr(&object.0), position));
                break;
            }
            // SAFETY: as above.
            next = unsafe { object.prototype() };
        }
        let chain = self.chain();
        Some(match found {
            Some((holder, position)) => Place::Inherited {
                chain,
                holder,
                position,
            },
            None => Place::Missing(chain),
        })
    }

    /// The value of the object's own property where `site` first found one, if it is there and a
    /// data property. Most are, so this comes before [`get_at`](Self::get_at).
    #[expect(
        clippy::inline_always,
        reason = "reading a property is the most frequent operation, and a call costs a fifth of it"
    )]
    #[inline(always)]
    pub(crate) fn own_at(&self, site: &Site) -> Option<Value> {
        self.peek_own(site).cloned()
    }

    /// The same, where it is stored. As for [`peek_at`](Self::peek_at), nothing may change it
    /// while the reference is used. Nothing here can panic, so that callers need no stack for it.
    #[inline]
    pub(crate) fn peek_own(&self, site: &Site) -> Option<&Value> {
        // SAFETY: as in `known_value`.
        let properties = unsafe { self.0.properties_now() };
        let slot = site.first_slot(properties)?;
        debug_assert!(!self.is_special(site), "set apart");
        match slot {
            Slot::Data(value) => Some(value),
            Slot::Accessor(_) => None,
        }
    }

    /// The same if it is an object.
    #[inline]
    pub(crate) fn own_method(&self, site: &Site) -> Option<&Self> {
        self.peek_own(site)?.as_object()
    }

    /// Reads an own or inherited data method cached at `site` on a prototype object such as
    /// `String.prototype` (which may use own dictionary keys).
    #[inline]
    pub(crate) fn own_method_or_inherited(&self, site: &Site) -> Option<&Self> {
        if self.is_special(site) {
            return None;
        }
        // SAFETY: as in `known_value`.
        let properties = unsafe { self.0.properties_now() };
        let layout = properties.layout();
        let slot = if let Some(position) = site.first_own(layout) {
            properties.slot_at(position)?
        } else if let Some((holder, position)) = site.first_inherited(layout, || self.chain()) {
            // SAFETY: the chain is as it was, so it still holds the object.
            let holder = unsafe { &*holder };
            // SAFETY: as in `known_value`.
            let properties = unsafe { holder.properties_now() };
            properties.slot_at(position)?
        } else {
            return None;
        };
        match slot {
            Slot::Data(Value::Object(method)) => Some(method),
            _ => None,
        }
    }

    /// Reads all properties of `run` in one shape check when every slot is an own plain data
    /// property on a non-special object.
    #[inline]
    pub(crate) fn read_all<const N: usize>(&self, run: &ReadRun<N>) -> Option<[Value; N]> {
        if self.0.header.special.get().0 & run.special().0 != 0 {
            return None;
        }
        // SAFETY: as in `known_value`.
        let properties = unsafe { self.0.properties_now() };
        let (shape, positions) = run.positions_in(properties)?;
        let slots = properties.slots_in(shape)?;
        for &position in &positions {
            if !matches!(slots.get(position), Some(Slot::Data(_))) {
                return None;
            }
        }
        Some(positions.map(|position| match &slots[position] {
            Slot::Data(value) => value.clone(),
            Slot::Accessor(_) => unreachable!("checked above"),
        }))
    }

    /// Whether the property is the object's own.
    #[inline]
    pub(crate) fn has_own_at(&self, site: &Site) -> Option<bool> {
        if self.peek_own(site).is_some() {
            return Some(true);
        }
        match self.place_at(site)? {
            Place::Own { .. } => Some(true),
            Place::Inherited { .. } | Place::Missing(_) => Some(false),
            Place::Added { .. } => None,
        }
    }

    /// Whether the object shares its keys with others.
    #[inline]
    pub(crate) fn has_shape(&self) -> bool {
        // SAFETY: looking at how the properties are kept changes none.
        unsafe { self.properties() }.shape().is_some()
    }

    /// Lets `change` change the object's own property in place, if it is a plain one that can be
    /// assigned. Returns whether that happened. The new value must not refer to objects.
    pub(crate) fn change_at(&self, site: &Site, change: impl FnOnce(&mut Value) -> bool) -> bool {
        if !matches!(self.slots(), Slots::Ordinary(_))
            || !self.is_plain(site)
            || self.has_to_note(site)
        {
            return false;
        }
        let place = {
            let properties = self.0.properties.borrow();
            let place = site.find(properties.layout(), || self.chain());
            place.or_else(|| self.find_target_at(site, &properties))
        };
        let Some(Place::Own {
            position,
            is_writable: true,
            ..
        }) = place
        else {
            return false;
        };
        let mut properties = self.0.properties.borrow_mut();
        properties.value_at_mut(position).is_some_and(change)
    }

    /// The object's own property where `site` first found one, if that is a Number.
    #[inline]
    pub(crate) fn number_at(&self, site: &Site) -> Option<f64> {
        if !matches!(self.slots(), Slots::Ordinary(_)) {
            return None;
        }
        let properties = self.0.properties.borrow();
        match site.first_slot(&properties)? {
            Slot::Data(Value::Number(number)) => Some(number.get()),
            _ => None,
        }
    }

    /// The `length` of a typed array whose elements are all there, if arrays of its type are known
    /// to inherit that from the language's prototypes.
    #[inline]
    pub(crate) fn typed_array_length(&self) -> Option<usize> {
        match self.slots() {
            Slots::TypedArray(array) => array.known_length(self),
            _ => None,
        }
    }

    /// Whether reading its `length`, as that of a typed array, calls the language's own getter.
    pub(crate) fn has_typed_array_length(&self) -> bool {
        let key = crate::key!("length");
        let mut object = self.clone();
        loop {
            if !matches!(object.slots(), Slots::TypedArray(_) | Slots::Ordinary(_)) {
                return false;
            }
            let found = object.0.properties.borrow().get(&key).map(|it| it.value);
            match found {
                Some(PropertyValue::Accessor(getter, _)) => {
                    return typed_array::is_length_getter(&getter);
                }
                Some(PropertyValue::Data(..)) => return false,
                None => {}
            }
            let Some(prototype) = object.0.prototype.get() else {
                return false;
            };
            object = prototype;
        }
    }

    /// The `length` of a typed array, if `site` finds the language's own getter for it.
    pub(crate) fn typed_array_length_at(&self, site: &Site) -> Option<usize> {
        let Slots::TypedArray(array) = self.slots() else {
            return None;
        };
        let layout = self.0.properties.borrow().layout();
        let (holder, position) = site.first_inherited(layout, || self.chain())?;
        // SAFETY: the chain is as it was, so it still holds the object.
        let holder = unsafe { &*holder };
        match holder.properties.borrow().slot_at(position)? {
            Slot::Accessor(accessor) if typed_array::is_length_getter(&accessor.0) => {
                array.note_length(self);
                Some(array.length().unwrap_or(0))
            }
            _ => None,
        }
    }

    /// The getter of an own property.
    pub(crate) fn own_getter(&self, key: &PropertyKey) -> Self {
        match self.0.properties.borrow().get(key).map(|it| it.value) {
            Some(PropertyValue::Accessor(Value::Object(getter), _)) => getter,
            _ => unreachable!("only asked for one that there is"),
        }
    }

    /// Overwrites a Number that [`number_at`](Self::number_at) would find with another, or
    /// returns false. Neither is something the collector has to know of.
    #[inline]
    pub(crate) fn set_number_at(&self, site: &Site, new: f64) -> bool {
        if !matches!(self.slots(), Slots::Ordinary(_) | Slots::RegExp(..)) {
            return site.is_length && self.set_whole_length(new);
        }
        let mut properties = self.0.properties.borrow_mut();
        let Some(position) = site.first_writable(&properties) else {
            return false;
        };
        match properties.value_at_mut(position) {
            Some(Value::Number(number)) => {
                *number = Number::new(new);
                true
            }
            _ => false,
        }
    }

    /// Sets the `length` of an array whose elements all are where they usually are, or returns
    /// false.
    #[inline(never)]
    fn set_whole_length(&self, new: f64) -> bool {
        match self.slots() {
            Slots::Array(array) if array.length_writable.get() => {
                exact_index(new).is_some_and(|length| array.set_dense_length(length))
            }
            _ => false,
        }
    }

    /// The Number that the first property holds, which isn't an accessor's.
    pub(crate) fn first_number(&self) -> Option<f64> {
        self.0.properties.borrow().first_number()
    }

    /// Overwrites a Number that [`first_number`](Self::first_number) would find, or returns
    /// false if there is none or it can't be assigned.
    pub(crate) fn set_first_number(&self, new: f64) -> bool {
        let mut properties = self.0.properties.borrow_mut();
        if properties.is_empty() || !properties.is_writable(0) {
            return false;
        }
        match properties.value_at_mut(0) {
            Some(Value::Number(number)) => {
                *number = Number::new(new);
                true
            }
            _ => false,
        }
    }

    /// Overwrites the Number that the first property holds with the one that `change` returns next
    /// to something else, which is the result. `None` if `change` returns that, if there is no such
    /// Number or if it can't be assigned. `change` must not use the object.
    #[inline]
    pub(crate) fn replace_first_number<T>(
        &self,
        change: impl FnOnce(f64) -> Option<(f64, T)>,
    ) -> Option<T> {
        let mut properties = self.0.properties.borrow_mut();
        let old = properties.first_number()?;
        if !properties.is_writable(0) {
            return None;
        }
        let (new, result) = change(old)?;
        if new.to_bits() != old.to_bits()
            && let Some(Value::Number(number)) = properties.value_at_mut(0)
        {
            *number = Number::new(new);
        }
        Some(result)
    }

    /// `[[Set]]` where `site` expects the property, or finds its place now. An error gives the
    /// value back if that can't be done so, or isn't allowed.
    pub(crate) fn set_at(
        &self,
        site: &Site,
        value: Value,
        receiver: &Value,
    ) -> Result<Completion<()>, Value> {
        if matches!(self.slots(), Slots::Ordinary(_))
            // SAFETY: as in `known_value`.
            && let Some(position) = site.first_writable(unsafe { self.properties() })
        {
            if self.0.header.is_older_than(&value) {
                return self.replace_with_newer(position, value);
            }
            return self.replace_own(position, value);
        }
        self.set_further(site, value, receiver)
    }

    /// [`replace_own`](Self::replace_own) with a value that may lead back to the object.
    #[inline(never)]
    fn replace_with_newer(&self, position: usize, value: Value) -> Result<Completion<()>, Value> {
        self.will_hold(&value);
        self.replace_own(position, value)
    }

    /// Replaces the value of the object's own data property at this position, which can be
    /// assigned. [`will_hold`](Self::will_hold) has to know of the value.
    #[inline]
    fn replace_own(&self, position: usize, value: Value) -> Result<Completion<()>, Value> {
        let mut properties = self.0.properties.borrow_mut();
        let Some(own) = properties.value_at_mut(position) else {
            return Err(value);
        };
        let old = std::mem::replace(own, value);
        // Freeing the old value can run into this object again.
        drop(properties);
        drop(crate::passing(old));
        Ok(Ok(()))
    }

    /// Adds the property if `site` expects that, or calls [`set_elsewhere`](Self::set_elsewhere).
    #[inline(never)]
    fn set_further(
        &self,
        site: &Site,
        value: Value,
        receiver: &Value,
    ) -> Result<Completion<()>, Value> {
        if matches!(self.slots(), Slots::Ordinary(_))
            && self.0.is_extensible()
            && !self.0.header.is_watched.get()
            // SAFETY: as in `known_value`.
            && let Some(shape) = site.first_added(unsafe { self.properties() }, || self.chain())
        {
            self.will_hold(&value);
            self.0.properties.borrow_mut().add(shape, value);
            return Ok(Ok(()));
        }
        self.set_elsewhere(site, value, receiver)
    }

    #[inline(never)]
    fn set_elsewhere(
        &self,
        site: &Site,
        value: Value,
        receiver: &Value,
    ) -> Result<Completion<()>, Value> {
        if !self.is_plain(site) {
            if let Some((instance, field, true)) = self.field_at(site) {
                return Ok(instance.write(field, value));
            }
            return Err(value);
        }
        if let Slots::Instance(instance) = self.slots()
            && instance.may_lack(&site.key)
        {
            return Err(value);
        }
        if self.has_to_note(site) {
            return Err(value);
        }
        let place = {
            let properties = self.0.properties.borrow();
            let layout = properties.layout();
            let place = site.find(layout, || self.chain());
            match place.or_else(|| self.find_target_at(site, &properties)) {
                Some(place) => place,
                None => return Err(value),
            }
        };
        match place {
            Place::Own {
                position,
                is_writable: true,
                ..
            } => self.replace_with_newer(position, value),
            Place::Added { shape, .. } if self.0.is_extensible() => {
                self.will_hold(&value);
                self.will_matter();
                self.changed();
                self.0.properties.borrow_mut().add(shape, value);
                self.extended(&site.key);
                Ok(Ok(()))
            }
            Place::Inherited {
                holder, position, ..
            } => {
                // SAFETY: `find` checked the chain, so it still holds the object.
                let holder = unsafe { &*holder };
                let setter = match holder.properties.borrow().slot_at(position) {
                    Some(Slot::Accessor(accessor)) if !accessor.1.is_undefined() => {
                        accessor.1.clone()
                    }
                    _ => return Err(value),
                };
                Ok(crate::call(&setter, receiver, &[value]).map(drop))
            }
            _ => Err(value),
        }
    }

    /// Adds the properties that the assignments of `run` do, or gives the values back if they do
    /// anything else, or the object has to know of each.
    #[inline(never)]
    pub(crate) fn add_all<const N: usize>(
        &self,
        run: &Run<N>,
        values: [Value; N],
    ) -> Result<(), [Value; N]> {
        let Some(shape) = self.shape_after(run) else {
            return Err(values);
        };
        self.add_all_of(shape, values);
        Ok(())
    }

    /// The shape of the object after the assignments of `run`, if they only add properties and the
    /// object needn't know of each.
    #[inline]
    pub(crate) fn shape_after<const N: usize>(&self, run: &Run<N>) -> Option<&'static Shape> {
        let is_plain = self.0.header.special.get() == Special::NONE
            && !matches!(
                self.slots(),
                Slots::Boxed(_) | Slots::Error(_) | Slots::Instance(_)
            );
        if !is_plain {
            return None;
        }
        let layout = self.0.properties.borrow().layout();
        run.find(layout, || self.chain())
    }

    /// Adds the properties that the object lacks for this shape.
    #[inline]
    pub(crate) fn add_all_of<const N: usize>(&self, shape: &'static Shape, values: [Value; N]) {
        for value in &values {
            self.will_hold(value);
        }
        self.changed();
        self.0.properties.borrow_mut().add_all(shape, values);
    }

    /// Looks for where an assignment goes, and notes it.
    fn find_target_at(&self, site: &Site, properties: &Properties) -> Option<Place> {
        let layout = properties.layout();
        let is_crowded = site.is_crowded();
        if is_crowded && let Some(place) = site.find_shared(layout, || self.chain(), false) {
            site.note_repeated(layout, place);
            return Some(place);
        }
        let place = match properties.position(&site.key) {
            Some(position) => Place::Own {
                position,
                is_writable: properties.is_writable(position),
                is_data: !properties.is_accessor(position),
            },
            None => match self.find_inherited(site)? {
                place @ Place::Inherited {
                    chain,
                    holder,
                    position,
                } => {
                    // SAFETY: it was just found in the chain, which holds it.
                    let holder = unsafe { &*holder }.properties.borrow();
                    match holder.slot_at(position)? {
                        Slot::Accessor(_) => place,
                        Slot::Data(_) if holder.is_writable(position) => Place::Added {
                            chain,
                            shape: site.added_to(properties)?,
                        },
                        Slot::Data(_) => return None,
                    }
                }
                Place::Missing(chain) => Place::Added {
                    chain,
                    shape: site.added_to(properties)?,
                },
                _ => return None,
            },
        };
        if is_crowded {
            site.note_shared(layout, place, false);
        } else {
            site.note(layout, place);
        }
        Some(place)
    }

    /// Whether looking for the property finds nothing, and runs nothing.
    pub(crate) fn plainly_lacks(&self, key: &PropertyKey) -> bool {
        let mut object = self.clone();
        loop {
            let is_missing = match object.slots() {
                Slots::Instance(_) => matches!(object.own(key), Ok(Own::Missing)),
                _ => object.has_plain(key) && object.plain_properties().slot(key).is_none(),
            };
            if !is_missing {
                return false;
            }
            let Some(prototype) = object.0.prototype.get() else {
                return true;
            };
            object = prototype;
        }
    }

    /// `[[Get]]`.
    pub fn get(&self, key: &PropertyKey, receiver: &Value) -> Completion {
        let mut object = self;
        // Nothing runs or changes until there is a getter, or an object that needs more than a look
        // at its properties.
        while object.has_plain(key) {
            // SAFETY: as above.
            let (properties, prototype) = unsafe { (object.properties(), object.prototype()) };
            match properties.slot(key) {
                Some(Slot::Data(value)) => return Ok(value.clone()),
                Some(Slot::Accessor(_)) => break,
                None => {}
            }
            match prototype {
                Some(parent) => object = parent,
                None => return Ok(Value::Undefined),
            }
        }
        object.clone().get_other(key, receiver)
    }

    /// [`get`](Self::get) that may run code.
    #[inline(never)]
    fn get_other(self, key: &PropertyKey, receiver: &Value) -> Completion {
        let mut object = self;
        loop {
            match object.slots() {
                Slots::Proxy(proxy) => return proxy::get(proxy, key, receiver),
                Slots::TypedArray(array) => {
                    if let Some(index) = typed_array::numeric_index(key) {
                        return Ok(array.get(index).unwrap_or_default());
                    }
                }
                _ => {}
            }
            match object.own(key)? {
                Own::Data(value) => return Ok(value),
                Own::Getter(Value::Undefined) => return Ok(Value::Undefined),
                Own::Getter(getter) => return crate::call(&getter, receiver, &[]),
                Own::Missing => {}
            }
            let Some(parent) = object.0.prototype.get() else {
                return Ok(Value::Undefined);
            };
            object = parent;
        }
    }

    /// `[[Set]]`.
    pub fn set(&self, key: &PropertyKey, mut value: Value, receiver: &Value) -> Completion<bool> {
        let own_receiver = matches!(receiver, Value::Object(object) if object == self);
        let mut is_new = false;
        if own_receiver {
            self.will_hold(&value);
            match (self.slots(), key) {
                (Slots::Ordinary(_), _) => {
                    let mut properties = self.0.properties.borrow_mut();
                    if let Some(position) = properties.position(key) {
                        if let Some(own) = properties.writable_at(position) {
                            let old = std::mem::replace(own, value);
                            // Freeing the old value can run into this object again.
                            drop(properties);
                            drop(old);
                            return Ok(true);
                        }
                    } else {
                        is_new = self.0.is_extensible();
                    }
                }
                (Slots::Array(array), PropertyKey::Index(index)) => {
                    match array.replace(*index, value) {
                        Ok(()) => return Ok(true),
                        Err(new) => value = new,
                    }
                }
                (Slots::Instance(instance), _) => {
                    if let Some(field) = instance.position(key) {
                        let properties = self.0.properties.borrow();
                        let position = properties.position(key);
                        let is_writable = |it| properties.is_writable(it);
                        if !position.map_or_else(|| instance.may_grow(), is_writable) {
                            return Ok(false);
                        }
                        drop(properties);
                        instance.write(field, value)?;
                        return Ok(true);
                    }
                }
                _ => {}
            }
        }
        let mut object = self.clone();
        loop {
            match object.slots() {
                Slots::Proxy(proxy) => return proxy::set(proxy, key, value, receiver),
                Slots::Namespace(_) => return Ok(false),
                Slots::TypedArray(array) => {
                    if let Some(index) = typed_array::numeric_index(key) {
                        if array.is_immutable() {
                            return Ok(false);
                        }
                        if matches!(receiver, Value::Object(r) if *r == object) {
                            array.set(index, &value)?;
                            return Ok(true);
                        }
                        if array.get(index).is_none() {
                            return Ok(true);
                        }
                    }
                }
                _ => {}
            }
            let target = if is_new && object == *self {
                Target::Missing
            } else {
                object.own_target(key)?
            };
            match target {
                Target::Missing => {}
                Target::Writable => break,
                Target::ReadOnly | Target::Setter(Value::Undefined) => return Ok(false),
                Target::Setter(setter) => {
                    crate::call(&setter, receiver, &[value])?;
                    return Ok(true);
                }
            }
            let Some(parent) = object.0.prototype.get() else {
                break;
            };
            object = parent;
        }
        let Value::Object(receiver) = receiver else {
            return Ok(false);
        };
        if is_new {
            self.changed();
            let mut properties = self.0.properties.borrow_mut();
            properties.append(key, Attributes::ALL, Slot::Data(value));
            return Ok(true);
        }
        let value = match key {
            PropertyKey::Index(index) if own_receiver => match self.store_element(*index, value) {
                Ok(()) => return Ok(true),
                Err(value) => value,
            },
            _ => value,
        };
        match receiver.get_own_property(key)? {
            Some(existing) => {
                if matches!(existing.value, PropertyValue::Accessor(..))
                    || !existing.attributes.writable
                {
                    return Ok(false);
                }
                receiver.define_own_property(key, PropertyDescriptor::value(value))
            }
            None => {
                receiver.define_own_property(key, PropertyDescriptor::data(value, Attributes::ALL))
            }
        }
    }

    /// `[[Delete]]`.
    pub fn delete(&self, key: &PropertyKey) -> Completion<bool> {
        match self.slots() {
            Slots::Proxy(proxy) => return proxy::delete(proxy, key),
            Slots::Namespace(namespace) if !namespace.has_ordinary(key) => {
                return Ok(!namespace.exports()?.contains_key(key));
            }
            Slots::Array(array) => {
                if let PropertyKey::Index(index) = key
                    && array.remove(*index)
                {
                    return Ok(true);
                }
            }
            _ => {}
        }
        let Some(property) = self.get_own_property(key)? else {
            return Ok(true);
        };
        let is_element = matches!(self.slots(), Slots::TypedArray(_))
            && typed_array::numeric_index(key).is_some();
        if is_element || !property.attributes.configurable {
            return Ok(false);
        }
        if self.field(key).is_some() {
            return Err(unsupported_change(key, "be deleted"));
        }
        self.unmap(key);
        self.changed();
        let _old = self.0.properties.borrow_mut().remove(key);
        Ok(true)
    }

    /// `[[OwnPropertyKeys]]`.
    pub fn own_property_keys(&self) -> Completion<Vec<PropertyKey>> {
        self.materialize();
        let mut keys = match self.slots() {
            Slots::Proxy(proxy) => return proxy::own_property_keys(proxy),
            Slots::Array(array) => {
                let mut keys = array.indices();
                let own = self.0.properties.borrow().keys();
                let split = own
                    .iter()
                    .position(|key| !matches!(key, PropertyKey::Index(_)))
                    .unwrap_or(own.len());
                keys.extend_from_slice(&own[..split]);
                keys.push(key!("length"));
                keys.extend_from_slice(&own[split..]);
                return Ok(keys);
            }
            Slots::String(text) => {
                let mut keys: Vec<_> = (0..text.len()).map(PropertyKey::from_index).collect();
                let own = self.0.properties.borrow().keys();
                let split = own
                    .iter()
                    .position(|key| !matches!(key, PropertyKey::Index(_)))
                    .unwrap_or(own.len());
                keys.extend_from_slice(&own[..split]);
                keys.push(key!("length"));
                keys.extend_from_slice(&own[split..]);
                return Ok(keys);
            }
            Slots::Namespace(namespace) => {
                let mut keys: Vec<_> = namespace.exports()?.keys().cloned().collect();
                keys.sort_by_key(PropertyKey::to_js_string);
                keys
            }
            Slots::TypedArray(array) => (0..array.length().unwrap_or(0))
                .map(PropertyKey::from_index)
                .collect(),
            _ => return Ok(self.0.properties.borrow().keys()),
        };
        keys.extend(self.0.properties.borrow().keys());
        Ok(keys)
    }

    /// `EvaluateCall`. `source` is the callee's source text, for the error if it isn't callable.
    #[inline]
    pub(crate) fn evaluate_call(
        &self,
        this: &Value,
        arguments: &[Value],
        source: &str,
    ) -> Completion {
        if let Slots::Function(function) = self.slots() {
            return function.call(&Call {
                function: self,
                this,
                arguments,
                new_target: None,
                visitor: None,
            });
        }
        if !self.is_callable() {
            return Err(crate::operations::not_a_function(source));
        }
        self.call(this, arguments)
    }

    /// `[[Call]]`.
    pub fn call(&self, this: &Value, arguments: &[Value]) -> Completion {
        match self.slots() {
            Slots::Function(function) => function.call(&Call {
                function: self,
                this,
                arguments,
                new_target: None,
                visitor: None,
            }),
            Slots::BoundFunction(bound) => {
                if bound.arguments.is_empty() {
                    return bound.target.call(&bound.this, arguments);
                }
                let arguments = [&*bound.arguments, arguments].concat();
                bound.target.call(&bound.this, &arguments)
            }
            Slots::Proxy(proxy) => proxy::call_proxy(proxy, this, arguments),
            _ => Err(error::type_error("object is not a function")),
        }
    }

    /// `[[Construct]]`.
    pub fn construct(&self, arguments: &[Value], new_target: &Self) -> Completion<Self> {
        match self.slots() {
            Slots::Function(function) => function.construct(self, arguments, new_target),
            Slots::BoundFunction(bound) => {
                let arguments = [&*bound.arguments, arguments].concat();
                let new_target = if new_target == self {
                    &bound.target
                } else {
                    new_target
                };
                bound.target.construct(&arguments, new_target)
            }
            Slots::Proxy(proxy) => proxy::construct(proxy, arguments, new_target),
            _ => Err(error::type_error("object is not a constructor")),
        }
    }
}

/// `StringGetOwnProperty`, with `length`.
fn string_own_property(text: &JsString, key: &PropertyKey) -> Option<Property> {
    match key {
        PropertyKey::Index(index) => text.code_unit_at(*index as usize).map(|unit| {
            Property::data(
                JsString::from_unit(unit).into(),
                Attributes {
                    enumerable: true,
                    ..Attributes::NONE
                },
            )
        }),
        _ if key.is_length() => Some(Property::data(
            length_to_number(text.len()).into(),
            Attributes::NONE,
        )),
        _ => None,
    }
}

/// The error for a change to the face of an instance that its struct can't have.
#[cold]
fn unsupported_change(key: &PropertyKey, change: &str) -> Throw {
    let name = key.to_js_string();
    error::type_error(&format!(
        "Property '{name}' cannot {change}, as its class is compiled to a struct"
    ))
}

/// What a module namespace object has besides its properties for symbols.
#[derive(Debug)]
pub struct Namespace {
    pub(crate) exports: FxHashMap<PropertyKey, Binding>,
    /// The module that has to run before its exports can be used, for `import defer`.
    deferred: Option<&'static LocalKey<ModuleRecord>>,
}

impl Namespace {
    /// `IsSymbolLikeNamespaceKey`: whether the property would be one that any object has. A promise
    /// that is resolved with the namespace looks for `then`, which must not run the module.
    fn has_ordinary(&self, key: &PropertyKey) -> bool {
        key.is_symbol() || self.deferred.is_some() && *key == key!("then")
    }

    /// What a read of the property gives, if that needs nothing to run.
    pub(crate) fn read(&self, key: &PropertyKey) -> Option<Value> {
        if self.has_ordinary(key) || self.deferred.is_some() {
            return None;
        }
        match self.exports.get(key) {
            Some(binding) => binding.initialized(),
            // It inherits from nothing.
            None => Some(Value::Undefined),
        }
    }

    /// `GetModuleExportsList`.
    fn exports(&self) -> Completion<&FxHashMap<PropertyKey, Binding>> {
        if let Some(module) = self.deferred {
            crate::module::evaluate_deferred(module)?;
        }
        Ok(&self.exports)
    }
}

/// `ModuleNamespaceCreate`, with each export's name and binding.
pub fn module_namespace_create(
    exports: impl IntoIterator<Item = (PropertyKey, Binding)>,
) -> Object {
    namespace_create(exports, None)
}

/// The same for `import defer` of `module`.
pub fn deferred_namespace_create(
    exports: impl IntoIterator<Item = (PropertyKey, Binding)>,
    module: &'static LocalKey<ModuleRecord>,
) -> Object {
    namespace_create(exports, Some(module))
}

fn namespace_create(
    exports: impl IntoIterator<Item = (PropertyKey, Binding)>,
    deferred: Option<&'static LocalKey<ModuleRecord>>,
) -> Object {
    let exports = exports.into_iter().collect();
    let namespace = Object::with_slots(None, Slots::Namespace(Namespace { exports, deferred }));
    let tag = if deferred.is_some() {
        "Deferred Module"
    } else {
        "Module"
    };
    namespace.define(Symbol::to_string_tag(), tag.into(), Attributes::NONE);
    // An ordinary object's never fails.
    let _ = namespace.prevent_extensions();
    namespace
}

/// `CreateUnmappedArgumentsObject`: `arguments` in strict code.
pub fn create_unmapped_arguments_object(arguments: &[Value]) -> Object {
    create_arguments_object(arguments, Vec::new(), None)
}

/// An arguments object. `mapped` are the parameters its elements stand for.
pub(crate) fn create_arguments_object(
    arguments: &[Value],
    mapped: Vec<Option<Binding>>,
    callee: Option<Object>,
) -> Object {
    Object::with_slots(
        Some(intrinsics().object_prototype.clone()),
        Slots::Arguments(Box::new(crate::builtins::Arguments {
            realm: intrinsics(),
            mapped: RefCell::new(mapped),
            initial: RefCell::new(Some((arguments.into(), callee))),
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realm_intrinsics_are_immortal() {
        let realm = intrinsics();
        let push = realm
            .array_prototype
            .get_own_property(&key!("push"))
            .unwrap()
            .unwrap();
        let push_object = match push.value {
            PropertyValue::Data(Value::Object(object)) => object,
            other => panic!("expected Array.prototype.push object, got {other:?}"),
        };
        for intrinsic in [
            &realm.object_prototype,
            &realm.array_prototype,
            &realm.string_prototype,
            &push_object,
        ] {
            assert!(intrinsic.is_immortal());
            assert_eq!(intrinsic.strong_count(), IMMORTAL as usize);
            let cloned = intrinsic.clone();
            assert_eq!(intrinsic.strong_count(), IMMORTAL as usize);
            let weak = intrinsic.downgrade();
            let weak_clone = weak.clone();
            let upgraded = weak_clone.upgrade().expect("immortal stays alive");
            assert!(upgraded.is_immortal());
            assert_eq!(intrinsic.strong_count(), IMMORTAL as usize);
            drop(upgraded);
            drop(weak_clone);
            assert!(weak.upgrade().is_some());
            drop(weak);
            drop(cloned);
            assert_eq!(intrinsic.strong_count(), IMMORTAL as usize);
        }
    }

    #[test]
    fn ordinary_objects_track_strong_and_weak_counts() {
        struct DropGuard {
            weak: WeakObject,
            dropped: std::rc::Rc<Cell<bool>>,
        }

        impl Drop for DropGuard {
            fn drop(&mut self) {
                assert!(
                    self.weak.upgrade().is_none(),
                    "weak must not upgrade during Data::drop"
                );
                self.dropped.set(true);
            }
        }

        let _ = intrinsics();
        heap::start();

        let plain = Object::new();
        assert!(!plain.is_immortal());
        assert_eq!(plain.strong_count(), 1);
        let cloned = plain.clone();
        assert_eq!(plain.strong_count(), 2);
        drop(cloned);
        assert_eq!(plain.strong_count(), 1);
        let weak_plain = plain.downgrade();
        let upgraded = weak_plain.upgrade().expect("strong ref alive");
        assert_eq!(plain.strong_count(), 2);
        drop(upgraded);
        assert_eq!(plain.strong_count(), 1);
        drop(plain);
        assert!(weak_plain.upgrade().is_none());
        drop(weak_plain);

        // Verify Data::drop runs when strong count hits 0 and weak cannot upgrade inside Drop.
        let dropped = std::rc::Rc::new(Cell::new(false));
        let guarded = Object::create(None);
        let weak = guarded.downgrade();
        let weak_clone = weak.clone();
        guarded.0.fill_slots(Slots::Host(Box::new(DropGuard {
            weak: weak_clone,
            dropped: dropped.clone(),
        })));
        assert!(!dropped.get());
        drop(guarded);
        assert!(dropped.get());
        assert!(weak.upgrade().is_none());
        drop(weak);
    }

    #[test]
    fn ordinary_objects_keep_small_and_trailing_slots_inline() {
        let assert_num = |obj: &Object, name: &str, expected: f64| {
            let value = obj.own_plain(&PropertyKey::from(name));
            assert!(
                matches!(value, Some(Value::Number(n)) if n.get().to_bits() == expected.to_bits()),
                "expected {name} == {expected}, got {value:?}"
            );
        };
        let assert_str = |obj: &Object, name: &str, expected: &str| {
            let value = obj.own_plain(&PropertyKey::from(name));
            assert!(
                matches!(value, Some(Value::String(ref s)) if *s == *expected),
                "expected {name} == {expected:?}, got {value:?}"
            );
        };

        let _ = intrinsics();
        heap::start();

        // Object::new() starts inline, stays inline through 3 properties and deletes, and spills
        // cleanly on the 4th property.
        let obj = Object::new();
        assert!(obj.plain_properties().is_inline());
        obj.define("a", Value::from(1.0), Attributes::ALL);
        obj.define("b", Value::from(2.0), Attributes::ALL);
        obj.define("c", Value::from(3.0), Attributes::ALL);
        assert!(obj.plain_properties().is_inline());
        assert_eq!(obj.plain_properties().len(), 3);
        assert!(obj.delete(&key!("b")).unwrap());
        assert!(obj.plain_properties().is_inline());
        assert_eq!(obj.plain_properties().len(), 2);
        obj.define("d", Value::from(4.0), Attributes::ALL);
        assert!(obj.plain_properties().is_inline());
        obj.define("e", Value::from(5.0), Attributes::ALL);
        assert!(!obj.plain_properties().is_inline());
        assert_num(&obj, "a", 1.0);
        assert_num(&obj, "c", 3.0);
        assert_num(&obj, "d", 4.0);
        assert_num(&obj, "e", 5.0);

        // Object::with_shape stays inline for 2 (InlineSlots), 4 and 10 (trailing slots), and
        // spills cleanly when adding another property beyond trailing capacity.
        let shape2 = Shape::of(&[key!("x"), key!("y")]).unwrap();
        let o2 = Object::with_shape(shape2, [Value::from(10.0), Value::from(20.0)]);
        assert!(o2.plain_properties().is_inline());
        assert_num(&o2, "x", 10.0);
        assert_num(&o2, "y", 20.0);

        let shape4 = Shape::of(&[key!("k0"), key!("k1"), key!("k2"), key!("k3")]).unwrap();
        let o4 = Object::with_shape(
            shape4,
            [
                Value::from(0.0),
                Value::from(1.0),
                Value::from(2.0),
                Value::from(3.0),
            ],
        );
        assert!(o4.plain_properties().is_inline());
        o4.define("extra", Value::from(99.0), Attributes::ALL);
        assert!(!o4.plain_properties().is_inline());
        assert_num(&o4, "k3", 3.0);
        assert_num(&o4, "extra", 99.0);

        let keys10: Vec<PropertyKey> = (0..10)
            .map(|i| PropertyKey::from(format!("f{i}").as_str()))
            .collect();
        let shape10 = Shape::of(&keys10).unwrap();
        let o10 = Object::with_shape::<10>(shape10, std::array::from_fn(Value::from));
        assert!(o10.plain_properties().is_inline());
        // WeakObject clone/upgrade/drop preserves the packed trailing slot count in weak.
        let w10 = o10.downgrade();
        let w10_clone = w10.clone();
        let upgraded = w10_clone.upgrade().expect("o10 still alive");
        assert_num(&upgraded, "f9", 9.0);
        drop(upgraded);
        o10.define("overflow", Value::from(42.0), Attributes::ALL);
        assert!(!o10.plain_properties().is_inline());
        assert_num(&o10, "f0", 0.0);
        assert_num(&o10, "overflow", 42.0);
        drop(o10);
        assert!(w10.upgrade().is_none());
        drop(w10_clone);
        drop(w10);

        // Object::with_values / Object::instance stay inline for 2 and 6 properties.
        let v2 = Object::with_values(shape2, [Value::from(7.0), Value::from(8.0)].into_iter());
        assert!(v2.plain_properties().is_inline());
        assert_num(&v2, "y", 8.0);

        let keys6: Vec<PropertyKey> = (0..6)
            .map(|i| PropertyKey::from(format!("v{i}").as_str()))
            .collect();
        let shape6 = Shape::of(&keys6).unwrap();
        let v6 = Object::instance(
            intrinsics().object_prototype.clone(),
            shape6,
            (0..6).map(Value::from),
            None,
        );
        assert!(v6.plain_properties().is_inline());
        assert_num(&v6, "v5", 5.0);

        // Object::start_with and Object::copy_plain keep small targets inline.
        let literal = Literal::new(vec![key!("p"), key!("q")]);
        let lit_obj = Object::new();
        lit_obj.start_with(literal, [Value::from(11.0), Value::from(22.0)]);
        assert!(lit_obj.plain_properties().is_inline());
        assert_num(&lit_obj, "q", 22.0);

        let copied = Object::new();
        assert!(copied.copy_plain(&lit_obj, &[]));
        assert!(copied.plain_properties().is_inline());
        assert_num(&copied, "p", 11.0);
        assert_num(&copied, "q", 22.0);

        // Data::fill_slots spills inline properties before overwriting Slots::Ordinary.
        let host_obj = Object::new();
        host_obj.define("keep", Value::String("ok".into()), Attributes::ALL);
        assert!(host_obj.plain_properties().is_inline());
        host_obj.0.fill_slots(Slots::Host(Box::new(123_u32)));
        assert!(!host_obj.plain_properties().is_inline());
        assert_str(&host_obj, "keep", "ok");

        // Deep linked chain of inline ordinary objects drops cleanly via deferred Contents path.
        // `heap::DEEP` is 16 MiB on native, so match `instance::tests` with a 32 MiB stack.
        std::thread::Builder::new()
            .stack_size(1 << 25)
            .spawn(|| {
                let _ = intrinsics();
                heap::start();
                heap::set_stack_start();
                let mut head = Object::new();
                head.define("tag", Value::from(0), Attributes::ALL);
                for i in 1..=100_000 {
                    let node = Object::new();
                    node.define("next", Value::Object(head), Attributes::ALL);
                    node.define("tag", Value::from(i), Attributes::ALL);
                    assert!(node.plain_properties().is_inline());
                    head = node;
                }
                drop(head);
            })
            .expect("spawn deep drop thread")
            .join()
            .expect("deep inline chain drop succeeded");
    }

    #[test]
    fn worker_realm_intrinsics_are_not_immortal_and_free_on_teardown() {
        std::thread::spawn(|| {
            assert!(intrinsics().object_prototype.0.is_immortal());
        })
        .join()
        .expect("main-style thread keeps immortal intrinsics");

        std::thread::spawn(|| {
            crate::lasting::remember();
            let realm = intrinsics();
            assert!(!realm.object_prototype.0.is_immortal());
            let property = realm
                .object_prototype
                .get_own_property(&key!("toString"))
                .expect("object prototype is ordinary")
                .expect("Object.prototype.toString exists");
            let PropertyValue::Data(Value::Object(builtin)) = property.value else {
                panic!("expected Object.prototype.toString to be a function object");
            };
            assert!(!builtin.0.is_immortal());
            let weak = builtin.downgrade();
            drop(builtin);
            crate::realm::tear_down();
            assert!(weak.upgrade().is_none());
        })
        .join()
        .expect("worker thread frees realm built-ins on teardown");
    }
}

//! Property accesses in compiled code, which remember where they found the property.
//!
//! An access usually sees objects of one shape. While it does, the property is in the same place
//! each time, so nothing has to be looked up.

use std::cell::{Cell, OnceCell};

use crate::{
    Attributes, Completion, Holder, Object, PropertyKey, Value,
    builtins::{Slots, typed_array::numeric_index},
    get_v, has_property, key, known_number,
    object::{Data, Special},
    operations::prototype_of_primitive,
    properties::{Layout, Properties, Shape, Slot},
    put_value,
    value::length_to_number,
};

/// How many more kinds of objects than one an access remembers.
const MORE: usize = 3;
/// How often an access can replace what still holds before it uses the memory that all share.
const CROWDED: u8 = 8;
/// How often an access finds something in objects of other kinds than the first before the one that
/// it sees then becomes the first, which takes least time. Objects can have their final shape only
/// after the access has seen them.
const PROMOTED: u8 = 32;
/// How many places accesses remember together. A power of two.
const SHARED: usize = 512;

/// One place in the program that reads or writes the property under a fixed key.
#[repr(C)]
#[derive(Debug)]
pub struct Site {
    first: Entry,
    pub(crate) key: PropertyKey,
    pub(crate) is_length: bool,
    pub(crate) is_byte_length: bool,
    /// The kinds of keys that this is among.
    pub(crate) special: Special,
    /// Whether the program computes the key, so that there may be many like it.
    pub(crate) is_computed: bool,
    /// What it found in objects of other kinds than the first.
    more: OnceCell<Box<[Entry; MORE]>>,
    /// Which of `more` is the next to go.
    next: Cell<usize>,
    /// How often it replaced what still held, up to `CROWDED`.
    replaced: Cell<u8>,
    /// How often it found something in `more` since the first entry last changed.
    others: Cell<u8>,
    /// The layout of the last object, once it is crowded, for which it had to use what all share.
    last: Cell<Option<Layout>>,
    /// The class of the last instance of a struct that it saw through its object, and which field
    /// the property was, if it is one.
    field: Cell<(usize, Option<usize>)>,
}

/// What accesses that see many kinds of objects found.
#[derive(Default)]
struct Shared {
    /// The address of the key, which its accesses, that are never freed, keep alive.
    key: Cell<usize>,
    entry: Entry,
}

thread_local! {
    static FOUND: &'static [Shared; SHARED] =
        crate::lasting::keep(std::array::from_fn(|_| Shared::default()));
}

/// The layout of an object's own properties, and where an access found its property then: a
/// [`Place`] whose parts can be read one by one.
#[repr(C)]
#[derive(Debug)]
struct Entry {
    /// The address of the shape if the layout is that of one, and the property the object's own.
    /// Otherwise 0, which no address is.
    own: Cell<usize>,
    position: Cell<usize>,
    /// The same if the property can be assigned too.
    writable: Cell<usize>,
    /// The same if an object in the prototype chain has the property instead.
    inherited: Cell<usize>,
    holder: Cell<*const Data>,
    chain: Cell<Chain>,
    /// The same if the assignment adds the property.
    added: Cell<usize>,
    shape: Cell<Option<&'static Shape>>,
    layout: Cell<Option<Layout>>,
    kind: Cell<Kind>,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::offset_of!(Site, first) == 0);
    assert!(std::mem::offset_of!(Entry, shape) <= 64);
};

/// The variants of a [`Place`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Own,
    ReadOnly,
    Accessor,
    Inherited,
    Missing,
    Added,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            layout: Cell::new(None),
            own: Cell::new(0),
            writable: Cell::new(0),
            inherited: Cell::new(0),
            added: Cell::new(0),
            kind: Cell::new(Kind::Missing),
            position: Cell::new(0),
            chain: Cell::new(Chain {
                first: 0,
                version: 0,
            }),
            holder: Cell::new(std::ptr::null()),
            shape: Cell::new(None),
        }
    }
}

impl Entry {
    /// The position of the property if this is of an object's own one.
    #[inline]
    fn own(&self, layout: Layout) -> Option<usize> {
        let is_it = self.layout.get() == Some(layout)
            && matches!(self.kind.get(), Kind::Own | Kind::ReadOnly | Kind::Accessor);
        is_it.then(|| self.position.get())
    }

    /// The object in the prototype chain that has the property, and its position there, if that
    /// is what this is of.
    #[inline]
    fn inherited(&self, layout: Layout, chain: impl Fn() -> Chain) -> Option<(*const Data, usize)> {
        let is_it = self.layout.get() == Some(layout)
            && self.kind.get() == Kind::Inherited
            && self.chain.get() == chain();
        is_it.then(|| (self.holder.get(), self.position.get()))
    }

    /// Whether what this has is so in an object of a layout, with this prototype chain.
    #[inline]
    fn is_of(&self, layout: Layout, chain: &impl Fn() -> Chain) -> bool {
        self.layout.get() == Some(layout)
            && (matches!(self.kind.get(), Kind::Own | Kind::ReadOnly | Kind::Accessor)
                || self.chain.get() == chain())
    }

    /// The parts of [`place`](Self::place) that a read needs.
    #[inline]
    fn known(&self) -> Option<Known> {
        match self.kind.get() {
            Kind::Own | Kind::ReadOnly | Kind::Accessor => Some(Known::Own(self.position.get())),
            Kind::Inherited => Some(Known::Inherited(self.holder.get(), self.position.get())),
            Kind::Missing => Some(Known::Missing),
            Kind::Added => None,
        }
    }

    #[inline]
    fn place(&self) -> Option<Place> {
        let (position, chain) = (self.position.get(), self.chain.get());
        Some(match self.kind.get() {
            kind @ (Kind::Own | Kind::ReadOnly | Kind::Accessor) => Place::Own {
                position,
                is_writable: kind == Kind::Own,
                is_data: kind != Kind::Accessor,
            },
            Kind::Inherited => Place::Inherited {
                chain,
                holder: self.holder.get(),
                position,
            },
            Kind::Missing => Place::Missing(chain),
            Kind::Added => Place::Added {
                chain,
                shape: self.shape.get()?,
            },
        })
    }

    /// `special` are the kinds of keys that the access's own is among.
    fn set(&self, layout: Layout, place: Place, special: Special) {
        self.layout.set(Some(layout));
        let shape = layout.shape_address().unwrap_or(0);
        let (own, writable, inherited, added) = match place {
            Place::Own {
                is_writable,
                is_data,
                ..
            } => (
                if is_data { shape } else { 0 },
                if is_writable { shape } else { 0 },
                0,
                0,
            ),
            Place::Inherited { .. } if !special.is_of_some_objects() => (0, 0, shape, 0),
            Place::Added { .. } => (0, 0, 0, shape),
            _ => (0, 0, 0, 0),
        };
        self.own.set(own);
        self.writable.set(writable);
        self.inherited.set(inherited);
        self.added.set(added);
        self.kind.set(match place {
            Place::Own {
                is_writable: true, ..
            } => Kind::Own,
            Place::Own { is_data: true, .. } => Kind::ReadOnly,
            Place::Own { .. } => Kind::Accessor,
            Place::Inherited { .. } => Kind::Inherited,
            Place::Missing(_) => Kind::Missing,
            Place::Added { .. } => Kind::Added,
        });
        if let Some(chain) = place.chain() {
            self.chain.set(chain);
        }
        match place {
            Place::Own { position, .. } => self.position.set(position),
            Place::Inherited {
                holder, position, ..
            } => {
                self.position.set(position);
                self.holder.set(holder);
            }
            Place::Missing(_) => {}
            Place::Added { shape, .. } => self.shape.set(Some(shape)),
        }
    }

    fn copy(&self, other: &Self) {
        self.layout.set(other.layout.get());
        self.own.set(other.own.get());
        self.writable.set(other.writable.get());
        self.inherited.set(other.inherited.get());
        self.added.set(other.added.get());
        self.kind.set(other.kind.get());
        self.position.set(other.position.get());
        self.chain.set(other.chain.get());
        self.holder.set(other.holder.get());
        self.shape.set(other.shape.get());
    }

    /// Whether this is empty, no longer holds, or is of the same objects as what was just found.
    fn is_replaced_by(&self, layout: Layout, place: &Place) -> bool {
        let Some(own) = self.layout.get() else {
            return true;
        };
        let is_same = own == layout;
        let is_chained = !matches!(self.kind.get(), Kind::Own | Kind::ReadOnly | Kind::Accessor);
        match place.chain() {
            Some(new) if is_chained => {
                let old = self.chain.get();
                old.version != new.version || is_same && old.first == new.first
            }
            _ => is_same,
        }
    }
}

/// Where an access found its property, in objects of one layout.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Place {
    /// It is the object's own.
    Own {
        position: usize,
        is_writable: bool,
        is_data: bool,
    },
    /// It is that of an object in the prototype chain, which holds it while the chain is as it
    /// was.
    Inherited {
        chain: Chain,
        holder: *const Data,
        position: usize,
    },
    /// There is none.
    Missing(Chain),
    /// An assignment adds it to the object, which then has this shape.
    Added { chain: Chain, shape: &'static Shape },
}

/// Where a read finds a property that an access found before.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Known {
    Own(usize),
    /// In this object of the prototype chain.
    Inherited(*const Data, usize),
    Missing,
}

/// What a prototype chain was like.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Chain {
    /// The object's prototype, as a number that no other has while this one lives.
    pub(crate) first: usize,
    /// How often any chain that an access looked at had changed.
    pub(crate) version: u64,
}

impl Site {
    /// The field that the key stands for in instances of the class with an address.
    #[inline]
    pub(crate) fn field_of(
        &self,
        class: usize,
        find: impl FnOnce() -> Option<usize>,
    ) -> Option<usize> {
        let (known, field) = self.field.get();
        if known == class {
            return field;
        }
        let field = find();
        self.field.set((class, field));
        field
    }

    /// The access to `name`, which lives as long as the program.
    pub fn new(name: &str) -> &'static Self {
        Self::of(name.into())
    }

    /// The same, kept in `site`. For [`site!`](crate::site!).
    #[cold]
    #[inline(never)]
    pub fn first(name: &str, site: &crate::Made<Self>) -> &'static Self {
        site.set(Self::new(name))
    }

    /// The same for a Symbol.
    #[cold]
    #[inline(never)]
    pub fn first_symbol(symbol: crate::Symbol, site: &crate::Made<Self>) -> &'static Self {
        site.set(Self::of(symbol.into()))
    }

    /// The access to the property under `key`, which must not be an array index.
    pub(crate) fn of(key: PropertyKey) -> &'static Self {
        crate::lasting::keep(Self::with(key, false))
    }

    /// The accesses with a key that the program computes, which must not be an array index.
    pub(crate) fn computed(key: PropertyKey) -> Self {
        Self::with(key, true)
    }

    fn with(key: PropertyKey, is_computed: bool) -> Self {
        let is_length = key == key!("length");
        Self {
            is_computed,
            is_length,
            is_byte_length: key == key!("byteLength"),
            special: Special::of_key(is_length, numeric_index(&key).is_some()),
            key,
            first: Entry::default(),
            more: OnceCell::new(),
            next: Cell::new(0),
            replaced: Cell::new(0),
            others: Cell::new(0),
            last: Cell::new(None),
            field: Cell::new((0, None)),
        }
    }

    /// The shape of objects with these properties once an assignment has added this one.
    pub(crate) fn added_to(&self, properties: &Properties) -> Option<&'static Shape> {
        let shape = properties.shape()?;
        if self.is_computed {
            shape.with(&self.key, Attributes::ALL)
        } else {
            shape.with_fixed(&self.key, Attributes::ALL)
        }
    }

    /// The position of the property that the access found first, if that was the own one of an
    /// object of this layout.
    #[inline]
    pub(crate) fn first_own(&self, layout: Layout) -> Option<usize> {
        self.first.own(layout)
    }

    /// Where the access found the property first, if that was an object in the prototype chain of
    /// an object of this layout, and the chain is as it was.
    #[inline]
    pub(crate) fn first_inherited(
        &self,
        layout: Layout,
        chain: impl Fn() -> Chain,
    ) -> Option<(*const Data, usize)> {
        self.first.inherited(layout, chain)
    }

    /// [`first_inherited`](Self::first_inherited) in one comparison less, if objects like this one
    /// share a shape.
    #[inline]
    pub(crate) fn first_method(
        &self,
        properties: &Properties,
        chain: impl Fn() -> Chain,
    ) -> Option<(*const Data, usize)> {
        let first = &self.first;
        let is_it = properties.is_in(first.inherited.get()) && first.chain.get() == chain();
        is_it.then(|| (first.holder.get(), first.position.get()))
    }

    /// The shape of the object with the property, if objects like this one didn't have it and the
    /// assignment added it.
    #[inline]
    pub(crate) fn first_added(
        &self,
        properties: &Properties,
        chain: impl Fn() -> Chain,
    ) -> Option<&'static Shape> {
        let first = &self.first;
        if !properties.is_in(first.added.get()) || first.chain.get() != chain() {
            return None;
        }
        first.shape.get()
    }

    /// What the property holds that the access found first, if that was the own one of an object
    /// of the same shape.
    #[inline]
    pub(crate) fn first_slot<'p>(&self, properties: &'p Properties) -> Option<&'p Slot> {
        // SAFETY: the access found the property there in an object of that shape.
        unsafe { properties.slot_in(self.first.own.get(), self.first.position.get()) }
    }

    /// The position of the same, if the property can be assigned.
    #[inline]
    pub(crate) fn first_writable(&self, properties: &Properties) -> Option<usize> {
        properties
            .is_in(self.first.writable.get())
            .then(|| self.first.position.get())
    }

    /// What the access found in an object of this layout with this prototype chain.
    #[expect(
        clippy::inline_always,
        reason = "a `Place` returned in memory is copied before its parts have arrived there, \
                  which takes longer than all the rest"
    )]
    #[inline(always)]
    pub(crate) fn find(&self, layout: Layout, chain: impl Fn() -> Chain) -> Option<Place> {
        if self.first.is_of(layout, &chain) {
            return self.first.place();
        }
        self.other(layout, &chain)?.place()
    }

    /// What [`find`](Self::find) does, for a read.
    #[expect(clippy::inline_always, reason = "as for `find`")]
    #[inline(always)]
    pub(crate) fn known(&self, layout: Layout, chain: impl Fn() -> Chain) -> Option<Known> {
        if self.first.is_of(layout, &chain) {
            return self.first.known();
        }
        self.other(layout, &chain)?.known()
    }

    /// What the access found in an object of this kind, if that isn't of the first.
    #[inline]
    fn other(&self, layout: Layout, chain: &impl Fn() -> Chain) -> Option<&Entry> {
        let more = self.more.get()?;
        let entry = more.iter().find(|it| it.is_of(layout, chain))?;
        let others = self.others.get() + 1;
        if others < PROMOTED {
            self.others.set(others);
            return Some(entry);
        }
        self.promote(entry);
        Some(&self.first)
    }

    #[cold]
    #[inline(never)]
    fn promote(&self, entry: &Entry) {
        let first = Entry::default();
        first.copy(&self.first);
        self.first.copy(entry);
        entry.copy(&first);
        self.others.set(0);
    }

    /// Whether the access sees so many kinds of objects that it would only forget one for another.
    ///
    /// Those with a computed key never are: they don't live as long as the memory that is shared.
    #[inline]
    pub(crate) fn is_crowded(&self) -> bool {
        self.replaced.get() >= CROWDED && !self.is_computed
    }

    /// Has a crowded access remember a place itself again, if it sees the same layout twice in a
    /// row. A program that makes one large object after another uses each for a while.
    pub(crate) fn note_repeated(&self, layout: Layout, place: Place) {
        if self.last.replace(Some(layout)) != Some(layout) {
            return;
        }
        let more = self.more.get_or_init(Box::default);
        let next = self.next.get();
        self.next.set((next + 1) % MORE);
        more[next].copy(&self.first);
        self.first.set(layout, place, self.special);
    }

    /// Assignments find other places than reads do where the object lacks the property.
    fn shared(&self, layout: Layout, is_read: bool) -> Option<(&'static Shared, usize)> {
        let key = self.key.address()? + usize::from(is_read);
        let place = (layout.number().wrapping_mul(31).wrapping_add(key) / 16 % SHARED)
            ^ usize::from(is_read);
        Some((&FOUND.with(|found| *found)[place], key))
    }

    /// The same as [`find`](Self::find), of what any crowded access to this key found.
    pub(crate) fn find_shared(
        &self,
        layout: Layout,
        chain: impl Fn() -> Chain,
        is_read: bool,
    ) -> Option<Place> {
        let (shared, key) = self.shared(layout, is_read)?;
        let is_it = shared.key.get() == key && shared.entry.is_of(layout, &chain);
        is_it.then(|| shared.entry.place())?
    }

    /// Remembers what a crowded access found.
    pub(crate) fn note_shared(&self, layout: Layout, place: Place, is_read: bool) {
        if let Some((shared, key)) = self.shared(layout, is_read) {
            shared.key.set(key);
            shared.entry.set(layout, place, self.special);
        }
    }

    /// Remembers what the access found, in place of what is out of date.
    pub(crate) fn note(&self, layout: Layout, place: Place) {
        let entry = if self.first.is_replaced_by(layout, &place) {
            &self.first
        } else {
            let more = self.more.get_or_init(Box::default);
            let entry = more.iter().find(|it| it.is_replaced_by(layout, &place));
            entry.unwrap_or_else(|| {
                let next = self.next.get();
                self.next.set((next + 1) % MORE);
                self.replaced.set(self.replaced.get().saturating_add(1));
                &more[next]
            })
        };
        entry.set(layout, place, self.special);
    }
}

impl Place {
    fn chain(&self) -> Option<Chain> {
        match self {
            Self::Own { .. } => None,
            Self::Inherited { chain, .. } | Self::Added { chain, .. } | Self::Missing(chain) => {
                Some(*chain)
            }
        }
    }
}

/// The [`Site`] of a property access: `site!("name")`, or `site!(symbol own)` for the property under
/// a Symbol that is always the same.
#[macro_export]
macro_rules! site {
    ($text:literal) => {{
        ::std::thread_local!(static SITE: $crate::Made<$crate::Site> = const { $crate::Made::new() });
        SITE.with(|site| site.get_or(|site| $crate::Site::first($text, site)))
    }};
    (symbol $symbol:expr) => {{
        ::std::thread_local!(static SITE: $crate::Made<$crate::Site> = const { $crate::Made::new() });
        SITE.with(|site| site.get_or(|site| $crate::Site::first_symbol($symbol, site)))
    }};
}

/// The [`Site`] of an access to the property under a well-known Symbol.
macro_rules! symbol_site {
    ($name:ident) => {{
        ::std::thread_local!(static SITE: $crate::Made<$crate::Site> = const { $crate::Made::new() });
        SITE.with(|site| {
            site.get_or(|site| site.set($crate::Site::of($crate::Symbol::$name().into())))
        })
    }};
}
pub(crate) use symbol_site;

impl Object {
    /// `Get` of a property with a fixed name.
    #[inline]
    pub(crate) fn read(&self, site: &'static Site) -> Completion {
        get_v_at(&self.into(), site)
    }
}

/// [`get_v`] of a property with a fixed name.
#[inline]
pub fn get_v_at(value: &Value, site: &'static Site) -> Completion {
    // Most are own ones. What the others need is apart, so that these save no registers for it.
    if let Value::Object(object) = value
        && let Some(own) = object.own_at(site)
    {
        return Ok(own);
    }
    get_v_elsewhere(value, site)
}

/// [`get_v_at`] of a method that is called, which most often a prototype has.
#[inline(never)]
pub(crate) fn get_called_at(value: &Value, site: &'static Site) -> Completion {
    if let Value::Object(object) = value
        && let Some(method) = object
            .known_method(site)
            .or_else(|| object.known_method_of_class(site))
    {
        return Ok(Value::Object(method.clone()));
    }
    get_v_at(value, site)
}

/// [`get_v_at`] of `length`, which most often is that of an array or a String.
#[inline]
pub fn get_length(value: &Value) -> Completion {
    match value {
        Value::Object(object) if let Some(array) = object.as_array() => Ok(array.length().into()),
        Value::String(text) => Ok(text.len().into()),
        _ => get_other_length(value),
    }
}

#[inline(never)]
fn get_other_length(value: &Value) -> Completion {
    get_v_at(value, site!("length"))
}

/// The rest of [`get_v_at`]: methods, most often, which a prototype has.
#[inline(never)]
pub(crate) fn get_v_elsewhere(value: &Value, site: &'static Site) -> Completion {
    if let Value::Object(object) = value
        && let Some(found) = object
            .get_first_inherited(site, value)
            .or_else(|| object.get_known(site, value))
    {
        return found;
    }
    get_v_further(value, site)
}

/// What the access hasn't found before, or is special.
#[inline(never)]
fn get_v_further(value: &Value, site: &'static Site) -> Completion {
    if let Value::Object(object) = value {
        if let Slots::Namespace(namespace) = object.slots()
            && let Some(found) = namespace.read(&site.key)
        {
            return Ok(found);
        }
        object.share_keys(site);
        if let Some(found) = object.get_at(site, value) {
            return found;
        }
        if site.is_length
            && let Some(array) = object.as_array()
        {
            return Ok(array.length().into());
        }
    } else if site.is_length {
        if let Value::String(text) = value {
            return Ok(text.len().into());
        }
    } else if let Some(prototype) = prototype_of_primitive(value)
        && let Some(found) = prototype.get_at(site, value)
    {
        return found;
    }
    get_v(value, &site.key)
}

/// Assignments in a row to properties of one object, whose values are known before the first.
///
/// They usually give a new object its properties, all at once then.
#[derive(Debug)]
pub struct Run<const N: usize> {
    sites: [&'static Site; N],
    /// Where they are [`Place::Added`]: the layout before the first and the shape after the last.
    entries: [Entry; MORE + 1],
    /// Which of `entries` is the next to go.
    next: Cell<usize>,
    /// How often in a row they didn't only add properties.
    failures: Cell<u8>,
}

impl<const N: usize> Run<N> {
    /// The assignments to the properties `names`. For [`run!`](crate::run!).
    pub fn new(names: [&str; N]) -> &'static Self {
        Self::with(names.map(Site::new))
    }

    /// The same for the properties `keys`, any of which can be Symbols.
    pub fn of(keys: [PropertyKey; N]) -> &'static Self {
        Self::with(keys.map(Site::of))
    }

    fn with(sites: [&'static Site; N]) -> &'static Self {
        crate::lasting::keep(Self {
            sites,
            entries: Default::default(),
            next: Cell::new(0),
            failures: Cell::new(0),
        })
    }

    /// The assignments one by one.
    pub const fn sites(&self) -> &[&'static Site; N] {
        &self.sites
    }

    /// The shape of an object of this layout, with this prototype chain, once they have added
    /// all properties, if that is all that they do.
    #[inline]
    pub(crate) fn find(&self, layout: Layout, chain: impl Fn() -> Chain) -> Option<&'static Shape> {
        match self.entries.iter().find(|it| it.is_of(layout, &chain)) {
            Some(entry) => entry.shape.get(),
            None => self.look(layout, chain()),
        }
    }

    /// Puts together what the single assignments found, as they last did.
    #[inline(never)]
    fn look(&self, layout: Layout, chain: Chain) -> Option<&'static Shape> {
        let failures = self.failures.get();
        self.failures.set(failures.wrapping_add(1));
        if failures >= CROWDED && !failures.is_multiple_of(64) {
            return None;
        }
        let mut before = layout;
        let mut last = None;
        for site in &self.sites {
            let Some(Place::Added { shape, .. }) = site.find(before, || chain) else {
                return None;
            };
            before = Layout::of(shape);
            last = Some(shape);
        }
        let shape = last?;
        self.failures.set(0);
        let next = self.next.get();
        self.next.set((next + 1) % self.entries.len());
        self.entries[next].set(layout, Place::Added { chain, shape }, Special::NONE);
        last
    }
}

/// The [`Run`] of assignments in a row.
#[macro_export]
macro_rules! run {
    ($($name:literal),+) => {{
        ::std::thread_local!(
            static RUN: $crate::Made<$crate::Run<{ [$($name),+].len() }>> =
                const { $crate::Made::new() }
        );
        RUN.with(|run| run.get_or(|run| run.set($crate::Run::new([$($name),+]))))
    }};
}

/// One cached shape and slot-index tuple for a [`ReadRun`].
#[derive(Debug)]
struct ReadEntry<const N: usize> {
    shape: Cell<usize>,
    positions: Cell<[usize; N]>,
}

impl<const N: usize> Default for ReadEntry<N> {
    fn default() -> Self {
        Self {
            shape: Cell::new(0),
            positions: Cell::new([0; N]),
        }
    }
}

/// Reads in a row of properties of one object, cached as a single shape check and slot positions.
#[derive(Debug)]
pub struct ReadRun<const N: usize> {
    sites: [&'static Site; N],
    special: Special,
    entries: [ReadEntry<N>; 2],
    next: Cell<u8>,
    failures: Cell<u8>,
}

impl<const N: usize> ReadRun<N> {
    /// Creates a cached read run for the fixed property names `names`. For [`read_run!`](crate::read_run!).
    pub fn new(names: [&str; N]) -> &'static Self {
        let sites = names.map(Site::new);
        let mut special = Special::NONE;
        for site in &sites {
            special = special.union(site.special);
        }
        crate::lasting::keep(Self {
            sites,
            special,
            entries: std::array::from_fn(|_| ReadEntry::default()),
            next: Cell::new(0),
            failures: Cell::new(0),
        })
    }

    /// The individual property sites in source order.
    pub const fn sites(&self) -> &[&'static Site; N] {
        &self.sites
    }

    pub(crate) const fn special(&self) -> Special {
        self.special
    }

    /// Returns the cached shape address and slot positions if `properties` matches an entry, or
    /// attempts to resolve and cache them.
    #[inline]
    pub(crate) fn positions_in(&self, properties: &Properties) -> Option<(usize, [usize; N])> {
        for entry in &self.entries {
            let shape = entry.shape.get();
            if shape != 0 && properties.is_in(shape) {
                return Some((shape, entry.positions.get()));
            }
        }
        self.look(properties)
    }

    #[inline(never)]
    fn look(&self, properties: &Properties) -> Option<(usize, [usize; N])> {
        let failures = self.failures.get();
        self.failures.set(failures.wrapping_add(1));
        if failures >= CROWDED && !failures.is_multiple_of(64) {
            return None;
        }
        let shape = properties.shape()?;
        let mut positions = [0; N];
        for (slot, site) in positions.iter_mut().zip(&self.sites) {
            let position = shape.position(&site.key)?;
            if shape.entries()[position].is_accessor {
                return None;
            }
            *slot = position;
        }
        let address = std::ptr::from_ref(shape) as usize;
        let next = usize::from(self.next.get());
        self.next.set(u8::from(next == 0));
        self.failures.set(0);
        self.entries[next].shape.set(address);
        self.entries[next].positions.set(positions);
        Some((address, positions))
    }
}

/// The [`ReadRun`] of batched property reads in a row.
#[macro_export]
macro_rules! read_run {
    ($($name:literal),+) => {{
        ::std::thread_local!(
            static RUN: $crate::Made<$crate::ReadRun<{ [$($name),+].len() }>> =
                const { $crate::Made::new() }
        );
        RUN.with(|run| run.get_or(|run| run.set($crate::ReadRun::new([$($name),+]))))
    }};
}

/// Reads several fixed properties at once when all are own plain data properties of a cached
/// shape, otherwise reads them sequentially in source order.
#[inline]
pub fn get_values_at<const N: usize>(
    value: &Value,
    run: &'static ReadRun<N>,
) -> Completion<[Value; N]> {
    if let Value::Object(object) = value
        && let Some(values) = object.read_all(run)
    {
        return Ok(values);
    }
    get_values_each(value, run)
}

#[inline(never)]
fn get_values_each<const N: usize>(
    value: &Value,
    run: &'static ReadRun<N>,
) -> Completion<[Value; N]> {
    let mut values: [Value; N] = std::array::from_fn(|_| Value::Undefined);
    for (out, site) in values.iter_mut().zip(run.sites()) {
        *out = get_v_at(value, site)?;
    }
    Ok(values)
}

/// One `instanceof` in the program: how it reads the function on its right.
#[derive(Debug)]
pub struct InstanceSite {
    pub(crate) test: &'static Site,
    pub(crate) prototype: &'static Site,
}

impl InstanceSite {
    /// For [`instance_site!`](crate::instance_site!).
    pub fn create() -> &'static Self {
        crate::lasting::keep(Self {
            test: Site::of(crate::Symbol::has_instance().into()),
            prototype: Site::of(key!("prototype")),
        })
    }
}

/// The [`InstanceSite`] of an `instanceof`.
#[macro_export]
macro_rules! instance_site {
    () => {{
        ::std::thread_local!(
            static SITE: $crate::Made<$crate::InstanceSite> = const { $crate::Made::new() }
        );
        SITE.with(|site| site.get_or(|site| site.set($crate::InstanceSite::create())))
    }};
}

/// Whether an object has a property with a fixed name: `name in object`.
#[inline]
pub fn has_property_at(value: &Value, site: &'static Site) -> Completion<bool> {
    if let Value::Object(object) = value
        && let Some(found) = object.has_at(site)
    {
        return Ok(found);
    }
    has_property(value, &site.key.to_value())
}

/// [`put_value`] of a property with a fixed name.
#[inline]
pub fn put_value_at(value: &Value, site: &'static Site, new: Value) -> Completion<()> {
    let new = match value {
        Value::Object(object) => match object.set_at(site, new, value) {
            Ok(result) => return result,
            Err(new) => new,
        },
        _ => new,
    };
    put_value(value, &site.key, new)
}

/// [`put_value_at`] of several properties in a row.
#[inline]
pub fn put_values_at<const N: usize>(
    value: &Value,
    run: &'static Run<N>,
    new: [Value; N],
) -> Completion<()> {
    put_all(value, run, new, put_value_at)
}

/// Does all assignments of `run` at once if that only adds properties and `new` makes the values
/// then, or else nothing. What `new` reads of the object has no getters, if `run` assigns to it.
#[inline]
pub fn add_values_at<const N: usize>(
    value: &Value,
    run: &'static Run<N>,
    new: impl FnOnce() -> Completion<Option<[Value; N]>>,
) -> Completion<bool> {
    let Value::Object(object) = value else {
        return Ok(false);
    };
    let Some(shape) = object.shape_after(run) else {
        return Ok(false);
    };
    let new = new()?;
    let is_adding = new.is_some();
    if let Some(new) = new {
        object.add_all_of(shape, new);
    }
    Ok(is_adding)
}

/// Gives an object all its properties at once if it can, and else assigns one after the other.
#[inline]
pub(crate) fn put_all<const N: usize>(
    value: &Value,
    run: &'static Run<N>,
    new: [Value; N],
    put: impl Fn(&Value, &'static Site, Value) -> Completion<()>,
) -> Completion<()> {
    let new = match value {
        Value::Object(object) => match object.add_all(run, new) {
            Ok(()) => return Ok(()),
            Err(new) => new,
        },
        _ => new,
    };
    for (site, new) in run.sites().iter().zip(new) {
        put(value, site, new)?;
    }
    Ok(())
}

/// [`get_v_at`] of a property that the compiler proved to be a Number.
#[inline]
pub fn get_number_at(value: &Value, site: &'static Site) -> Completion<f64> {
    if let Value::Object(object) = value
        && let Some(number) = object.number_at(site)
    {
        return Ok(number);
    }
    Ok(known_number(&get_v_at(value, site)?))
}

/// [`get_number_at`] of the `length` of what the program declares to be a typed array.
#[inline]
pub fn get_numbers_length(holder: impl Holder, site: &'static Site) -> Completion<f64> {
    let length = holder.look(|value| match value {
        Value::Object(object) => object.typed_array_length(),
        _ => None,
    });
    match length {
        Some(length) => Ok(length_to_number(length)),
        None => other_length(&holder.held(), site),
    }
}

#[cold]
#[inline(never)]
fn other_length(value: &Value, site: &'static Site) -> Completion<f64> {
    if let Value::Object(object) = value
        && let Some(length) = object.typed_array_length_at(site)
    {
        return Ok(length_to_number(length));
    }
    get_number_at(value, site)
}

/// [`put_value_at`] of a Number.
#[inline]
pub fn put_number_at(value: &Value, site: &'static Site, new: f64) -> Completion<()> {
    if let Value::Object(object) = value
        && object.set_number_at(site, new)
    {
        return Ok(());
    }
    put_value_at(value, site, Value::number(new))
}

#[cfg(test)]
mod tests {
    use super::Site;
    use super::{get_v_at, put_value_at};
    use crate::{Attributes, Object, Property, Value, put_value, realm::intrinsics};

    fn object(prototype: Option<Object>, names: &[&str]) -> Value {
        let _ = intrinsics();
        let object = Object::create(prototype);
        for name in names {
            object.store(
                &(*name).into(),
                Property::data(Value::String((*name).into()), Attributes::ALL),
            );
        }
        object.into()
    }

    fn read(site: &'static Site, value: &Value) -> String {
        match get_v_at(value, site).unwrap() {
            Value::String(text) => text.to_string(),
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn finds_the_property_whatever_the_shape() {
        crate::heap::start();
        let site = Site::new("x");
        let shapes = [object(None, &["x", "y"]), object(None, &["y", "x"])];
        let without = object(None, &["y"]);
        for _ in 0..3 {
            for value in &shapes {
                assert_eq!(read(site, value), "x");
                assert_eq!(read(site, value), "x");
            }
            assert_eq!(read(site, &without), "undefined");
        }
    }

    #[test]
    fn finds_the_property_among_many_shapes() {
        crate::heap::start();
        let site = Site::new("many");
        let names: Vec<String> = (0..12).map(|index| format!("k{index}")).collect();
        let parent = object(None, &["many"]);
        let read_all = |inherited: &str| {
            for (index, name) in names.iter().enumerate() {
                let own = object(None, &[name, "many"]);
                let child = object(parent.as_object().cloned(), &[name]);
                let without = object(None, &[name, "x"]);
                assert_eq!(read(site, &own), "many", "{index}");
                assert_eq!(read(site, &child), inherited, "{index}");
                assert_eq!(read(site, &without), "undefined", "{index}");
            }
        };
        for _ in 0..3 {
            read_all("many");
        }
        assert!(site.is_crowded());
        put_value(&parent, &"many".into(), 1.0.into()).unwrap();
        read_all("1");
        parent.as_object().unwrap().delete(&"many".into()).unwrap();
        read_all("undefined");
        read_all("undefined");
        put_value(&parent, &"other".into(), 1.0.into()).unwrap();
        put_value(&parent, &"many".into(), 2.0.into()).unwrap();
        read_all("2");
    }

    #[test]
    fn follows_changes_of_the_prototype() {
        crate::heap::start();
        let site = Site::new("m");
        let parent = object(None, &["m"]);
        let other = object(None, &["a", "m"]);
        let child = object(parent.as_object().cloned(), &["own"]);
        assert_eq!(read(site, &child), "m");
        assert_eq!(read(site, &child), "m");
        put_value(&parent, &"m".into(), 1.0.into()).unwrap();
        assert_eq!(read(site, &child), "1");
        let object = child.as_object().unwrap();
        object.set_prototype_of(other.as_object().cloned()).unwrap();
        assert_eq!(read(site, &child), "m");
        object.set_prototype_of(None).unwrap();
        assert_eq!(read(site, &child), "undefined");
        object
            .set_prototype_of(parent.as_object().cloned())
            .unwrap();
        parent.as_object().unwrap().delete(&"m".into()).unwrap();
        assert_eq!(read(site, &child), "undefined");
        put_value(&child, &"m".into(), 2.0.into()).unwrap();
        assert_eq!(read(site, &child), "2");
    }

    #[test]
    fn follows_changes_of_a_prototype_with_its_own_keys() {
        crate::heap::start();
        let site = Site::new("push");
        let array: Value = crate::create_array_from_list([]).into();
        let prototype = &intrinsics().array_prototype;
        let push = prototype.get_own_property(&"push".into()).unwrap().unwrap();
        let is_push = |value: &Value| {
            let found = get_v_at(value, site).unwrap();
            matches!(found, Value::Object(function) if function.is_callable())
        };
        assert!(is_push(&array));
        assert!(is_push(&array));
        // A new value in the same place.
        let property = |text: &str| Property::data(Value::String(text.into()), Attributes::ALL);
        prototype.store(&"push".into(), property("new"));
        assert_eq!(read(site, &array), "new");
        // Another place.
        prototype.delete(&"concat".into()).unwrap();
        assert_eq!(read(site, &array), "new");
        prototype.delete(&"push".into()).unwrap();
        assert_eq!(read(site, &array), "undefined");
        prototype.store(&"push".into(), push);
        assert!(is_push(&array));
        put_value(&array, &"push".into(), Value::String("own".into())).unwrap();
        assert_eq!(read(site, &array), "own");
    }

    #[test]
    fn a_write_respects_read_only_properties() {
        crate::heap::start();
        let site = Site::new("x");
        let open = object(None, &["x"]);
        let frozen = object(None, &["x"]);
        put_value_at(&open, site, 1.0.into()).unwrap();
        put_value_at(&open, site, 2.0.into()).unwrap();
        frozen
            .as_object()
            .unwrap()
            .store(&"x".into(), Property::data(Value::Null, Attributes::NONE));
        assert!(put_value_at(&frozen, site, 3.0.into()).is_err());
        assert_eq!(read(site, &open), "2");
        assert_eq!(read(site, &frozen), "null");
    }

    #[test]
    fn get_values_at_batches_shapes_and_preserves_semantics() {
        use super::{ReadRun, get_values_at};
        use crate::{PropertyDescriptor, is_strictly_equal, native_closure};

        crate::heap::start();
        let run = ReadRun::new(["a", "b"]);
        let text = |v: &Value| match v {
            Value::String(s) => s.to_string(),
            other => format!("{other:?}"),
        };
        let make = |pairs: &[(&str, &str)]| -> Value {
            let obj = Object::create(None);
            for (k, v) in pairs {
                obj.store(
                    &(*k).into(),
                    Property::data(Value::String((*v).into()), Attributes::ALL),
                );
            }
            obj.into()
        };

        // Monomorphic, bimorphic, and third shape with extra leading property.
        let s1 = make(&[("a", "a1"), ("b", "b1")]);
        let s2 = make(&[("b", "b2"), ("a", "a2")]);
        let s3 = make(&[("c", "c3"), ("a", "a3"), ("b", "b3")]);
        for _ in 0..3 {
            let [a, b] = get_values_at(&s1, run).unwrap();
            assert_eq!((text(&a), text(&b)), ("a1".into(), "b1".into()));
            let [a, b] = get_values_at(&s2, run).unwrap();
            assert_eq!((text(&a), text(&b)), ("a2".into(), "b2".into()));
            let [a, b] = get_values_at(&s3, run).unwrap();
            assert_eq!((text(&a), text(&b)), ("a3".into(), "b3".into()));
        }

        // Missing and inherited properties fall back cleanly.
        let missing = make(&[("a", "only-a")]);
        let [a, b] = get_values_at(&missing, run).unwrap();
        assert_eq!((text(&a), text(&b)), ("only-a".into(), "undefined".into()));
        let parent = make(&[("b", "from-parent")]);
        let child = Object::create(Some(parent.as_object().cloned().unwrap()));
        child.store(
            &"a".into(),
            Property::data(Value::String("own-a".into()), Attributes::ALL),
        );
        let [a, b] = get_values_at(&child.into(), run).unwrap();
        assert_eq!((text(&a), text(&b)), ("own-a".into(), "from-parent".into()));

        // Getter on `a` mutating `b` must be observed when `b` is read next.
        let mutating = make(&[("a", "unused"), ("b", "before")]);
        let target = mutating.clone();
        let getter = native_closure("getA", move |_| {
            put_value(&target, &"b".into(), Value::String("after".into()))?;
            Ok(Value::String("from-getter".into()))
        });
        mutating
            .as_object()
            .unwrap()
            .define_own_property(
                &"a".into(),
                PropertyDescriptor {
                    get: Some(getter),
                    enumerable: Some(true),
                    configurable: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        let [a, b] = get_values_at(&mutating, run).unwrap();
        assert_eq!((text(&a), text(&b)), ("from-getter".into(), "after".into()));

        // Replacing `a` in place on a cached shape with an accessor must invoke the getter.
        let replaced = make(&[("a", "data-a"), ("b", "data-b")]);
        let _ = get_values_at(&replaced, run).unwrap();
        let replacement_getter = native_closure("getA2", |_| Ok(Value::String("acc-a".into())));
        replaced
            .as_object()
            .unwrap()
            .define_own_property(
                &"a".into(),
                PropertyDescriptor {
                    get: Some(replacement_getter),
                    enumerable: Some(true),
                    configurable: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        let [a, b] = get_values_at(&replaced, run).unwrap();
        assert_eq!((text(&a), text(&b)), ("acc-a".into(), "data-b".into()));

        // Frozen / non-extensible plain object still reads both values cleanly.
        let frozen = make(&[("a", "fa"), ("b", "fb")]);
        frozen.as_object().unwrap().prevent_extensions().unwrap();
        for _ in 0..2 {
            let [a, b] = get_values_at(&frozen, run).unwrap();
            assert_eq!((text(&a), text(&b)), ("fa".into(), "fb".into()));
        }

        // Array with `length` falls back cleanly.
        let len_run = ReadRun::new(["length", "tag"]);
        let array = crate::create_array_from_list([Value::String("x".into())]);
        array.store(
            &"tag".into(),
            Property::data(Value::String("ok".into()), Attributes::ALL),
        );
        let [len, tag] = get_values_at(&array.into(), len_run).unwrap();
        assert!(is_strictly_equal(&len, 1.0));
        assert_eq!(text(&tag), "ok");

        // Undefined throws TypeError referencing the first key.
        let err = get_values_at(&Value::Undefined, run).unwrap_err();
        let message = get_v_at(&err.into_value(), Site::new("message")).unwrap();
        assert!(text(&message).contains('a'), "got: {}", text(&message));
    }

    #[test]
    fn call_method_fast_path_for_primitives() {
        use crate::{PropertyDescriptor, call_method, is_strictly_equal, native_closure};

        crate::heap::start();
        let _ = intrinsics();

        let text = Value::String("hello".into());
        let slice_site = Site::new("slice");
        let slice_source = "s.slice";
        for _ in 0..3 {
            let out = call_method(&text, slice_site, &[1.0.into()], &slice_source).unwrap();
            assert!(matches!(out, Value::String(s) if s.to_string() == "ello"));
        }

        let has_own_site = Site::new("hasOwnProperty");
        let has_own_source = "s.hasOwnProperty";
        for _ in 0..3 {
            let out = call_method(
                &text,
                has_own_site,
                &[Value::String("0".into())],
                &has_own_source,
            )
            .unwrap();
            assert!(is_strictly_equal(&out, true));
        }

        let number = Value::number(1.5);
        let to_fixed_site = Site::new("toFixed");
        let to_fixed_source = "n.toFixed";
        for _ in 0..3 {
            let out = call_method(&number, to_fixed_site, &[1.0.into()], &to_fixed_source).unwrap();
            assert!(matches!(out, Value::String(s) if s.to_string() == "1.5"));
        }

        // Calling a non-callable property (`"hello".length()`) throws TypeError.
        let len_site = Site::new("length");
        let len_source = "s.length";
        assert!(call_method(&text, len_site, &[], &len_source).is_err());

        // Accessor getter on String.prototype runs with primitive `this`.
        let proto = &intrinsics().string_prototype;
        let getter_key: crate::PropertyKey = "__trioxide_test_custom_getter".into();
        let getter_site = Site::new("__trioxide_test_custom_getter");
        let getter_source = "s.__trioxide_test_custom_getter";
        let getter = native_closure("getCustom", |call| {
            assert!(matches!(call.this, Value::String(s) if s == "hello"));
            Ok(native_closure("returned", |_| Ok(7.0.into())))
        });
        proto
            .define_own_property(
                &getter_key,
                PropertyDescriptor {
                    get: Some(getter),
                    enumerable: Some(false),
                    configurable: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        for _ in 0..2 {
            let out = call_method(&text, getter_site, &[], &getter_source).unwrap();
            assert!(is_strictly_equal(&out, 7.0));
        }
        proto.delete(&getter_key).unwrap();

        // Replacing and deleting a custom method on String.prototype is immediately observed.
        let method_key: crate::PropertyKey = "__trioxide_test_custom_method".into();
        let method_site = Site::new("__trioxide_test_custom_method");
        let method_source = "s.__trioxide_test_custom_method";
        proto.store(
            &method_key,
            Property::data(native_closure("v1", |_| Ok(1.0.into())), Attributes::ALL),
        );
        for _ in 0..2 {
            let out = call_method(&text, method_site, &[], &method_source).unwrap();
            assert!(is_strictly_equal(&out, 1.0));
        }
        proto.store(
            &method_key,
            Property::data(native_closure("v2", |_| Ok(2.0.into())), Attributes::ALL),
        );
        let out = call_method(&text, method_site, &[], &method_source).unwrap();
        assert!(is_strictly_equal(&out, 2.0));
        proto.delete(&method_key).unwrap();
        assert!(call_method(&text, method_site, &[], &method_source).is_err());
    }
}

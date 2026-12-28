//! Freeing reference cycles.
//!
//! Reference counts free everything except objects that refer to each other. This finds those,
//! by trial deletion: among a set of nodes (objects and shared bindings), one that has more
//! references than the others in the set account for is in use, as is all it leads to, and the
//! rest is garbage. References from Rust's stack, from closures and from suspended functions
//! aren't accounted for, so whatever they refer to counts as in use. This is why a collection
//! can happen at any time.
//!
//! Most objects are never looked at. Nodes are numbered in the order they are created, and a
//! cycle needs at least one reference from a node to a newer one. Only a node that gets such a
//! reference after its creation becomes a *candidate*, and a collection looks at the candidates
//! and what they lead to. An object that only holds what existed before it costs nothing. Nor does
//! one that gets a new object which itself only refers to what is older than both, as most do in
//! `this.items = []`: the new one is numbered as if it had been there first. An instance of a class
//! that is a Rust struct is numbered anew instead, as long as only its constructor refers to it.
//!
//! Collections are generational: what survived one is left out of the next ones, until there are
//! twice as many candidates as the last full collection left, and enough for what that found in
//! use, or the others looked at eight times as much as that. How many new candidates start a
//! collection depends on how much the last one freed.

use std::{
    any::Any,
    cell::{Cell, RefCell},
    mem::ManuallyDrop,
    ops::Deref,
    ptr::NonNull,
    rc::Rc,
};

use rustc_hash::FxHashSet;

use crate::{
    Binding, Object, Value,
    instance::{self, Counted, Cyclic},
    object::{Contents, Special},
    trace::{Reference, Tracer},
};

/// How many new candidates start a collection: at first, and at least. Garbage that waits for one
/// pushes what is in use out of the processor's caches.
const YOUNG_LIMIT: usize = 1_000;

/// And at most, where much of what a collection looks at is still in use. One that comes too early
/// takes what is about to be freed for something that stays.
const MOST_YOUNG_LIMIT: usize = 10_000;

/// How many nodes a collection goes through one by way of the other without making them members. Those
/// take stack.
const MOST_NESTED: usize = 16;

/// At least how many nodes collections look at between two full ones.
const LEAST_UNTIL_FULL: usize = 20_000;

/// For how many nodes a collection leaves room to the next one: 2 MiB.
const MOST_ROOM: usize = 1 << 16;

/// How far apart the numbers of nodes are that are created one after another, which leaves room for
/// those of [`Header::predate`]. There are enough for 2^52 nodes.
const BETWEEN_BIRTHS: u64 = 1 << 12;

/// Sets [`MOST_YOUNG_LIMIT`], so that tests can collect far more often.
const LIMIT_VARIABLE: &str = "TRIOXIDE_COLLECT_EVERY";

/// How much stack can be in use before freeing an object no longer recurses into those it
/// referred to.
const DEEP: usize = if IS_SMALL { 1 << 17 } else { 1 << 24 };

/// How much stack calls can use. Node's have less than 1 MiB, but frames of compiled programs can
/// be larger. What endless recursion touches stays in memory, so this isn't all there is.
const FULL: usize = if IS_SMALL { 1 << 18 } else { 1 << 25 };

/// Whether the stack is that of a WebAssembly module: a megabyte, besides what the engine keeps.
const IS_SMALL: bool = cfg!(target_family = "wasm");

/// What the collector keeps in each node.
#[derive(Debug)]
pub struct Header {
    /// When the node was created. 0 for those of the realm, which live as long as the program.
    birth: Cell<u64>,
    candidate: Cell<bool>,
    /// Whether it survived a collection.
    old: Cell<bool>,
    /// Which properties of an object aren't, or not yet, where most are. This and the next are here
    /// as there is room for them.
    pub(crate) special: Cell<Special>,
    /// Whether an access found something by way of the object, as one in a prototype chain.
    pub(crate) is_watched: Cell<bool>,
    /// Its place in the list of candidates, from 1. During a collection, what that knows of the node:
    /// how many of the references to it no other node accounts for, plus one, with [`LIVE`] and
    /// [`LEADS_ON`], or 0 as long as the collection hasn't come across it.
    place: Cell<u32>,
}

/// Something that is in use leads to the node.
const LIVE: u32 = 1 << 31;

/// The node refers to any that the collection looks at.
const LEADS_ON: u32 = 1 << 30;

/// The most references to a node that are told apart. One with more is always taken to be in use.
const MOST_REFERENCES: usize = LEADS_ON as usize / 2;

impl Default for Header {
    fn default() -> Self {
        Self::new()
    }
}

impl Header {
    /// For a node that is created now.
    #[inline]
    pub fn new() -> Self {
        Self::of_object(Special::NONE)
    }

    /// For an object that is created now.
    #[inline]
    pub(crate) fn of_object(special: Special) -> Self {
        Self {
            birth: Cell::new(next_birth()),
            candidate: Cell::new(false),
            old: Cell::new(false),
            special: Cell::new(special),
            is_watched: Cell::new(false),
            place: Cell::new(0),
        }
    }

    /// Makes the node the newest. Only for one that nothing but its creator refers to.
    pub(crate) fn renew(&self) {
        self.birth.set(next_birth());
    }

    /// The number that would make a node older than this one.
    pub(crate) fn before(&self) -> u64 {
        self.birth.get().saturating_sub(1)
    }

    /// Makes the node as old as `birth`, if it is one that is freed at all, and if all that it refers
    /// to is older still or it is a candidate itself. What refers to the node does so from newer nodes
    /// or from candidates, and still does then.
    pub(crate) fn predate(&self, birth: u64) {
        debug_assert!(birth > 0 && self.birth.get() >= birth);
        self.birth.set(birth);
    }

    /// Whether a cycle through a reference to the node can be missed, if that comes from a node with
    /// the number `birth` that isn't a candidate.
    pub(crate) fn is_since(&self, birth: u64) -> bool {
        self.birth.get() >= birth
    }

    /// Whether the node is a candidate, or never freed.
    #[inline]
    pub(crate) fn is_noted(&self) -> bool {
        self.is_settled()
    }

    /// Whether `value` is newer than the node, so that storing it makes the node a candidate.
    #[inline]
    pub(crate) fn is_older_than(&self, value: &Value) -> bool {
        matches!(value, Value::Object(object) if self.is_older_than_node(object.header()))
    }

    /// Whether storing a reference to the node with the header `other` makes this node a
    /// candidate.
    #[inline]
    pub(crate) fn is_older_than_node(&self, other: &Self) -> bool {
        self.birth.get() <= other.birth.get()
    }

    /// Whether [`add_candidate`] has nothing to do.
    #[inline]
    fn is_settled(&self) -> bool {
        self.candidate.get() || self.birth.get() == 0
    }

    /// Whether a collection leaves the node out.
    fn is_outside(&self, full: bool) -> bool {
        self.birth.get() == 0 || !full && self.old.get()
    }
}

impl Header {
    /// Takes the node off the list of candidates. For one that is being freed, before anything
    /// else is, as its place in the list can't change any more.
    #[inline]
    pub(crate) fn leave(&self) {
        if self.candidate.replace(false) {
            remove_candidate(self);
        }
    }
}

/// What happens when a node is freed.
impl Drop for Header {
    #[inline]
    fn drop(&mut self) {
        self.leave();
    }
}

/// An object, a shared binding or an instance of a class that is a Rust struct.
#[derive(Clone)]
enum Node {
    Object(Object),
    Binding(Binding),
    Instance(Rc<dyn Cyclic>),
}

/// A node without counting a reference to it, for one that is known to be there still.
struct Uncounted {
    node: ManuallyDrop<Node>,
    header: NonNull<Header>,
}

impl From<Reference<'_>> for Node {
    fn from(reference: Reference<'_>) -> Self {
        match reference {
            Reference::Object(object) => Self::Object(object.clone()),
            Reference::Binding(binding) => Self::Binding(binding.clone()),
            Reference::Instance(instance, _) => Self::Instance(instance.share()),
        }
    }
}

impl Uncounted {
    /// The node and how many references to it are counted.
    #[inline]
    fn of(reference: Reference<'_>) -> (Self, usize) {
        // SAFETY: nothing drops the copies, so the counts stay right.
        let (node, count) = match reference {
            Reference::Object(object) => (
                Node::Object(unsafe { std::ptr::read(object) }),
                object.strong_count(),
            ),
            Reference::Binding(binding) => (
                Node::Binding(unsafe { std::ptr::read(binding) }),
                binding.strong_count(),
            ),
            Reference::Instance(instance, _) => {
                let (instance, count) = instance.uncounted();
                (Node::Instance(ManuallyDrop::into_inner(instance)), count)
            }
        };
        let node = Self {
            node: ManuallyDrop::new(node),
            header: NonNull::from(reference.header()),
        };
        (node, count)
    }

    #[inline]
    fn header(&self) -> &Header {
        // SAFETY: the node is there still, and its header is in it.
        unsafe { self.header.as_ref() }
    }

    #[inline]
    fn copy(&self) -> Self {
        Self {
            // SAFETY: as in `of`.
            node: unsafe { std::ptr::read(&raw const self.node) },
            header: self.header,
        }
    }
}

impl<'a> Reference<'a> {
    #[inline]
    pub(crate) fn header(self) -> &'a Header {
        match self {
            Self::Object(object) => object.header(),
            Self::Binding(binding) => binding.header(),
            Self::Instance(_, header) => header,
        }
    }

    /// Whether this is the only reference to the node.
    #[inline]
    fn is_only(self) -> bool {
        match self {
            Self::Object(object) => object.strong_count() == 1,
            Self::Binding(binding) => binding.strong_count() == 1,
            Self::Instance(instance, _) => instance.is_only(),
        }
    }

    fn trace_contents(self, tracer: &mut Tracer<'_>) {
        match self {
            Self::Object(object) => object.trace_contents(tracer),
            Self::Binding(binding) => binding.trace_contents(tracer),
            Self::Instance(instance, _) => instance.trace_contents(tracer),
        }
    }
}

impl Node {
    #[inline]
    fn strong_count(&self) -> usize {
        match self {
            Self::Object(object) => object.strong_count(),
            Self::Binding(binding) => binding.strong_count(),
            Self::Instance(instance) => Rc::strong_count(instance),
        }
    }

    #[inline]
    fn reference(&self) -> Reference<'_> {
        match self {
            Self::Object(object) => Reference::Object(object),
            Self::Binding(binding) => Reference::Binding(binding),
            Self::Instance(instance) => Reference::instance(instance),
        }
    }

    fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::Object(object) => object.trace_contents(tracer),
            Self::Binding(binding) => binding.trace_contents(tracer),
            Self::Instance(instance) => instance::trace_contents(&**instance, tracer),
        }
    }
}

impl Deref for Uncounted {
    type Target = Node;

    #[inline]
    fn deref(&self) -> &Node {
        &self.node
    }
}

struct Heap {
    /// The candidates that haven't been through a collection. A node leaves the lists when it is
    /// freed, before its memory is.
    young: RefCell<Vec<Uncounted>>,
    /// Those that have.
    old: RefCell<Vec<Uncounted>>,
    /// Room for the nodes that a collection looks at, empty between two.
    members: RefCell<Vec<Uncounted>>,
    young_limit: Cell<usize>,
    most_young_limit: Cell<usize>,
    /// How many candidates make the next collection a full one.
    full_limit: Cell<usize>,
    /// How many nodes collections still look at before one is full in any case. Otherwise garbage
    /// that survived one would stay where nothing else does.
    until_full: Cell<usize>,
}

impl Heap {
    /// Sets when the next collection starts, after one that found so many of `all` that were new
    /// in use.
    fn adapt(&self, live: usize, all: usize) {
        let limit = self.young_limit.get();
        let most = self.most_young_limit.get();
        if live > all / 4 {
            self.young_limit.set((limit * 2).min(most));
        } else if live < all / 16 {
            self.young_limit.set((limit / 2).max(YOUNG_LIMIT.min(most)));
        }
    }
}

thread_local! {
    /// Stack addresses below this are deep. 0 where the stack's start isn't known.
    static DEEP_BELOW: Cell<usize> = const { Cell::new(0) };
    /// The same for those where calls have no room, or where all calls have to look at more.
    static FULL_BELOW: Cell<usize> = const { Cell::new(0) };
    /// Where calls really have no room.
    static NO_ROOM_BELOW: Cell<usize> = const { Cell::new(0) };
    /// What is left to free, while something frees it.
    static FREEING: RefCell<Option<Vec<Freed>>> = const { RefCell::new(None) };
    static BIRTHS: Cell<u64> = const { Cell::new(0) };
    static IMMORTAL: Cell<bool> = const { Cell::new(false) };
    static HEAP: Heap = const {
        Heap {
            young: RefCell::new(Vec::new()),
            old: RefCell::new(Vec::new()),
            members: RefCell::new(Vec::new()),
            young_limit: Cell::new(YOUNG_LIMIT),
            most_young_limit: Cell::new(MOST_YOUNG_LIMIT),
            full_limit: Cell::new(YOUNG_LIMIT * 2),
            until_full: Cell::new(LEAST_UNTIL_FULL),
        }
    };
}

#[inline]
fn next_birth() -> u64 {
    let birth = BIRTHS.get();
    if birth > 0 {
        BIRTHS.set(birth + BETWEEN_BIRTHS);
    }
    birth
}

/// Whether the realm is set up.
#[inline]
pub(crate) fn is_started() -> bool {
    BIRTHS.get() > 0
}

/// Whether objects created right now live for the rest of the program and skip refcount writes.
#[inline]
pub(crate) fn is_immortal() -> bool {
    IMMORTAL.get()
}

/// Starts numbering nodes, once the realm is set up. What was created before is never freed.
pub(crate) fn start() {
    BIRTHS.set(BETWEEN_BIRTHS);
    if let Some(limit) = std::env::var(LIMIT_VARIABLE)
        .ok()
        .and_then(|limit| limit.parse().ok())
    {
        set_limit(limit);
    }
}

/// Creates nodes that are never freed, as those of a realm are.
pub(crate) fn outside<T>(create: impl FnOnce() -> T) -> T {
    struct Restore {
        births: u64,
        immortal: bool,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            BIRTHS.set(self.births);
            IMMORTAL.set(self.immortal);
        }
    }
    let _restore = Restore {
        births: BIRTHS.replace(0),
        immortal: IMMORTAL.replace(!crate::lasting::is_remembering()),
    };
    create()
}

fn set_limit(limit: usize) {
    HEAP.with(|heap| {
        heap.young_limit.set(limit);
        heap.most_young_limit.set(limit);
        heap.full_limit.set(limit * 2);
    });
}

/// Notes that a node may be part of a cycle, now that it refers to a newer one. This can
/// collect, so nothing the runtime needs again may be borrowed mutably.
#[inline]
pub(crate) fn add_candidate(node: Reference<'_>) {
    if !node.header().is_settled() {
        add_new_candidate(node);
    }
}

fn add_new_candidate(node: Reference<'_>) {
    let is_due = HEAP.with(|heap| {
        let header = node.header();
        header.candidate.set(true);
        let is_old = header.old.get();
        let mut list = if is_old { &heap.old } else { &heap.young }.borrow_mut();
        list.push(Uncounted::of(node).0);
        header.place.set(place(list.len()));
        !is_old && list.len() >= heap.young_limit.get()
    });
    if is_due {
        let full = HEAP.with(|heap| {
            heap.until_full.get() == 0
                || heap.young.borrow().len() + heap.old.borrow().len() >= heap.full_limit.get()
        });
        collect(full);
    }
}

fn remove_candidate(header: &Header) {
    // When the thread ends, the list may be gone already.
    let _ = HEAP.try_with(|heap| {
        let mut list = if header.old.get() {
            &heap.old
        } else {
            &heap.young
        }
        .borrow_mut();
        let place = header.place.get();
        list.swap_remove(place as usize - 1);
        if let Some(moved) = list.get(place as usize - 1) {
            moved.header().place.set(place);
        }
    });
}

fn place(count: usize) -> u32 {
    u32::try_from(count).expect("memory runs out before there are as many nodes")
}

#[inline]
fn stack_address() -> usize {
    let here = 0u8;
    (&raw const here).addr()
}

/// Notes where the stack starts. For the start of a program.
pub(crate) fn set_stack_start() {
    let start = stack_address();
    DEEP_BELOW.set(start.saturating_sub(DEEP));
    FULL_BELOW.set(start.saturating_sub(FULL));
    NO_ROOM_BELOW.set(start.saturating_sub(FULL));
}

/// Makes [`is_stack_full`] say so to every call, which then looks at [`has_no_room`], or stops
/// that.
pub(crate) fn check_calls(all: bool) {
    FULL_BELOW.set(if all { usize::MAX } else { NO_ROOM_BELOW.get() });
}

/// Whether objects have to be freed with [`free_later`].
#[inline]
pub(crate) fn is_stack_deep() -> bool {
    stack_address() < DEEP_BELOW.get()
}

/// Whether calls may have used the stack that they can: [`has_no_room`] knows.
#[inline]
pub(crate) fn is_stack_full() -> bool {
    stack_address() < FULL_BELOW.get()
}

/// Whether calls have used the stack that they can.
#[cold]
pub(crate) fn has_no_room() -> bool {
    stack_address() < NO_ROOM_BELOW.get()
}

/// What [`free_later`] frees.
pub(crate) enum Freed {
    /// What an object referred to.
    Contents(#[expect(dead_code, reason = "it is only dropped")] Contents),
    /// A reference to an instance.
    Instance(#[expect(dead_code, reason = "it is only dropped")] Rc<dyn Any>),
}

/// Frees what an object or instance referred to: here, or where this is already happening further up the
/// stack.
#[cold]
pub(crate) fn free_later(contents: Freed) {
    let mut next = FREEING.with_borrow_mut(|freeing| {
        if let Some(rest) = freeing {
            rest.push(contents);
            return None;
        }
        *freeing = Some(Vec::new());
        Some(contents)
    });
    while let Some(contents) = next {
        drop(contents);
        next = FREEING.with_borrow_mut(|freeing| {
            let next = freeing.as_mut().and_then(Vec::pop);
            if next.is_none() {
                *freeing = None;
            }
            next
        });
    }
}

/// The nodes that a collection looks at. Nothing is freed until all that is live is known, so
/// nothing needs counting till then.
///
/// A node with a single reference, from one that is looked at, is in use exactly if that one is.
/// It isn't made a member, but looked through where the reference is found.
pub(crate) struct Members {
    all: Vec<Uncounted>,
    full: bool,
    /// Whether the node that is looked at refers to any that the collection looks at.
    leads_on: bool,
    /// In how many nodes that aren't members the one is that is looked at.
    depth: usize,
    /// How many nodes that aren't members haven't been through a collection.
    nested: usize,
}

impl Members {
    #[inline]
    fn push(&mut self, node: Uncounted, unexplained: usize) {
        let unexplained = if unexplained < MOST_REFERENCES {
            place(unexplained)
        } else {
            LIVE
        };
        node.header().place.set(unexplained + 1);
        self.all.push(node);
    }

    /// Makes a node a member that one of the others refers to.
    #[inline]
    pub(crate) fn add(&mut self, reference: Reference<'_>) {
        if self.depth < MOST_NESTED && reference.is_only() {
            self.nest(reference.header(), |tracer| {
                reference.trace_contents(tracer);
            });
            return;
        }
        let (node, count) = Uncounted::of(reference);
        self.push(node, count - 1);
    }

    /// The same for an instance, apart from what goes through one's fields so that this stays short.
    #[inline(never)]
    pub(crate) fn add_instance(&mut self, instance: &impl Counted) {
        if self.depth < MOST_NESTED && instance.is_only() {
            self.nest(instance.header(), |tracer| instance.trace_contents(tracer));
            return;
        }
        let (node, count) = Uncounted::of(Reference::instance(instance));
        self.push(node, count - 1);
    }

    /// Looks through a node that only the one being looked at refers to.
    #[inline]
    fn nest(&mut self, header: &Header, trace: impl FnOnce(&mut Tracer<'_>)) {
        self.nested += usize::from(!header.old.get());
        self.depth += 1;
        trace(&mut Tracer::Count(self));
        self.depth -= 1;
    }

    /// Accounts for one reference to the node with this header, and calls `add` if it isn't a member
    /// yet.
    #[inline]
    pub(crate) fn explain(&mut self, header: &Header, add: impl FnOnce(&mut Self)) {
        if header.is_outside(self.full) {
            return;
        }
        self.leads_on = true;
        let known = header.place.get();
        if known == 0 {
            add(self);
        } else if known & LIVE == 0 {
            debug_assert!(known & !LEADS_ON > 1, "each reference is reported once");
            header.place.set(known - 1);
        }
    }
}

/// Frees every cycle that nothing refers to any more. This happens without asking, too.
pub fn collect_garbage() {
    collect(true);
}

/// Frees the cycles among the young candidates, or among all if `full`.
pub(crate) fn collect(full: bool) {
    let candidates = HEAP.with(|heap| {
        let mut candidates = heap.young.take();
        if full {
            candidates.append(&mut heap.old.borrow_mut());
        }
        candidates
    });
    let mut members = Members {
        all: HEAP.with(|heap| heap.members.take()),
        full,
        leads_on: false,
        depth: 0,
        nested: 0,
    };
    for candidate in candidates {
        let count = candidate.strong_count();
        if count == 0 {
            // It is being freed.
            candidate.header().place.set(0);
            candidate.header().candidate.set(false);
            continue;
        }
        members.push(candidate, count);
    }

    let mut next = 0;
    while next < members.all.len() {
        let node = members.all[next].copy();
        members.leads_on = false;
        node.trace_contents(&mut Tracer::Count(&mut members));
        if members.leads_on {
            let known = &node.header().place;
            known.set(known.get() | LEADS_ON);
        }
        next += 1;
    }
    let nested = members.nested;
    let mut members = members.all;

    // Those that are live and lead on.
    let mut reached: Vec<Uncounted> = Vec::new();
    for member in &members {
        let known = member.header().place.get();
        if known & !LEADS_ON > 1 {
            member.header().place.set(known | LIVE);
            if known & LEADS_ON != 0 {
                reached.push(member.copy());
            }
        }
    }
    let mut live_nested = Nested::default();
    while let Some(node) = reached.pop() {
        node.trace_contents(&mut Tracer::Visit(&mut |reference| {
            reach(reference, full, &mut reached, &mut live_nested);
        }));
    }

    let garbage: Vec<Node> = HEAP.with(|heap| {
        let mut garbage = Vec::new();
        let mut old = heap.old.borrow_mut();
        let (mut young, mut young_live, mut live) = (nested, live_nested.young, live_nested.all);
        for member in &members {
            let header = member.header();
            let is_live = header.place.replace(0) & LIVE != 0;
            live += usize::from(is_live);
            if !header.old.get() {
                young += 1;
                young_live += usize::from(is_live);
            }
            if !is_live {
                // The others go once nothing refers to them any more: a cycle has a reference
                // from an older node to a newer one, which makes the older one a candidate.
                if header.candidate.replace(false) {
                    garbage.push(Node::clone(member));
                }
                continue;
            }
            header.old.set(true);
            if header.candidate.get() {
                old.push(member.copy());
                header.place.set(place(old.len()));
            }
        }
        heap.adapt(young_live, young);
        if full {
            // The next one looks at all that is live again.
            let more = old.len().max(live / 4).max(heap.young_limit.get() * 2);
            heap.full_limit.set(old.len() + more);
            heap.until_full.set((live * 8).max(LEAST_UNTIL_FULL));
        } else {
            let left = heap.until_full.get().saturating_sub(young);
            heap.until_full.set(left);
        }
        members.clear();
        if members.capacity() <= MOST_ROOM {
            heap.members.replace(members);
        }
        garbage
    });
    for node in &garbage {
        node.trace_contents(&mut Tracer::Clear);
    }
}

/// How many nodes that aren't members are in use.
#[derive(Default)]
struct Nested {
    all: usize,
    /// Those that haven't been through a collection.
    young: usize,
}

/// Notes that something in use has this reference.
fn reach(reference: Reference<'_>, full: bool, reached: &mut Vec<Uncounted>, nested: &mut Nested) {
    let header = reference.header();
    let known = header.place.get();
    if header.is_outside(full) || known & LIVE != 0 {
        return;
    }
    if known == 0 {
        // Not a member: what it refers to is found through it alone.
        nested.all += 1;
        nested.young += usize::from(!header.old.replace(true));
        reference.trace_contents(&mut Tracer::Visit(&mut |reference| {
            reach(reference, full, reached, nested);
        }));
        return;
    }
    header.place.set(known | LIVE);
    if known & LEADS_ON != 0 {
        reached.push(Uncounted::of(reference).0);
    }
}

/// Empties everything that `roots` lead to and every object in a cycle, for a thread that ends.
pub(crate) fn tear_down(roots: &[&Object]) {
    fn add(nodes: &mut Vec<Node>, seen: &mut FxHashSet<*const Header>, reference: Reference<'_>) {
        if seen.insert(reference.header()) {
            nodes.push(reference.into());
        }
    }

    let mut nodes = Vec::new();
    let mut seen = FxHashSet::default();
    for root in roots {
        add(&mut nodes, &mut seen, Reference::Object(root));
    }
    let candidates = HEAP.with(|heap| {
        let (young, old) = (heap.young.borrow(), heap.old.borrow());
        let candidates = young.iter().chain(old.iter());
        let candidates = candidates.filter(|it| it.strong_count() > 0);
        candidates.map(|it| Node::clone(it)).collect::<Vec<_>>()
    });
    for candidate in &candidates {
        add(&mut nodes, &mut seen, candidate.reference());
    }
    let mut next = 0;
    while next < nodes.len() {
        let node = nodes[next].clone();
        node.trace_contents(&mut Tracer::Visit(&mut |reference| {
            add(&mut nodes, &mut seen, reference);
        }));
        next += 1;
    }
    for node in &nodes {
        node.trace_contents(&mut Tracer::Clear);
    }
}

#[cfg(test)]
mod tests {
    use super::{DEEP, HEAP, MOST_YOUNG_LIMIT, YOUNG_LIMIT, collect, set_stack_start};
    use crate::{
        Binding, FunctionKind, Object, Value, create_array_from_list, function_create,
        realm::intrinsics,
    };

    fn candidates() -> usize {
        HEAP.with(|heap| heap.young.borrow().len() + heap.old.borrow().len())
    }

    fn set(object: &Object, key: &str, value: &Object) {
        object
            .set(&key.into(), value.into(), &object.into())
            .unwrap();
    }

    #[test]
    fn frees_a_long_ring() {
        std::thread::Builder::new()
            .stack_size(DEEP * 2)
            .spawn(|| {
                set_stack_start();
                let first = Object::new();
                let weak = first.downgrade();
                let mut last = first;
                for _ in 0..1_000_000 {
                    let next = Object::new();
                    set(&next, "next", &last);
                    last = next;
                }
                // A ring, of which only the first is a candidate.
                let ring = weak.upgrade().unwrap();
                set(&ring, "next", &last);
                drop((ring, last));
                assert_eq!(candidates(), 1);
                collect(false);
                assert!(weak.upgrade().is_none());
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn frees_a_cycle_once_nothing_else_refers_to_it() {
        let parent = Object::new();
        let child = Object::new();
        set(&parent, "child", &child);
        set(&child, "parent", &parent);
        let weak = child.downgrade();
        drop(child);
        collect(true);
        assert!(weak.upgrade().is_some(), "still in use");
        assert!(
            parent
                .get(&"child".into(), &Value::Undefined)
                .unwrap()
                .as_object()
                .is_some()
        );
        drop(parent);
        collect(false);
        assert!(weak.upgrade().is_some(), "old");
        collect(true);
        assert!(weak.upgrade().is_none());
        assert_eq!(candidates(), 0);
    }

    #[test]
    fn frees_a_function_that_captured_itself() {
        intrinsics();
        let binding = Binding::uninitialized();
        let function = function_create(FunctionKind::Method, &"f".into(), 0, [&binding], |_| {
            Ok(Value::Undefined)
        });
        binding.initialize((&function).into());
        let weak = function.downgrade();
        drop(function);
        collect(false);
        assert!(weak.upgrade().is_some(), "the binding is in use");
        drop(binding);
        collect(true);
        assert!(weak.upgrade().is_none());
    }

    /// What a cycle leads to goes with it, and what leads to the cycle doesn't keep it.
    #[test]
    fn frees_what_only_a_cycle_refers_to() {
        let kept = Object::new();
        let (first, second, leaf) = (Object::new(), Object::new(), Object::new());
        set(&first, "next", &second);
        set(&second, "next", &first);
        set(&second, "leaf", &leaf);
        set(&second, "kept", &kept);
        let weak = [first.downgrade(), second.downgrade(), leaf.downgrade()];
        drop((first, second, leaf));
        collect(false);
        assert!(weak.iter().all(|weak| weak.upgrade().is_none()));
        assert_eq!(kept.strong_count(), 1);
    }

    /// Garbage doesn't pile up, and where most stays, collections get rarer.
    #[test]
    fn collections_follow_what_stays() {
        fn pair() -> Object {
            let (first, second) = (Object::new(), Object::new());
            set(&first, "next", &second);
            set(&second, "next", &first);
            first
        }
        let limit = || HEAP.with(|heap| heap.young_limit.get());

        for _ in 0..MOST_YOUNG_LIMIT {
            pair();
            assert!(candidates() <= YOUNG_LIMIT * 2);
        }
        assert_eq!(limit(), YOUNG_LIMIT);
        let kept: Vec<_> = (0..MOST_YOUNG_LIMIT * 4).map(|_| pair()).collect();
        assert_eq!(limit(), MOST_YOUNG_LIMIT);
        drop(kept);
        for _ in 0..MOST_YOUNG_LIMIT * 40 {
            pair();
        }
        assert_eq!(limit(), YOUNG_LIMIT);
        assert!(candidates() <= YOUNG_LIMIT * 2, "what was kept is freed");
    }

    /// Building objects from what is there already must not make work for the collector.
    #[test]
    fn new_objects_in_older_ones_make_no_candidates_until_they_lead_back() {
        let outer = Object::new();
        let (list, options) = (create_array_from_list([]), Object::new());
        set(&outer, "list", &list);
        set(&outer, "options", &options);
        set(&options, "list", &list);
        assert_eq!(candidates(), 0);
        set(&list, "outer", &outer);
        assert_eq!(candidates(), 1);
        let weak = [outer.downgrade(), list.downgrade(), options.downgrade()];
        drop((list, options));
        collect(true);
        assert!(weak.iter().all(|weak| weak.upgrade().is_some()));
        drop(outer);
        collect(true);
        assert!(weak.iter().all(|weak| weak.upgrade().is_none()));

        // What refers to something newer keeps its age, and so does what is around it.
        let (outer, inner, newest) = (Object::new(), Object::new(), Object::new());
        set(&newest, "outer", &outer);
        inner.literal_property("newest".into(), (&newest).into());
        set(&outer, "inner", &inner);
        let weak = outer.downgrade();
        drop((outer, inner, newest));
        collect(true);
        assert!(weak.upgrade().is_none());
    }

    /// Random objects that refer to each other, compared with a search from what is in use. Most have
    /// one reference, so chains of those are often longer than [`MOST_NESTED`].
    #[test]
    fn frees_exactly_what_nothing_in_use_leads_to() {
        let mut state = 7_u32;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as usize % below
        };
        for round in 0..200 {
            let count = 2 + random(80);
            let mut roots: Vec<_> = (0..count).map(|_| Some(Object::new())).collect();
            let all: Vec<_> = roots.iter().flatten().map(Object::downgrade).collect();
            let mut edges = Vec::new();
            for step in 0..count * 3 {
                let (from, to) = match random(3) {
                    0 => (random(count), random(count)),
                    _ => (step % count, (step + 1) % count),
                };
                if let (Some(holder), Some(held)) = (all[from].upgrade(), all[to].upgrade())
                    && random(4) > 0
                {
                    let key = format!("k{}", random(2));
                    set(&holder, &key, &held);
                    edges.retain(|(it, name, _)| (*it, name) != (from, &key));
                    edges.push((from, key, to));
                }
                if random(3) == 0 {
                    roots[random(count)] = None;
                }
                let full = random(8) == 0;
                if full || random(8) == 0 {
                    collect(full);
                }
                let mut used: Vec<_> = roots.iter().map(Option::is_some).collect();
                let mut open: Vec<_> = (0..count).filter(|it| used[*it]).collect();
                while let Some(next) = open.pop() {
                    for (_, _, to) in edges.iter().filter(|(from, ..)| *from == next) {
                        if !std::mem::replace(&mut used[*to], true) {
                            open.push(*to);
                        }
                    }
                }
                for (it, used) in all.iter().zip(used) {
                    let is_there = it.upgrade().is_some();
                    assert!(is_there || !used, "round {round}: freed while in use");
                    assert!(used || !full || !is_there, "round {round}: not freed");
                }
            }
            drop(roots);
            collect(true);
            assert!(all.iter().all(|it| it.upgrade().is_none()));
        }
        assert_eq!(candidates(), 0);
    }

    #[test]
    fn new_objects_that_refer_to_themselves_are_freed() {
        let object = Object::new();
        set(&object, "itself", &object);
        let weak = object.downgrade();
        drop(object);
        collect(true);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn objects_that_refer_to_older_ones_are_not_candidates() {
        let leaf = Object::new();
        let node = Object::new();
        set(&node, "leaf", &leaf);
        assert_eq!(candidates(), 0);
        let literal = Object::new();
        literal.literal_property("inner".into(), Object::new().into());
        let list = create_array_from_list([(&literal).into(), (&node).into()]);
        let wrapper = Object::new();
        set(&wrapper, "list", &list);
        assert_eq!(candidates(), 0);
        set(&leaf, "node", &node);
        assert_eq!(candidates(), 1);
    }
}

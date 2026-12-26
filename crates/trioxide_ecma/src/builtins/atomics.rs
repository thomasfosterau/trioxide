//! `Atomics` (ECMA-262 §25.4).
//!
//! Only one thread can have an `ArrayBuffer`, so every access of those is atomic as it is.

use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::Thread,
    time::Duration,
};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Call, Completion, Object, Value,
    builtins::{
        Slots,
        shared_memory::SharedBlock,
        typed_array::{self, Element, TypedArray},
    },
    clock::Instant,
    error, host, index_or, promise,
    realm::Intrinsics,
    thread::{self, Inbox, inbox, lock},
    to_bigint, to_int32, to_integer_or_infinity, to_number,
    value::length_to_number,
};

/// A Waiter Record.
struct Waiter {
    /// `[[Block]]`, which stays where it is while something waits.
    block: Arc<SharedBlock>,
    /// `[[ByteIndexInBuffer]]`.
    position: usize,
    thread: Thread,
    kind: WaiterKind,
}

enum WaiterKind {
    /// Of `Atomics.wait`: whether it was woken.
    Blocked(Arc<AtomicBool>),
    /// Of `Atomics.waitAsync`: where to say so, and which of the thread's [`PROMISES`] it has.
    Async(Arc<Inbox>, u64),
}

/// The waiter lists of all threads, in the order they started to wait.
static WAITERS: Mutex<Vec<Waiter>> = Mutex::new(Vec::new());

thread_local! {
    /// The promises of this thread's asynchronous waiters.
    static PROMISES: RefCell<FxHashMap<u64, Object>> = RefCell::default();
    static NEXT_PROMISE: Cell<u64> = const { Cell::new(0) };
}

/// Forgets what this thread waits for, as it ends.
pub(crate) fn forget_waiters() {
    let thread = std::thread::current().id();
    lock(&WAITERS).retain(|waiter| waiter.thread.id() != thread);
}

/// An element of a typed array: the result of `ValidateAtomicAccess`.
struct Place<'v> {
    array: &'v TypedArray,
    index: usize,
}

/// How V8 names a value that isn't the right kind of array.
fn describe(value: &Value) -> String {
    let name = match value.as_object().map(Object::slots) {
        Some(Slots::Array(_)) => "Array",
        Some(Slots::TypedArray(array)) => array.element.name(),
        _ => return error::describe(value),
    };
    format!("[object {name}]")
}

/// `ValidateIntegerTypedArray` and `ValidateAtomicAccess`, on the first two arguments.
fn place<'v>(call: &'v Call<'_>, waitable: bool) -> Completion<Place<'v>> {
    let target = call.arguments.first().unwrap_or(&Value::Undefined);
    let array = match target.as_object().map(Object::slots) {
        Some(Slots::TypedArray(array)) if waitable => {
            matches!(array.element, Element::Int32 | Element::BigInt64).then_some(array)
        }
        Some(Slots::TypedArray(array)) => (!matches!(
            array.element,
            Element::Uint8Clamped | Element::Float16 | Element::Float32 | Element::Float64
        ))
        .then_some(array),
        _ => None,
    };
    let array = array.ok_or_else(|| {
        error::type_error(&format!(
            "{} is not an {} typed array.",
            describe(target),
            if waitable {
                "int32 or BigInt64"
            } else {
                "integer"
            }
        ))
    })?;
    let length = checked_length(array)?;
    let index = index_or(call.borrowed(1), outside_error)?;
    if index >= length {
        return Err(outside_error());
    }
    Ok(Place { array, index })
}

fn outside_error() -> crate::Throw {
    error::range_error("Invalid atomic access index")
}

fn checked_length(array: &TypedArray) -> Completion<usize> {
    array.length().ok_or_else(detached)
}

fn detached() -> crate::Throw {
    error::type_error("Cannot perform an atomic operation on a detached ArrayBuffer")
}

impl Place<'_> {
    /// The value to store, as the element's type of number.
    fn operand(&self, value: &Value) -> Completion {
        Ok(if self.array.element.is_bigint() {
            to_bigint(value)?.into()
        } else {
            to_integer_or_infinity(value)?.into()
        })
    }

    /// `RevalidateAtomicAccess`: converting an operand may have detached or shrunk the buffer.
    fn revalidate(&self) -> Completion<()> {
        if self.index < checked_length(self.array)? {
            return Ok(());
        }
        Err(outside_error())
    }

    /// The element.
    fn load(&self) -> Completion {
        self.revalidate()?;
        let Some((block, position)) = self.array.shared(self.index) else {
            return Ok(self.array.get(self.index).unwrap_or_default());
        };
        let element = self.array.element;
        let bytes = block.load(position, element.size(), Ordering::SeqCst);
        Ok(element.read(&bytes[..element.size()]))
    }

    /// `AtomicReadModifyWrite`, on the elements' bits.
    fn modify(&self, operand: &Value, modify: impl Fn(u64, u64) -> u64) -> Completion {
        let operand = self.bits(operand)?;
        self.update(|old| Some(modify(old, operand)))
    }

    /// Replaces the element, unless `update` returns `None`, and returns what it was.
    fn update(&self, update: impl Fn(u64) -> Option<u64>) -> Completion {
        self.revalidate()?;
        let element = self.array.element;
        if let Some((block, position)) = self.array.shared(self.index) {
            let old = block.modify(position, element.size(), |old| {
                Some(update(u64::from_le_bytes(old))?.to_le_bytes())
            });
            return Ok(element.read(&old[..element.size()]));
        }
        let old = self.array.get(self.index).unwrap_or_default();
        if let Some(new) = update(self.bits(&old)?) {
            self.array.set_bytes(self.index, new.to_le_bytes());
        }
        Ok(old)
    }

    fn bits(&self, value: &Value) -> Completion<u64> {
        self.array.element.to_bytes(value).map(u64::from_le_bytes)
    }
}

/// [`place`] of an element that will be written to.
fn writable_place<'v>(call: &'v Call<'_>) -> Completion<Place<'v>> {
    typed_array::check_writable(call.borrowed(0), || "an atomic operation".to_owned())?;
    place(call, false)
}

fn read_modify_write(call: &Call<'_>, modify: fn(u64, u64) -> u64) -> Completion {
    let place = writable_place(call)?;
    let operand = place.operand(call.borrowed(2))?;
    place.modify(&operand, modify)
}

/// What `DoWait` waits for.
struct Wait<'v> {
    block: &'v Arc<SharedBlock>,
    position: usize,
    size: usize,
    /// The element's bytes, for as long as it waits.
    expected: [u8; 8],
    /// How many milliseconds at most.
    timeout: Option<f64>,
}

impl<'v> Wait<'v> {
    /// The first steps of `DoWait`, which check the arguments.
    fn new(call: &'v Call<'_>) -> Completion<Self> {
        let unshared = || {
            error::type_error(&format!(
                "{} is not a shared typed array.",
                describe(call.borrowed(0))
            ))
        };
        // Before the index is converted, which code can see.
        if let Some(Slots::TypedArray(array)) = call.borrowed(0).as_object().map(Object::slots)
            && matches!(array.element, Element::Int32 | Element::BigInt64)
            && array.shared(0).is_none()
        {
            return Err(unshared());
        }
        let place = place(call, true)?;
        let (block, position) = place.array.shared(place.index).ok_or_else(unshared)?;
        let expected: Value = if place.array.element.is_bigint() {
            to_bigint(call.borrowed(2))?.into()
        } else {
            to_int32(call.borrowed(2))?.into()
        };
        let timeout = to_number(call.borrowed(3))?;
        Ok(Self {
            block,
            position,
            size: place.array.element.size(),
            expected: place.array.element.to_bytes(&expected)?,
            timeout: (timeout < f64::INFINITY).then(|| timeout.max(0.0)),
        })
    }

    /// Adds a waiter, unless the element is another by now or there is no time to wait. Whoever
    /// changes it and then wakes the waiters finds this one.
    fn start(&self, kind: impl FnOnce() -> WaiterKind) -> Option<&'static str> {
        let mut waiters = lock(&WAITERS);
        let now = self.block.load(self.position, self.size, Ordering::SeqCst);
        if now != self.expected {
            return Some("not-equal");
        }
        if self.timeout == Some(0.0) {
            return Some("timed-out");
        }
        waiters.push(Waiter {
            block: self.block.clone(),
            position: self.position,
            thread: std::thread::current(),
            kind: kind(),
        });
        None
    }
}

fn wait(call: &Call<'_>) -> Completion {
    let wait = Wait::new(call)?;
    let is_woken = Arc::new(AtomicBool::new(false));
    if let Some(result) = wait.start(|| WaiterKind::Blocked(is_woken.clone())) {
        return Ok(result.into());
    }
    host::flush();
    let end = wait.timeout.and_then(|timeout| {
        Instant::now().checked_add(Duration::try_from_secs_f64(timeout / 1000.0).ok()?)
    });
    while !is_woken.load(Ordering::SeqCst) {
        if thread::is_stopping() {
            host::exit(1);
        }
        let Some(end) = end else {
            std::thread::park();
            continue;
        };
        let left = end.saturating_duration_since(Instant::now());
        if !left.is_zero() {
            std::thread::park_timeout(left);
            continue;
        }
        let is_it = |waiter: &mut Waiter| matches!(&waiter.kind, WaiterKind::Blocked(own) if Arc::ptr_eq(own, &is_woken));
        // Something may have woken it since.
        if lock(&WAITERS).extract_if(.., is_it).count() > 0 {
            return Ok("timed-out".into());
        }
    }
    Ok("ok".into())
}

fn wait_async(call: &Call<'_>) -> Completion {
    let wait = Wait::new(call)?;
    let id = NEXT_PROMISE.replace(NEXT_PROMISE.get() + 1);
    let (is_async, value) = if let Some(result) = wait.start(|| WaiterKind::Async(inbox(), id)) {
        (false, result.into())
    } else {
        let promise = promise::new_promise();
        PROMISES.with_borrow_mut(|promises| promises.insert(id, promise.clone()));
        if let Some(timeout) = wait.timeout {
            let thread = std::thread::current().id();
            host::set_background_timer(timeout, move || {
                let is_it = |waiter: &mut Waiter| {
                    waiter.thread.id() == thread
                        && matches!(waiter.kind, WaiterKind::Async(_, own) if own == id)
                };
                if lock(&WAITERS).extract_if(.., is_it).count() > 0 {
                    settle(id, "timed-out");
                }
            });
        }
        (true, promise.into())
    };
    let result = Object::new();
    result.define("async", is_async.into(), Attributes::ALL);
    result.define("value", value, Attributes::ALL);
    Ok(result.into())
}

/// Resolves the promise of an asynchronous waiter of this thread.
fn settle(id: u64, result: &str) {
    if let Some(promise) = PROMISES.with_borrow_mut(|promises| promises.remove(&id)) {
        promise::resolve_promise(&promise, result.into());
    }
}

fn notify(call: &Call<'_>) -> Completion {
    let place = place(call, true)?;
    let count = match call.argument(2) {
        Value::Undefined => f64::INFINITY,
        count => to_integer_or_infinity(&count)?.max(0.0),
    };
    let Some((block, position)) = place.array.shared(place.index) else {
        return Ok(0.0.into());
    };
    let mut left = count;
    let is_woken = |waiter: &mut Waiter| {
        let is_woken =
            left >= 1.0 && waiter.position == position && Arc::ptr_eq(&waiter.block, block);
        if is_woken {
            left -= 1.0;
        }
        is_woken
    };
    let woken: Vec<Waiter> = lock(&WAITERS).extract_if(.., is_woken).collect();
    let count = woken.len();
    for Waiter { thread, kind, .. } in woken {
        match kind {
            WaiterKind::Blocked(is_woken) => {
                is_woken.store(true, Ordering::SeqCst);
                thread.unpark();
            }
            WaiterKind::Async(_, id) if thread.id() == std::thread::current().id() => {
                host::queue_task(move || settle(id, "ok"));
            }
            WaiterKind::Async(inbox, id) => inbox.post(move || {
                settle(id, "ok");
                Ok(Value::Undefined)
            }),
        }
    }
    Ok(length_to_number(count).into())
}

pub(super) fn set_up(realm: &Intrinsics) {
    let object = Object::create(Some(realm.object_prototype.clone()));
    object.methods(&[
        ("load", 2, |call| place(call, false)?.load()),
        ("store", 3, |call| {
            let place = writable_place(call)?;
            let value = place.operand(call.borrowed(2))?;
            place.modify(&value, |_, new| new)?;
            Ok(value)
        }),
        ("add", 3, |call| read_modify_write(call, u64::wrapping_add)),
        ("sub", 3, |call| read_modify_write(call, u64::wrapping_sub)),
        ("and", 3, |call| read_modify_write(call, |old, by| old & by)),
        ("or", 3, |call| read_modify_write(call, |old, by| old | by)),
        ("xor", 3, |call| read_modify_write(call, |old, by| old ^ by)),
        ("exchange", 3, |call| read_modify_write(call, |_, new| new)),
        ("compareExchange", 4, |call| {
            let place = writable_place(call)?;
            let expected = place.operand(call.borrowed(2))?;
            let replacement = place.operand(call.borrowed(3))?;
            let (expected, replacement) = (place.bits(&expected)?, place.bits(&replacement)?);
            place.update(|old| (old == expected).then_some(replacement))
        }),
        ("isLockFree", 1, |call| {
            let size = to_integer_or_infinity(call.borrowed(0))?;
            Ok([1.0, 2.0, 4.0, 8.0].contains(&size).into())
        }),
        ("pause", 0, |call| {
            match call.argument(0) {
                Value::Undefined => {}
                Value::Number(times) if times.get().fract() == 0.0 => {}
                _ => return Err(error::type_error("Atomics.pause needs an integer")),
            }
            std::hint::spin_loop();
            Ok(Value::Undefined)
        }),
        ("wait", 4, wait),
        ("waitAsync", 4, wait_async),
        ("notify", 3, notify),
    ]);
    object.to_string_tag("Atomics");
    realm.define_global("Atomics", object.into());
}

//! `Atomics` (ECMA-262 §25.4).
//!
//! A compiled program is one agent, so every access is atomic as it is, and nothing can wake
//! `Atomics.wait` before its timeout. `Atomics.waitAsync` waits for the program's own
//! `Atomics.notify`.

use std::{cell::RefCell, time::Duration};

use crate::{
    Attributes, BigInt, Call, Completion, Object, Value,
    builtins::{
        Slots,
        typed_array::{Element, TypedArray},
    },
    error, host, promise,
    realm::Intrinsics,
    to_bigint, to_index, to_int32, to_integer_or_infinity, to_number,
    value::length_to_number,
};

/// A `Waiter Record` of `Atomics.waitAsync`.
struct Waiter {
    buffer: Object,
    /// `[[ByteIndexInBuffer]]`.
    position: usize,
    promise: Object,
}

thread_local!(static WAITERS: RefCell<Vec<Waiter>> = const { RefCell::new(Vec::new()) });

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
    let outside = || error::range_error("Invalid atomic access index");
    let index = to_index(&call.argument(1)).map_err(|_| outside())?;
    if index >= length {
        return Err(outside());
    }
    Ok(Place { array, index })
}

fn checked_length(array: &TypedArray) -> Completion<usize> {
    array.length().ok_or_else(|| {
        error::type_error("Cannot perform an atomic operation on a detached ArrayBuffer")
    })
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

    /// The element. Converting an operand may have detached or shrunk the buffer.
    fn load(&self) -> Completion {
        checked_length(self.array)?;
        Ok(self.array.get(self.index).unwrap_or_default())
    }

    /// `AtomicReadModifyWrite`, on the elements' bits.
    fn modify(&self, operand: &Value, modify: fn(u64, u64) -> u64) -> Completion {
        let old = self.load()?;
        let bits = |value: &Value| self.array.element.to_bytes(value).map(u64::from_le_bytes);
        let new = modify(bits(&old)?, bits(operand)?);
        self.array.set_bytes(self.index, new.to_le_bytes());
        Ok(old)
    }
}

fn read_modify_write(call: &Call<'_>, modify: fn(u64, u64) -> u64) -> Completion {
    let place = place(call, false)?;
    let operand = place.operand(&call.argument(2))?;
    place.modify(&operand, modify)
}

/// What `DoWait` does before it waits.
enum Wait {
    Done(&'static str),
    /// For so many milliseconds, or for ever.
    For(Option<f64>),
}

/// `DoWait` up to where it waits, with the place to wait at.
fn prepare_wait<'v>(call: &'v Call<'_>) -> Completion<(Place<'v>, Wait)> {
    let place = place(call, true)?;
    if !place.array.is_shared() {
        return Err(error::type_error(&format!(
            "{} is not a shared typed array.",
            describe(&call.argument(0))
        )));
    }
    let expected: Value = if place.array.element.is_bigint() {
        let low = crate::bigint_low_bits(&to_bigint(&call.argument(2))?);
        BigInt::from(low.cast_signed()).into()
    } else {
        to_int32(&call.argument(2))?.into()
    };
    let timeout = to_number(&call.argument(3))?;
    let wait = if !crate::is_strictly_equal(&place.load()?, &expected) {
        Wait::Done("not-equal")
    } else if timeout.is_nan() || timeout == f64::INFINITY {
        Wait::For(None)
    } else if timeout <= 0.0 {
        Wait::Done("timed-out")
    } else {
        Wait::For(Some(timeout))
    };
    Ok((place, wait))
}

fn wait(call: &Call<'_>) -> Completion {
    match prepare_wait(call)?.1 {
        Wait::Done(result) => Ok(result.into()),
        Wait::For(Some(timeout)) => {
            host::flush();
            let duration = Duration::try_from_secs_f64(timeout / 1000.0).unwrap_or(Duration::MAX);
            std::thread::sleep(duration);
            Ok("timed-out".into())
        }
        // No other agent could wake this one.
        Wait::For(None) => {
            host::flush();
            loop {
                std::thread::park();
            }
        }
    }
}

fn wait_async(call: &Call<'_>) -> Completion {
    let (place, wait) = prepare_wait(call)?;
    let (is_async, value) = match wait {
        Wait::Done(result) => (false, result.into()),
        Wait::For(timeout) => {
            let promise = promise::new_promise();
            let (buffer, position) = place.array.address(place.index);
            WAITERS.with_borrow_mut(|waiters| {
                waiters.push(Waiter {
                    buffer: buffer.clone(),
                    position,
                    promise: promise.clone(),
                });
            });
            if let Some(timeout) = timeout {
                let promise = promise.clone();
                host::set_background_timer(timeout, move || {
                    let waiter = WAITERS.with_borrow_mut(|waiters| {
                        let index = waiters.iter().position(|own| own.promise == promise)?;
                        Some(waiters.remove(index))
                    });
                    if let Some(waiter) = waiter {
                        promise::resolve_promise(&waiter.promise, "timed-out".into());
                    }
                });
            }
            (true, promise.into())
        }
    };
    let result = Object::new();
    result.define("async", is_async.into(), Attributes::ALL);
    result.define("value", value, Attributes::ALL);
    Ok(result.into())
}

fn notify(call: &Call<'_>) -> Completion {
    let place = place(call, true)?;
    let count = match call.argument(2) {
        Value::Undefined => f64::INFINITY,
        count => to_integer_or_infinity(&count)?.max(0.0),
    };
    let (buffer, position) = place.array.address(place.index);
    let woken: Vec<Waiter> = WAITERS.with_borrow_mut(|waiters| {
        let mut left = count;
        waiters
            .extract_if(.., |waiter| {
                let is_woken =
                    left >= 1.0 && waiter.position == position && waiter.buffer == *buffer;
                if is_woken {
                    left -= 1.0;
                }
                is_woken
            })
            .collect()
    });
    let count = woken.len();
    for waiter in woken {
        host::queue_task(move || promise::resolve_promise(&waiter.promise, "ok".into()));
    }
    Ok(length_to_number(count).into())
}

pub(super) fn set_up(realm: &Intrinsics) {
    let object = Object::create(Some(realm.object_prototype.clone()));
    object.methods(&[
        ("load", 2, |call| place(call, false)?.load()),
        ("store", 3, |call| {
            let place = place(call, false)?;
            let value = place.operand(&call.argument(2))?;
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
            let place = place(call, false)?;
            let expected = place.operand(&call.argument(2))?;
            let replacement = place.operand(&call.argument(3))?;
            let element = place.array.element;
            let old = place.load()?;
            if element.to_bytes(&old)? == element.to_bytes(&expected)? {
                place.modify(&replacement, |_, new| new)?;
            }
            Ok(old)
        }),
        ("isLockFree", 1, |call| {
            let size = to_integer_or_infinity(&call.argument(0))?;
            Ok([1.0, 2.0, 4.0, 8.0].contains(&size).into())
        }),
        ("wait", 4, wait),
        ("waitAsync", 4, wait_async),
        ("notify", 3, notify),
    ]);
    object.to_string_tag("Atomics");
    realm.define_global("Atomics", object.into());
}

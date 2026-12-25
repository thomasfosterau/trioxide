//! `native:held`: descriptors that nothing here uses, by number: those that another process sent,
//! and those that are for one. `native:tcp` and `native:udp` make sockets of them.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

use trioxide_ecma::{self as js, Call, Completion, Value};

/// Only Unix can hand descriptors over.
#[cfg(unix)]
pub(crate) type Own = std::os::fd::OwnedFd;
#[cfg(not(unix))]
pub(crate) type Own = std::convert::Infallible;

thread_local! {
    static HELD: RefCell<HashMap<u32, Own>> = RefCell::default();
    static LAST_ID: Cell<u32> = const { Cell::new(0) };
}

#[cfg_attr(not(unix), expect(dead_code, reason = "there are none"))]
pub(crate) fn hold(own: Own) -> Value {
    let id = LAST_ID.get().wrapping_add(1).max(1);
    LAST_ID.set(id);
    HELD.with_borrow_mut(|held| held.insert(id, own));
    id.into()
}

/// The descriptor of a number, which it loses.
pub(crate) fn take(id: &Value) -> Completion<Option<Own>> {
    let id = js::to_uint32(id)?;
    Ok(HELD.with_borrow_mut(|held| held.remove(&id)))
}

/// Another descriptor for the same thing.
#[cfg(unix)]
pub(crate) fn copy(id: &Value) -> Completion<Option<Own>> {
    let id = js::to_uint32(id)?;
    Ok(HELD.with_borrow(|held| held.get(&id)?.try_clone().ok()))
}

/// `release(held)`: closes it, unless something took it.
pub fn release(call: &Call<'_>) -> Completion {
    take(&call.argument(0))?;
    Ok(Value::Undefined)
}

/// `hold_descriptor(descriptor)`: a descriptor of the program's, which gives it away, or
/// `undefined`.
pub fn hold_descriptor(call: &Call<'_>) -> Completion {
    let descriptor = js::to_int32(&call.argument(0))?;
    #[cfg(unix)]
    {
        use std::os::fd::{BorrowedFd, FromRawFd, OwnedFd};

        // SAFETY: a descriptor that isn't open makes the call fail.
        let borrowed = unsafe { BorrowedFd::borrow_raw(descriptor) };
        if descriptor > 2 && rustix::io::fcntl_getfd(borrowed).is_ok() {
            // SAFETY: it's open, and the program gave it away.
            return Ok(hold(unsafe { OwnedFd::from_raw_fd(descriptor) }));
        }
    }
    let _ = descriptor;
    Ok(Value::Undefined)
}

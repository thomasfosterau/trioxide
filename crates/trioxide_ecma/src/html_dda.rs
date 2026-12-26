//! The `[[IsHTMLDDA]]` internal slot (ECMA-262 §B.3.6), which browsers give `document.all`: an
//! object that `typeof`, `==` and conditions take for `undefined`.

use crate::Object;

#[cfg(feature = "html-dda")]
thread_local! {
    static ADDRESS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether an object has the slot.
#[cfg(not(feature = "html-dda"))]
#[inline]
pub(crate) const fn emulates_undefined(_: &Object) -> bool {
    false
}

/// Whether an object has the slot.
#[cfg(feature = "html-dda")]
pub(crate) fn emulates_undefined(object: &Object) -> bool {
    object.address() == ADDRESS.get()
}

/// Gives an object the slot. Each thread has one such object, which has to live as long.
#[cfg(feature = "html-dda")]
pub fn emulate_undefined(object: &Object) {
    std::mem::forget(object.clone());
    ADDRESS.set(object.address());
}

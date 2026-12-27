//! What Node's streams need to know of web streams, which only some programs have.

#[cfg(feature = "web_adapters")]
pub(super) use crate::web_adapters::{
    finished, is_any, is_readable, is_transform, is_writable, pump, readable_side,
};

#[cfg(not(feature = "web_adapters"))]
pub(super) use self::missing::*;

/// No value is a web stream.
#[cfg(not(feature = "web_adapters"))]
#[expect(clippy::unnecessary_wraps, reason = "as those that exist")]
mod missing {
    use trioxide_ecma::{Completion, Value};

    pub(in crate::streams) const fn is_readable(_: &Value) -> bool {
        false
    }

    pub(in crate::streams) const fn is_writable(_: &Value) -> bool {
        false
    }

    pub(in crate::streams) const fn is_transform(_: &Value) -> Completion<bool> {
        Ok(false)
    }

    pub(in crate::streams) const fn is_any(_: &Value) -> Completion<bool> {
        Ok(false)
    }

    pub(in crate::streams) fn readable_side(value: &Value) -> Completion {
        Ok(value.clone())
    }

    pub(in crate::streams) const fn finished(_: &Value, _: &Value, _: &Value) -> Completion {
        Ok(Value::Undefined)
    }

    pub(in crate::streams) fn pump(_: Value, _: &Value, _: bool, _: Value) -> Completion<()> {
        Ok(())
    }
}

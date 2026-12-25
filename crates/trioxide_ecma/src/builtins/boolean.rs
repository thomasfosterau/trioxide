//! `Boolean` (ECMA-262 §20.3).

use crate::{
    Completion, Value,
    builtins::{Slots, create_from_constructor},
    realm::{Intrinsics, intrinsics},
    to_boolean, to_string,
};

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.boolean_prototype;
    realm.constructor("Boolean", 1, prototype, |call| {
        let value = to_boolean(call.borrowed(0));
        if call.new_target.is_none() {
            return Ok(value.into());
        }
        let slots = Slots::Boolean(value);
        Ok(
            create_from_constructor(call, "Boolean", &intrinsics().boolean_prototype, slots)?
                .into(),
        )
    });
    prototype.methods(&[
        ("toString", 0, |call| {
            Ok(to_string(&this_boolean(call.this)?.into())?.into())
        }),
        ("valueOf", 0, |call| Ok(this_boolean(call.this)?.into())),
    ]);
}

fn this_boolean(this: &Value) -> Completion<bool> {
    match this {
        Value::Boolean(value) => Ok(value.get()),
        Value::Object(object) if let Slots::Boolean(value) = object.slots() => Ok(*value),
        _ => Err(super::incompatible_receiver(
            "Boolean.prototype.valueOf",
            this,
        )),
    }
}

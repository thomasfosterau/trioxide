//! The `caller` and `arguments` of sloppy functions, which say what called one and with what while
//! it runs (ECMA-262 §17.1 leaves them to implementations). As in V8 they are `null` at other times,
//! and where the caller is strict, built in, or no function at all.
//!
//! Programs that don't ask for either don't have this.

use std::cell::RefCell;

use crate::{
    Call, FunctionKind, Object, Property, Value, builtins::Slots, function::CHANGING, key,
    operations::sloppy::create_mapped_arguments_object,
};

thread_local! {
    /// The functions that run, but for those that `caller` never gives.
    static CALLS: RefCell<Vec<Option<Object>>> = const { RefCell::new(Vec::new()) };
}

/// A call, until this is dropped.
pub(crate) struct Activation {
    /// The function and what its properties were before.
    outer: Option<(Object, [Value; 2])>,
}

impl Activation {
    pub(crate) fn enter(call: &Call<'_>) -> Self {
        let function = call.function;
        let is_sloppy = matches!(function.slots(), Slots::Function(it)
            if it.kind() == Some(FunctionKind::Sloppy));
        let caller = CALLS.with_borrow_mut(|calls| {
            let caller = calls.last().cloned().flatten();
            calls.push(is_sloppy.then(|| function.clone()));
            caller
        });
        let outer = is_sloppy.then(|| {
            let arguments = create_mapped_arguments_object(function, call.arguments, &[]);
            let caller = caller.map_or(Value::Null, Value::from);
            let read = |key| function.get(key, &function.into()).unwrap_or(Value::Null);
            let outer = [read(&key!("arguments")), read(&key!("caller"))];
            set(function, [arguments.into(), caller]);
            (function.clone(), outer)
        });
        Self { outer }
    }
}

impl Drop for Activation {
    fn drop(&mut self) {
        CALLS.with_borrow_mut(Vec::pop);
        if let Some((function, outer)) = self.outer.take() {
            set(&function, outer);
        }
    }
}

/// A property that the program has deleted or defined for good stays as it is.
fn set(function: &Object, values: [Value; 2]) {
    for (key, value) in [key!("arguments"), key!("caller")].into_iter().zip(values) {
        let current = function.get_own_property(&key).ok().flatten();
        if current.is_some_and(|it| it.attributes == CHANGING) {
            function.define_on_map(&key, Property::data(value, CHANGING));
        }
    }
}

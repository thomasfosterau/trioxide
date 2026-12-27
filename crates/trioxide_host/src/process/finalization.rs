//! `process.finalization`, which calls functions with the objects that are left when the program
//! ends.

use std::cell::{Cell, RefCell};

use trioxide_ecma::{self as js, Call, Completion, Object, Value};

use crate::{
    access::{call, put},
    common::process,
    errors::invalid_type,
    optional,
};

/// An object that something is to happen with at the end.
#[derive(Clone)]
struct Reference {
    id: u32,
    /// A `WeakRef`.
    object: Value,
    call: Value,
}

/// What happens at one of the two ends of a program.
struct End {
    event: &'static str,
    references: RefCell<Vec<Reference>>,
    listener: RefCell<Value>,
}

impl End {
    const fn new(event: &'static str) -> Self {
        Self {
            event,
            references: RefCell::new(Vec::new()),
            listener: RefCell::new(Value::Undefined),
        }
    }
}

thread_local! {
    static ENDS: [End; 2] = const { [End::new("exit"), End::new("beforeExit")] };
    /// The `FinalizationRegistry` that forgets the objects that are gone.
    static REGISTRY: RefCell<Value> = const { RefCell::new(Value::Undefined) };
    static LAST_ID: Cell<u32> = const { Cell::new(0) };
    static WARNED: Cell<[bool; 3]> = const { Cell::new([false; 3]) };
}

fn call_all(at: usize) -> Completion<()> {
    let (event, mut index) = (ENDS.with(|ends| ends[at].event), 0);
    // Those that others add while they run come too.
    loop {
        let next = ENDS.with(|ends| ends[at].references.borrow().get(index).cloned());
        let Some(own) = next else {
            break;
        };
        index += 1;
        let object = call!(&own.object, "deref");
        if !object.is_undefined() {
            js::call(&own.call, &Value::Undefined, &[object, event.into()])?;
        }
    }
    ENDS.with(|ends| ends[at].references.take());
    Ok(())
}

fn keep(at: usize, is_kept: impl Fn(&Reference) -> Completion<bool>) -> Completion<()> {
    let all = ENDS.with(|ends| ends[at].references.borrow().clone());
    if all.is_empty() {
        return Ok(());
    }
    let mut kept = Vec::with_capacity(all.len());
    for own in all {
        if is_kept(&own)? {
            kept.push(own);
        }
    }
    let is_last = kept.is_empty();
    let (event, listener) = ENDS.with(|ends| {
        ends[at].references.replace(kept);
        (ends[at].event, ends[at].listener.borrow().clone())
    });
    if is_last {
        call!(&process()?, "removeListener", event, listener);
    }
    Ok(())
}

fn registry() -> Completion {
    let known = REGISTRY.with_borrow(Clone::clone);
    if !known.is_undefined() {
        return Ok(known);
    }
    let gone = js::native_method("", 1, |call| {
        let gone = js::to_uint32(call.borrowed(0))?;
        for at in 0..2 {
            keep(at, |own| Ok(own.id != gone))?;
        }
        Ok(Value::Undefined)
    });
    let class = js::host_global_at(js::site!("FinalizationRegistry"))?;
    let made = js::evaluate_new(&class, &[gone], "FinalizationRegistry")?;
    REGISTRY.set(made.clone());
    Ok(made)
}

fn add(at: usize, call: &Call<'_>) -> Completion {
    let object = call.borrowed(0);
    if object.as_object().is_none() {
        return Err(invalid_type("obj", "of type object", object));
    }
    let (event, listener, is_first) = ENDS.with(|ends| {
        let own = &ends[at];
        if own.listener.borrow().is_undefined() {
            let code: js::Code = if at == 0 {
                |_| call_all(0).map(|()| Value::Undefined)
            } else {
                |_| call_all(1).map(|()| Value::Undefined)
            };
            own.listener.replace(js::native_method(own.event, 0, code));
        }
        let is_first = own.references.borrow().is_empty();
        (own.event, own.listener.borrow().clone(), is_first)
    });
    if is_first {
        call!(&process()?, "on", event, listener);
    }
    let id = LAST_ID.get() + 1;
    LAST_ID.set(id);
    let class = js::host_global_at(js::site!("WeakRef"))?;
    let reference = Reference {
        id,
        object: js::evaluate_new(&class, std::slice::from_ref(object), "WeakRef")?,
        call: call.argument(1),
    };
    call!(&registry()?, "register", object.clone(), id, object.clone());
    ENDS.with(|ends| ends[at].references.borrow_mut().push(reference));
    Ok(Value::Undefined)
}

fn warn(at: usize) -> Completion<()> {
    let mut warned = WARNED.get();
    if std::mem::replace(&mut warned[at], true) {
        return Ok(());
    }
    WARNED.set(warned);
    let name = ["register", "registerBeforeExit", "unregister"][at];
    let message = format!(
        "process.finalization.{name} is an experimental feature and might change at any time"
    );
    call!(&process()?, "emitWarning", message, "ExperimentalWarning");
    Ok(())
}

fn unregister(call: &Call<'_>) -> Completion {
    warn(2)?;
    let object = call.borrowed(0);
    let registry = REGISTRY.with_borrow(Clone::clone);
    if !registry.is_undefined() {
        call!(&registry, "unregister", object.clone());
    }
    for at in 0..2 {
        keep(at, |own| {
            Ok(!js::is_strictly_equal(&call!(&own.object, "deref"), object))
        })?;
    }
    Ok(Value::Undefined)
}

/// The part of `process` with it.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let define = js::native_method("", 1, |call| {
            let own = Object::new();
            own.define_functions(&[
                ("register", 2, |call| {
                    warn(0)?;
                    add(0, call)
                }),
                ("registerBeforeExit", 2, |call| {
                    warn(1)?;
                    add(1, call)
                }),
                ("unregister", 1, unregister),
            ]);
            put!(call.borrowed(0), "finalization", own);
            Ok(Value::Undefined)
        });
        optional::provide_part("process/finalization".into(), define);
        Object::new()
    });
    Ok(made.into())
}

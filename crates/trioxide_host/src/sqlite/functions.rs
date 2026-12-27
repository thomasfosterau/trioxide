//! Functions of a program that SQL calls.
//!
//! Turso takes these as functions of C, and gives back a number for each, by which its code is
//! found here.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::{CString, c_void},
    rc::Rc,
    slice,
    sync::Arc,
};

use trioxide_ecma::{self as js, Completion, Throw, Value};
use turso_core::Connection;
use turso_ext::{AggCtx, Value as Datum, ValueType};

use super::{Problem, integer, is_view};

/// A function or an aggregate that a program gave to a database.
#[derive(Debug)]
pub(super) struct Defined {
    pub has_big_ints: bool,
    pub code: Code,
}

#[derive(Debug)]
pub(super) enum Code {
    Function(Value),
    Aggregate {
        start: Value,
        step: Value,
        /// `undefined` if the value at the end is the result.
        result: Value,
    },
}

thread_local! {
    static DEFINED: RefCell<HashMap<usize, Rc<Defined>>> = RefCell::default();
    static LAST: Cell<usize> = const { Cell::new(0) };
    /// What a function of the program threw in SQL, until the operation that ran it returns.
    static THROWN: Cell<Option<Throw>> = const { Cell::new(None) };
}

/// What a function of the program threw since the last call of this.
pub(super) fn thrown() -> Option<Throw> {
    THROWN.take()
}

/// Forgets a function, whose database closed.
pub(super) fn forget(id: usize) {
    // What it has can be the last that keeps other objects alive.
    let own = DEFINED.with_borrow_mut(|defined| defined.remove(&id));
    drop(own);
}

fn to_js(datum: &Datum, is_big: bool) -> Completion {
    Ok(match datum.value_type() {
        ValueType::Integer => integer(datum.to_integer().unwrap_or(0), is_big)?,
        ValueType::Float => datum.to_float().unwrap_or(0.0).into(),
        ValueType::Text => datum.to_text().unwrap_or("").into(),
        ValueType::Blob => js::create_uint8_array(datum.to_blob().unwrap_or_default()).into(),
        ValueType::Null | ValueType::Error => Value::Null,
    })
}

/// What a function of the program returns, as SQL has it.
fn from_js(value: &Value) -> Completion<Datum> {
    let message = match value {
        Value::Number(number) => return Ok(Datum::from_float(number.get())),
        Value::String(text) => return Ok(Datum::from_text(text.to_string())),
        Value::Undefined | Value::Null => return Ok(Datum::null()),
        Value::BigInt(own) => match own.to_i64() {
            Some(own) => return Ok(Datum::from_integer(own)),
            None => "BigInt value is too large for SQLite",
        },
        value if is_view(value) => {
            let bytes = js::with_bytes(value, |bytes| Datum::from_blob(bytes.to_vec()));
            return Ok(bytes.unwrap_or_default());
        }
        value if js::object_kind(value) == Some("Promise") => {
            "Asynchronous user-defined functions are not supported"
        }
        _ => "Returned JavaScript value cannot be converted to a SQLite value",
    };
    Err(Problem::error(message).throw())
}

/// Runs code of the program for a function, and keeps what it throws.
fn attempt<T>(id: usize, code: impl FnOnce(&Defined) -> Completion<T>) -> Option<T> {
    let own = DEFINED.with_borrow(|defined| defined.get(&id).cloned())?;
    match code(&own) {
        Ok(value) => Some(value),
        Err(error) => {
            THROWN.set(Some(THROWN.take().unwrap_or(error)));
            None
        }
    }
}

/// How SQL hears of what the program threw.
fn failed() -> Datum {
    Datum::error_with_message("function failed".to_owned())
}

fn to_arguments(own: &Defined, values: &[Datum]) -> Completion<Vec<Value>> {
    let to_js = |value| to_js(value, own.has_big_ints);
    values.iter().map(to_js).collect()
}

/// # Safety
///
/// `values` is null or has `count` values.
unsafe fn list<'a>(count: i32, values: *const Datum) -> &'a [Datum] {
    match usize::try_from(count) {
        // SAFETY: as the caller says.
        Ok(count) if count > 0 && !values.is_null() => unsafe {
            slice::from_raw_parts(values, count)
        },
        _ => &[],
    }
}

unsafe extern "C" fn scalar(
    id: usize,
    count: i32,
    values: *const Datum,
    _: Option<turso_ext::ContextDestructor>,
    _: Option<turso_ext::ValueDestructor>,
) -> Datum {
    // SAFETY: Turso passes as many values as it says.
    let values = unsafe { list(count, values) };
    let result = attempt(id, |own| match &own.code {
        Code::Function(run) => {
            let arguments = to_arguments(own, values)?;
            from_js(&js::call(run, &Value::Undefined, &arguments)?)
        }
        Code::Aggregate { .. } => Ok(Datum::null()),
    });
    result.unwrap_or_else(failed)
}

/// What an aggregate has so far.
type State = RefCell<Value>;

unsafe extern "C" fn begin(id: usize) -> *mut AggCtx {
    let start = attempt(id, |own| match &own.code {
        Code::Aggregate { start, .. } if start.as_callable().is_some() => {
            js::call(start, &Value::Undefined, &[])
        }
        Code::Aggregate { start, .. } => Ok(start.clone()),
        Code::Function(_) => Ok(Value::Undefined),
    });
    let state = Box::new(State::new(start.unwrap_or_default()));
    Box::into_raw(Box::new(AggCtx {
        state: Box::into_raw(state).cast::<c_void>(),
    }))
}

/// # Safety
///
/// `context` is what `begin` made, and `drop_state` didn't have it yet.
unsafe fn state_of<'a>(context: *mut AggCtx) -> &'a State {
    // SAFETY: as the caller says.
    unsafe { &*(*context).state.cast::<State>() }
}

unsafe extern "C" fn step(
    id: usize,
    context: *mut AggCtx,
    count: i32,
    values: *const Datum,
) -> Datum {
    // SAFETY: Turso passes what `begin` made and as many values as it says.
    let (state, values) = unsafe { (state_of(context), list(count, values)) };
    let result = attempt(id, |own| {
        if let Code::Aggregate { step, .. } = &own.code {
            let mut arguments = to_arguments(own, values)?;
            arguments.insert(0, state.borrow().clone());
            let next = js::call(step, &Value::Undefined, &arguments)?;
            state.replace(next);
        }
        Ok(Datum::null())
    });
    result.unwrap_or_else(failed)
}

unsafe extern "C" fn end(id: usize, context: *mut AggCtx) -> Datum {
    // SAFETY: Turso passes what `begin` made, and calls `drop_state` after this.
    let state = unsafe { state_of(context) };
    let result = attempt(id, |own| {
        let value = state.take();
        match &own.code {
            Code::Aggregate { result, .. } if !result.is_undefined() => {
                from_js(&js::call(result, &Value::Undefined, &[value])?)
            }
            _ => from_js(&value),
        }
    });
    result.unwrap_or_else(failed)
}

unsafe extern "C" fn drop_state(context: usize) {
    // SAFETY: Turso passes what `begin` made, for the last time.
    unsafe {
        let context = Box::from_raw(context as *mut AggCtx);
        drop(Box::from_raw(context.state.cast::<State>()));
    }
}

/// Adds a function or an aggregate, which takes any number of arguments if `arity` is below zero.
/// Returns its number, for `forget`.
pub(super) fn add(
    connection: &Arc<Connection>,
    name: &str,
    arity: i32,
    is_deterministic: bool,
    own: Defined,
) -> usize {
    let is_aggregate = matches!(own.code, Code::Aggregate { .. });
    let id = LAST.get() + 1;
    LAST.set(id);
    DEFINED.with_borrow_mut(|defined| defined.insert(id, Rc::new(own)));
    let name = CString::new(name.split('\0').next().unwrap_or("")).unwrap_or_default();
    // SAFETY: the name lives until these return, and the functions are what Turso says they are.
    connection.register_static_extension(|api| unsafe {
        if is_aggregate {
            let clean = Some(drop_state as turso_ext::ContextDestructor);
            (api.register_aggregate_function)(
                api.ctx,
                name.as_ptr(),
                arity,
                id,
                begin,
                step,
                end,
                None,
                clean,
                None,
            );
        } else {
            (api.register_scalar_function)(
                api.ctx,
                name.as_ptr(),
                arity,
                is_deterministic,
                id,
                scalar,
                None,
                None,
            );
        }
    });
    id
}

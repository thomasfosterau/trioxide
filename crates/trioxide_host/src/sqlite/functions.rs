//! Functions of a program that SQL calls.
//!
//! Turso takes these as functions of C. Each calls the one function that the module gave to
//! `set_caller`, with the number of what the program defined.

use std::{
    cell::RefCell,
    ffi::{CString, c_void},
    slice,
    sync::Arc,
};

use trioxide_ecma::{self as js, BigInt, Call, Completion, Value};
use turso_core::Connection;
use turso_ext::{AggCtx, Value as Datum, ValueType};

thread_local! {
    static CALLER: RefCell<Value> = const { RefCell::new(Value::Undefined) };
}

/// What the caller is asked to do.
const CALL: u32 = 0;
const BEGIN: u32 = 1;
const STEP: u32 = 2;
const END: u32 = 3;

/// `set_caller(function)`: what calls the functions of the program. It takes what to do, the
/// number of the function or aggregate, the number of what an aggregate has so far, and an array
/// of the arguments. It never throws: for an error it returns a symbol, and the error waits
/// where the caller can find it.
pub fn set_caller(call: &Call<'_>) -> Completion {
    CALLER.set(call.argument(0));
    Ok(Value::Undefined)
}

fn to_js(datum: &Datum) -> Value {
    match datum.value_type() {
        ValueType::Integer => BigInt::from(datum.to_integer().unwrap_or(0)).into(),
        ValueType::Float => datum.to_float().unwrap_or(0.0).into(),
        ValueType::Text => datum.to_text().unwrap_or("").into(),
        ValueType::Blob => js::create_uint8_array(datum.to_blob().unwrap_or_default()).into(),
        ValueType::Null | ValueType::Error => Value::Null,
    }
}

fn from_js(value: &Value) -> Datum {
    match value {
        Value::Number(number) => Datum::from_float(number.get()),
        Value::BigInt(own) => Datum::from_integer(i64::try_from(&**own).unwrap_or(0)),
        Value::String(text) => Datum::from_text(text.to_string()),
        Value::Symbol(_) => Datum::error_with_message("function failed".to_owned()),
        value => {
            js::with_bytes(value, |bytes| Datum::from_blob(bytes.to_vec())).unwrap_or_default()
        }
    }
}

fn ask(action: u32, id: usize, state: usize, arguments: &[Datum]) -> Value {
    let caller = CALLER.with_borrow(Clone::clone);
    let arguments = js::create_array_from_list(arguments.iter().map(to_js));
    let arguments = [action.into(), id.into(), state.into(), arguments.into()];
    js::call(&caller, &Value::Undefined, &arguments).unwrap_or_default()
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
    from_js(&ask(CALL, id, 0, unsafe { list(count, values) }))
}

unsafe extern "C" fn begin(id: usize) -> *mut AggCtx {
    let state = match ask(BEGIN, id, 0, &[]) {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the module counts from one"
        )]
        Value::Number(state) => state.get() as usize,
        _ => 0,
    };
    Box::into_raw(Box::new(AggCtx {
        state: state as *mut c_void,
    }))
}

unsafe extern "C" fn step(
    id: usize,
    state: *mut AggCtx,
    count: i32,
    values: *const Datum,
) -> Datum {
    // SAFETY: Turso passes what `begin` made and as many values as it says.
    let (state, values) = unsafe { ((*state).state as usize, list(count, values)) };
    from_js(&ask(STEP, id, state, values))
}

unsafe extern "C" fn end(id: usize, state: *mut AggCtx) -> Datum {
    // SAFETY: Turso passes what `begin` made, and calls `drop_state` after this.
    let state = unsafe { (*state).state } as usize;
    from_js(&ask(END, id, state, &[]))
}

unsafe extern "C" fn drop_state(state: usize) {
    // SAFETY: Turso passes what `begin` made, for the last time.
    drop(unsafe { Box::from_raw(state as *mut AggCtx) });
}

/// Adds a function or an aggregate, which takes any number of arguments if `arity` is below zero.
pub fn add(
    connection: &Arc<Connection>,
    name: &str,
    arity: i32,
    is_deterministic: bool,
    id: usize,
    is_aggregate: bool,
) {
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
}

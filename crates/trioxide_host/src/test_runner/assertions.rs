//! The assertions of `t.assert`.

use std::cell::RefCell;

use trioxide_ecma::{Call, Completion, JsString, Value};

use super::snapshot::Manager;
use crate::{
    assert,
    common::get,
    errors::{check_function, check_string},
};

const NAMES: [&str; 17] = [
    "deepEqual",
    "deepStrictEqual",
    "doesNotMatch",
    "doesNotReject",
    "doesNotThrow",
    "equal",
    "fail",
    "ifError",
    "match",
    "notDeepEqual",
    "notDeepStrictEqual",
    "notEqual",
    "notStrictEqual",
    "partialDeepStrictEqual",
    "rejects",
    "strictEqual",
    "throws",
];

type Assertions = Vec<(JsString, Value)>;

thread_local! {
    static ASSERTIONS: RefCell<Option<Assertions>> = const { RefCell::new(None) };
}

/// A function of `node:assert`.
pub(super) fn of_assert(name: &str) -> Completion {
    get(&assert::exports_object()?.into(), name)
}

/// The assertions there are, which are first those of `node:assert`.
fn with<R>(use_them: impl FnOnce(&mut Assertions) -> R) -> Completion<R> {
    if ASSERTIONS.with_borrow(Option::is_none) {
        let all = NAMES.map(|name| Ok((name.into(), of_assert(name)?)));
        ASSERTIONS.set(Some(all.into_iter().collect::<Completion<_>>()?));
    }
    Ok(ASSERTIONS.with_borrow_mut(|it| use_them(it.get_or_insert_default())))
}

fn set(all: &mut Assertions, name: JsString, function: Value) {
    match all.iter_mut().find(|(own, _)| *own == name) {
        Some((_, own)) => *own = function,
        None => all.push((name, function)),
    }
}

/// `assert.register(name, fn)`.
pub(super) fn register(call: &Call<'_>) -> Completion {
    let name = check_string(call.borrowed(0), "name")?.clone();
    check_function(call.borrowed(1), "fn")?;
    with(|all| set(all, name, call.argument(1)))?;
    Ok(Value::Undefined)
}

/// Adds the assertions about snapshots, unless the program has its own.
pub(super) fn add_snapshots(manager: &std::rc::Rc<Manager>) -> Completion<()> {
    with(|all| {
        for (name, function) in [
            ("snapshot", manager.create_assert()),
            ("fileSnapshot", manager.create_file_assert()),
        ] {
            let name = name.into();
            if !all.iter().any(|(own, _)| *own == name) {
                all.push((name, function));
            }
        }
    })
}

/// All that there are, for a new test.
pub(super) fn all() -> Completion<Vec<(JsString, Value)>> {
    let mut all = with(|all| all.clone())?;
    let ok = "ok".into();
    if !all.iter().any(|(own, _)| *own == ok) {
        all.push((ok, of_assert("ok")?));
    }
    Ok(all)
}

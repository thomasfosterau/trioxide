//! `node:test`, for programs that are tests themselves. The flags of Node's that they know are
//! those in `NODE_OPTIONS`.

mod assertions;
mod context;
mod failure;
mod harness;
mod mock;
mod options;
mod plan;
mod promises;
pub mod reporters;
mod scope;
mod snapshot;
mod stream;
mod test;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

fn run(_: &Call<'_>) -> Completion {
    let message = "Compiled programs cannot run test files with `run()`: they run the tests they \
                   have themselves";
    let code = "ERR_METHOD_NOT_IMPLEMENTED";
    Err(js::coded_error(ErrorKind::Error, code, message))
}

/// `node:test`: the function `test`, which has all the others.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let (test, suite) = (harness::test(), harness::suite());
        test.define_functions(&harness::HOOKS.map(|(name, code)| (name, 2, code)));
        for (name, value) in [
            ("describe", (&suite).into()),
            ("it", (&test).into()),
            ("run", js::native_method("run", 0, run)),
            ("suite", (&suite).into()),
            ("test", Value::from(&test)),
        ] {
            test.define_value(name, value, Attributes::ALL);
        }
        let assert = Object::create(None);
        assert.define_functions(&[("register", 2, assertions::register)]);
        for (name, value) in [
            ("mock", mock::Tracker::create()?.object()?),
            ("snapshot", snapshot::exports().into()),
            ("assert", assert.into()),
        ] {
            let attributes = Attributes {
                writable: false,
                ..Attributes::ALL
            };
            test.define_value(name, value, attributes);
        }
        test
    });
    Ok(made.into())
}

//! How many assertions a test says it makes.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{self as js, Completion, Deferred, Throw, Value};

use super::{
    failure::{CODE_FAILURE, TIMEOUT_FAILURE, test_failure},
    test::{check_timeout, set_live_timer},
};
use crate::{
    access::get,
    errors::{check_integer, check_object, invalid_type},
};

/// Whether a plan waits for more assertions than there are when the test ends.
enum Wait {
    Never,
    Always,
    AtMost(f64),
}

pub(super) struct Plan {
    actual: Cell<u32>,
    expected: u32,
    wait: Wait,
    waiting: RefCell<Option<Deferred>>,
    timer: RefCell<Option<Value>>,
}

impl Plan {
    pub(super) fn create(count: &Value, options: &Value) -> Completion<Rc<Self>> {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it is checked"
        )]
        let expected = check_integer(count, "count", 0.0, 4_294_967_295.0)? as u32;
        let mut wait = Wait::Never;
        if !options.is_undefined() {
            check_object(options, "options")?;
            wait = match get!(options, "wait") {
                Value::Boolean(waits) if waits.get() => Wait::Always,
                Value::Undefined | Value::Boolean(_) => Wait::Never,
                time @ Value::Number(_) => Wait::AtMost(check_timeout(&time, "options.wait")?),
                other => {
                    let expected = "one of type boolean or number";
                    return Err(invalid_type("options.wait", expected, &other));
                }
            };
        }
        Ok(Rc::new(Self {
            actual: Cell::new(0),
            expected,
            wait,
            waiting: RefCell::default(),
            timer: RefCell::default(),
        }))
    }

    /// Whether all are made. Returns a promise if it waits for more.
    pub(super) fn check(self: &Rc<Self>) -> Completion<Option<Value>> {
        let shown = self.expected;
        if self.actual.get() == self.expected {
            if let Some(timer) = self.timer.take() {
                js::clear_host_timer(&timer);
            }
            if let Some(waiting) = self.waiting.take() {
                waiting.resolve(Value::Undefined);
            }
            return Ok(None);
        }
        if matches!(self.wait, Wait::Never) {
            let actual = self.actual.get();
            let message = format!("plan expected {shown} assertions but received {actual}");
            return Err(Throw::new(test_failure(&message.into(), CODE_FAILURE)?));
        }
        if let Some(waiting) = &*self.waiting.borrow() {
            return Ok(Some(waiting.promise()));
        }
        let waiting = Deferred::new();
        let promise = waiting.promise();
        self.waiting.replace(Some(waiting.clone()));
        if let Wait::AtMost(time) = self.wait {
            let own = self.clone();
            let give_up = js::native_closure("", move |_| {
                let (time, actual) = (js::number_to_string(time), own.actual.get());
                let message = format!(
                    "plan timed out after {time}ms with {actual} assertions when expecting {shown}"
                );
                waiting.reject(test_failure(&message.into(), TIMEOUT_FAILURE)?);
                Ok(Value::Undefined)
            });
            self.timer.replace(Some(set_live_timer(give_up, time)?));
        }
        Ok(Some(promise))
    }

    /// Notes an assertion.
    pub(super) fn count(self: &Rc<Self>) -> Completion<()> {
        self.actual.set(self.actual.get() + 1);
        if self.waiting.borrow().is_some() {
            self.check()?;
        }
        Ok(())
    }
}

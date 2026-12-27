//! What a test gets as its argument.

use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Code, Completion, Deferred, ErrorKind, Object, Throw, Value,
};

use super::{
    assertions,
    failure::{CODE_FAILURE, test_failure},
    mock::Tracker,
    plan::Plan,
    snapshot::Manager,
    test::{Given, HookKind, Test, check_timeout, set_live_timer},
};
use crate::{
    access::get,
    common::illegal_constructor,
    errors::{check_function, check_object},
};

struct Context {
    test: Rc<Test>,
    assertions: OnceCell<Value>,
}

/// The context that a method was called on.
fn context<'c>(call: &'c Call<'_>) -> Completion<&'c Context> {
    js::host_data::<Context>(call.this)
        .ok_or_else(|| js::type_error("Value of \"this\" must be the context of a test"))
}

fn test<'c>(call: &'c Call<'_>) -> Completion<&'c Rc<Test>> {
    Ok(&context(call)?.test)
}

const SHARED: [(&str, Code); 4] = [
    ("signal", |call| test(call)?.signal()),
    ("name", |call| Ok(test(call)?.name.clone())),
    ("filePath", |call| Ok(test(call)?.entry_file.clone())),
    ("fullName", |call| test(call)?.full_name()),
];

/// `t.assert`.
fn assertions_of(call: &Call<'_>) -> Completion {
    let context = context(call)?;
    if let Some(own) = context.assertions.get() {
        return Ok(own.clone());
    }
    let test = &context.test;
    let plan = test.plan.borrow().clone();
    let harness = test.harness();
    if harness.snapshots.borrow().is_none() {
        let manager = Manager::create(test.options().updates_snapshots);
        harness.snapshots.replace(Some(manager.clone()));
        assertions::add_snapshots(&manager)?;
    }
    let own = Object::create(None);
    for (name, function) in assertions::all()? {
        let (plan, receiver) = (plan.clone(), call.this.clone());
        let assertion = js::native_closure("", move |call| {
            if let Some(plan) = &plan {
                plan.count()?;
            }
            js::call(&function, &receiver, call.arguments)
        });
        own.define_value(&name, assertion, Attributes::ALL);
    }
    let own: Value = own.into();
    Ok(context.assertions.get_or_init(|| own).clone())
}

fn hook(call: &Call<'_>, kind: HookKind) -> Completion {
    test(call)?.create_hook(kind, call.borrowed(0), call.borrowed(1))?;
    Ok(Value::Undefined)
}

const METHODS: &[(&str, u32, Code)] = &[
    ("diagnostic", 1, |call| {
        test(call)?.tell(call.argument(0));
        Ok(Value::Undefined)
    }),
    ("plan", 1, |call| {
        let plan = &test(call)?.plan;
        if plan.borrow().is_some() {
            let message = "cannot set plan more than once".into();
            return Err(Throw::new(test_failure(&message, CODE_FAILURE)?));
        }
        let new = Plan::create(call.borrowed(0), call.borrowed(1))?;
        plan.replace(Some(new));
        Ok(Value::Undefined)
    }),
    ("runOnly", 1, |call| {
        let is_only = js::to_boolean(call.borrowed(0));
        test(call)?.runs_only_subtests.set(is_only);
        Ok(Value::Undefined)
    }),
    ("skip", 1, |call| {
        test(call)?.skip(call.argument(0));
        Ok(Value::Undefined)
    }),
    ("todo", 1, |call| {
        test(call)?.todo(call.argument(0));
        Ok(Value::Undefined)
    }),
    ("test", 3, |call| {
        let test = test(call)?;
        let plan = test.plan.borrow().clone();
        if let Some(plan) = plan {
            plan.count()?;
        }
        let given = Given {
            name: call.argument(0),
            options: call.argument(1),
            function: call.argument(2),
            keyword: None,
        };
        test.create_subtest(false, given)?.start()
    }),
    ("before", 2, |call| hook(call, HookKind::Before)),
    ("after", 2, |call| hook(call, HookKind::After)),
    ("beforeEach", 2, |call| hook(call, HookKind::BeforeEach)),
    ("afterEach", 2, |call| hook(call, HookKind::AfterEach)),
    ("waitFor", 1, wait_for),
];

/// What `t.waitFor` waits for.
struct Wait {
    condition: Value,
    interval: f64,
    done: Deferred,
    /// The error of the last attempt.
    cause: RefCell<Option<Value>>,
    /// The timer of the next attempt.
    next: RefCell<Option<Value>>,
    limit: RefCell<Option<Value>>,
}

impl Wait {
    fn stop(timer: &RefCell<Option<Value>>) {
        if let Some(timer) = timer.take() {
            js::clear_host_timer(&timer);
        }
    }

    fn poll(self: &Rc<Self>) -> Completion {
        let wait = self.clone();
        js::async_function_start(|own| async move {
            let outcome = match js::call(&wait.condition, &Value::Undefined, &[]) {
                Ok(result) => own.await_value(result).await,
                Err(error) => Err(error),
            };
            match outcome {
                Ok(result) => {
                    Self::stop(&wait.next);
                    Self::stop(&wait.limit);
                    wait.done.resolve(result);
                }
                Err(error) => {
                    wait.cause.replace(Some(error.into_value()));
                    let own = wait.clone();
                    let poll = js::native_closure("poll", move |_| own.poll());
                    let timer = set_live_timer(poll, wait.interval)?;
                    wait.next.replace(Some(timer));
                }
            }
            Ok(Value::Undefined)
        })
    }
}

/// `t.waitFor(condition, options)`.
fn wait_for(call: &Call<'_>) -> Completion {
    let (condition, options) = (call.argument(0), call.borrowed(1));
    check_function(&condition, "condition")?;
    let [mut interval, mut timeout] = [50.0, 1000.0];
    if !options.is_undefined() {
        check_object(options, "options")?;
        let [every, most] = [get!(options, "interval"), get!(options, "timeout")];
        if !every.is_undefined() {
            interval = check_timeout(&every, "options.interval")?;
        }
        if !most.is_undefined() {
            timeout = check_timeout(&most, "options.timeout")?;
        }
    }
    let wait = Rc::new(Wait {
        condition,
        interval,
        done: Deferred::new(),
        cause: RefCell::default(),
        next: RefCell::default(),
        limit: RefCell::default(),
    });
    let own = wait.clone();
    let give_up = js::native_closure("", move |_| {
        Wait::stop(&own.next);
        let error = js::error_object(ErrorKind::Error, "waitFor() timed out");
        if let Some(cause) = own.cause.borrow().clone() {
            error.define_value("cause", cause, Attributes::ALL);
        }
        own.done.reject(error.into());
        Ok(Value::Undefined)
    });
    wait.limit.replace(Some(set_live_timer(give_up, timeout)?));
    wait.poll()?;
    Ok(wait.done.promise())
}

fn make_class(
    name: &str,
    getters: &[(&str, Code)],
    methods: &[(&str, u32, Code)],
) -> Completion<Object> {
    let (_, prototype) = js::native_class(name, 1, None, |_| Err(illegal_constructor()))?;
    for (name, code) in SHARED.iter().chain(getters) {
        prototype.define_accessor(*name, *code, None, Attributes::CONFIGURABLE);
    }
    prototype.define_methods(methods);
    Ok(prototype)
}

fn create(prototype: &Object, test: &Rc<Test>) -> Value {
    let context = Context {
        test: test.clone(),
        assertions: OnceCell::new(),
    };
    js::host_object(&prototype.into(), Box::new(context)).into()
}

/// A new `TestContext`.
pub(super) fn of_test(test: &Rc<Test>) -> Completion {
    let prototype = crate::exports!(make_class("TestContext", &GETTERS, METHODS)?);
    Ok(create(&prototype, test))
}

/// A new `SuiteContext`.
pub(super) fn of_suite(suite: &Rc<Test>) -> Completion {
    let prototype = crate::exports!(make_class("SuiteContext", &[], &[])?);
    Ok(create(&prototype, suite))
}

const GETTERS: [(&str, Code); 4] = [
    ("error", |call| {
        Ok(test(call)?.error().unwrap_or(Value::Null))
    }),
    ("passed", |call| Ok(test(call)?.has_passed.get().into())),
    ("assert", assertions_of),
    ("mock", |call| {
        let mut mock = test(call)?.mock.borrow_mut();
        let tracker = match &*mock {
            Some(tracker) => tracker.clone(),
            None => Tracker::create()?,
        };
        *mock = Some(tracker.clone());
        tracker.object()
    }),
];

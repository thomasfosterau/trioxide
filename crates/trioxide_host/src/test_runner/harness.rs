//! The root of the tests of the program, which is made with the first of them.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Code, Completion, Deferred, Object, Throw, Value,
};

use super::{
    failure::{CANCELLED_BY_PARENT, test_failure},
    options::{Options, fail_process},
    promises,
    scope::{self, Scope},
    snapshot::Manager,
    stream::plain,
    test::{Given, HookKind, Test},
};
use crate::{
    access::{call, get},
    common::process,
};

/// How many tests ended in each way.
#[derive(Default)]
pub(super) struct Counters {
    pub(super) tests: Cell<u32>,
    pub(super) failed: Cell<u32>,
    pub(super) passed: Cell<u32>,
    pub(super) cancelled: Cell<u32>,
    pub(super) skipped: Cell<u32>,
    pub(super) todo: Cell<u32>,
    pub(super) top_level: Cell<u32>,
    pub(super) suites: Cell<u32>,
}

impl Counters {
    pub(super) fn to_object(&self) -> Object {
        plain([
            ("tests", self.tests.get().into()),
            ("failed", self.failed.get().into()),
            ("passed", self.passed.get().into()),
            ("cancelled", self.cancelled.get().into()),
            ("skipped", self.skipped.get().into()),
            ("todo", self.todo.get().into()),
            ("topLevel", self.top_level.get().into()),
            ("suites", self.suites.get().into()),
        ])
    }
}

/// What all the tests of the program share.
pub(super) struct Harness {
    build: Deferred,
    /// Whether all that the program has at first aren't known yet.
    pub(super) is_building: Cell<bool>,
    build_suites: RefCell<Vec<Value>>,
    is_waiting: Cell<bool>,
    /// The promise of the reporters, until they have started.
    bootstrap: RefCell<Option<Value>>,
    pub(super) is_success: Cell<bool>,
    pub(super) counters: Counters,
    pub(super) snapshots: RefCell<Option<Rc<Manager>>>,
    pub(super) filters_by_name: bool,
    /// Ends the tests as if the process did.
    pub(super) tear_down: RefCell<Value>,
}

impl Harness {
    fn wait_for_build_phase(self: Rc<Self>) -> Completion {
        js::async_function_start(|own| async move {
            let suites = self.build_suites.borrow().clone();
            if !suites.is_empty() {
                own.await_value(promises::all(suites)?).await?;
            }
            self.build.resolve(Value::Undefined);
            Ok(Value::Undefined)
        })
    }
}

thread_local! {
    static ROOT: RefCell<Option<Rc<Test>>> = const { RefCell::new(None) };
}

/// What hears of errors that nothing caught.
fn error_handler(root: &Rc<Test>, event: &'static str) -> Value {
    let root = root.clone();
    js::native_closure("", move |call| {
        let error = call.borrowed(0);
        let harness = root.harness();
        // Without reporters there is nowhere to tell of it, and an error of a reporter's is
        // nobody's test's.
        let scope = scope::current();
        if harness.bootstrap.borrow().is_some() || matches!(scope, Some(Scope::Reporters)) {
            return Err(Throw::new(error.clone()));
        }
        let source = match &scope {
            Some(Scope::Test(test)) => {
                let name = js::to_string(&test.name)?;
                match test.hook_kind() {
                    Some(kind) => Some(format!("Test hook \"{}\"", kind.name())),
                    None if test.is_finished.get() => Some(format!("Test \"{name}\"")),
                    None => {
                        test.fail(test_failure(error, event)?);
                        test.abort()?;
                        return Ok(Value::Undefined);
                    }
                }
            }
            _ => None,
        };
        let shown = js::to_string(error)?;
        let message = match source {
            Some(name) => format!(
                "Error: {name} generated asynchronous activity after the test ended. This \
                 activity created the error \"{shown}\" and would have caused the test to fail, \
                 but instead triggered an {event} event."
            ),
            None => format!(
                "Error: A resource generated asynchronous activity after the test ended. This \
                 activity created the error \"{shown}\" which triggered an {event} event, caught \
                 by the test runner."
            ),
        };
        root.tell(message.into());
        harness.is_success.set(false);
        fail_process()?;
        Ok(Value::Undefined)
    })
}

/// Listens to what happens to the process, and returns what ends the tests.
fn watch_process(root: &Rc<Test>) -> Completion {
    let process = process()?;
    let on_exception = error_handler(root, "uncaughtException");
    let on_rejection = error_handler(root, "unhandledRejection");
    let own = root.clone();
    let listeners = [on_exception.clone(), on_rejection.clone()];
    let on_exit = js::native_closure("onExit", move |call| {
        let root = own.clone();
        let [on_exception, on_rejection] = listeners.clone();
        let on_exit: Value = call.function.into();
        js::async_function_start(|own| async move {
            if root.has_only_hooks() {
                own.await_value(root.run()?).await?;
            }
            let message =
                "Promise resolution is still pending but the event loop has already resolved";
            root.post_run(Some(&test_failure(&message.into(), CANCELLED_BY_PARENT)?))?;
            let process = crate::common::process()?;
            call!(
                &process,
                "removeListener",
                "uncaughtException",
                on_exception
            );
            call!(
                &process,
                "removeListener",
                "unhandledRejection",
                on_rejection
            );
            call!(&process, "removeListener", "beforeExit", on_exit);
            Ok(Value::Undefined)
        })
    });
    call!(&process, "on", "uncaughtException", on_exception);
    call!(&process, "on", "unhandledRejection", on_rejection);
    call!(&process, "on", "beforeExit", on_exit.clone());
    Ok(on_exit)
}

fn create_root() -> Completion<Rc<Test>> {
    let options = Rc::new(Options::read()?);
    let harness = Rc::new(Harness {
        build: Deferred::new(),
        is_building: Cell::new(true),
        build_suites: RefCell::default(),
        is_waiting: Cell::new(false),
        bootstrap: RefCell::new(Some(promises::resolved(Value::Undefined)?)),
        is_success: Cell::new(true),
        counters: Counters::default(),
        snapshots: RefCell::default(),
        filters_by_name: options.name_patterns.is_some() || options.skip_patterns.is_some(),
        tear_down: RefCell::default(),
    });
    let arguments = get!(&process()?, "argv");
    let file = js::get_element(&arguments, 1.0)?;
    let root = Test::create_root(harness.clone(), options.clone(), file)?;
    ROOT.set(Some(root.clone()));
    harness.tear_down.replace(watch_process(&root)?);
    root.note_start();
    let source = root.reporter().readable().clone();
    let context = scope::context_of(Scope::Reporters);
    let bootstrap = scope::run_in(&context, || {
        js::async_function_start(|_| async move {
            options.set_up(&source)?;
            Ok(Value::Undefined)
        })
    })?;
    harness.bootstrap.replace(Some(bootstrap));
    Ok(root)
}

/// The test that the running code belongs to, or the root.
fn enclosing() -> Completion<Rc<Test>> {
    if let Some(Scope::Test(test)) = scope::current() {
        return Ok(test);
    }
    match ROOT.with_borrow(Clone::clone) {
        Some(root) => Ok(root),
        None => create_root(),
    }
}

/// Starts a test once all that the program has at first are known.
fn start_when_built(subtest: Rc<Test>) -> Completion {
    js::async_function_start(|own| async move {
        let root = ROOT.with_borrow(Clone::clone);
        let harness = match root {
            Some(root) => root.harness(),
            None => subtest.root().harness(),
        };
        if harness.is_building.get() {
            let bootstrap = harness.bootstrap.borrow().clone();
            if let Some(bootstrap) = bootstrap {
                own.await_value(bootstrap).await?;
                harness.bootstrap.replace(None);
            }
            if let Some(suite) = subtest.build_promise() {
                harness.build_suites.borrow_mut().push(suite);
            }
            if !harness.is_waiting.replace(true) {
                let queue = js::host_global_at(js::site!("queueMicrotask"))?;
                let waiting = harness.clone();
                let task = js::native_closure("", move |_| waiting.clone().wait_for_build_phase());
                js::call(&queue, &Value::Undefined, &[task])?;
            }
            own.await_value(harness.build.promise()).await?;
            harness.is_building.set(false);
        }
        own.await_value(subtest.start()?).await?;
        Ok(Value::Undefined)
    })
}

fn create(call: &Call<'_>, is_suite: bool, keyword: Option<&'static str>) -> Completion {
    let parent = enclosing()?;
    let given = Given {
        name: call.argument(0),
        options: call.argument(1),
        function: call.argument(2),
        keyword,
    };
    let subtest = parent.create_subtest(is_suite, given)?;
    if parent.is_suite() {
        return promises::resolved(Value::Undefined);
    }
    start_when_built(subtest)
}

/// `test` or `suite`, with its variants as properties.
fn creator(code: Code, variants: [(&str, Code); 3]) -> Object {
    let function = js::native_method("test", 3, code);
    let Value::Object(object) = &function else {
        unreachable!("functions are objects");
    };
    for (keyword, code) in variants {
        object.define_value(keyword, js::native_method("", 3, code), Attributes::ALL);
    }
    object.clone()
}

pub(super) fn test() -> Object {
    creator(
        |call| create(call, false, None),
        [
            ("skip", |call| create(call, false, Some("skip"))),
            ("todo", |call| create(call, false, Some("todo"))),
            ("only", |call| create(call, false, Some("only"))),
        ],
    )
}

pub(super) fn suite() -> Object {
    creator(
        |call| create(call, true, None),
        [
            ("skip", |call| create(call, true, Some("skip"))),
            ("todo", |call| create(call, true, Some("todo"))),
            ("only", |call| create(call, true, Some("only"))),
        ],
    )
}

fn create_hook(call: &Call<'_>, kind: HookKind) -> Completion {
    enclosing()?.create_hook(kind, call.borrowed(0), call.borrowed(1))?;
    Ok(Value::Undefined)
}

/// The functions that add hooks to the test that calls them.
pub(super) const HOOKS: [(&str, Code); 4] = [
    ("after", |call| create_hook(call, HookKind::After)),
    ("afterEach", |call| create_hook(call, HookKind::AfterEach)),
    ("before", |call| create_hook(call, HookKind::Before)),
    ("beforeEach", |call| create_hook(call, HookKind::BeforeEach)),
];

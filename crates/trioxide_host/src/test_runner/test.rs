//! Tests, their hooks and suites, after `lib/internal/test_runner/test.js` of Node's.

mod run;

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{BTreeMap, VecDeque},
    rc::Rc,
    time::Instant,
};

use trioxide_ecma::{self as js, Attributes, Completion, Deferred, Object, Value};

use super::{
    context,
    failure::{
        ABORTED, CANCELLED_BY_PARENT, CODE_FAILURE, HOOK_FAILURE, SUBTESTS_FAILED, is_test_failure,
        test_failure,
    },
    harness::Harness,
    mock::Tracker,
    options::Options,
    plan::Plan,
    promises,
    scope::{self, Scope},
    stream::{About, Directive, TestsStream, plain},
};
use crate::{
    access::{call, get, is, put},
    common::{get, is_function, is_object},
    errors::{abort_error_saying, check_integer, check_number, invalid_type},
};

const TIMEOUT_MAX: f64 = 2_147_483_647.0;

/// Checks a time in milliseconds that a timer can wait.
pub(super) fn check_timeout(value: &Value, name: &str) -> Completion<f64> {
    check_number(value, name, 0.0, TIMEOUT_MAX)
}

/// Sets a timer for real, whatever the program did to `setTimeout`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it was checked"
)]
pub(super) fn set_timer(callback: Value, delay: f64) -> Value {
    js::set_host_timer(callback, (delay as u64).max(1))
}

/// The same, for a timer that keeps the process alive.
pub(super) fn set_live_timer(callback: Value, delay: f64) -> Completion {
    let timer = set_timer(callback, delay);
    call!(&timer, "ref");
    Ok(timer)
}

/// The hooks that a test can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HookKind {
    Before,
    After,
    BeforeEach,
    AfterEach,
}

impl HookKind {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
            Self::BeforeEach => "beforeEach",
            Self::AfterEach => "afterEach",
        }
    }
}

/// What a hook is besides a test.
struct Hook {
    kind: HookKind,
    /// The test that has it.
    of: Rc<Test>,
    context: RefCell<Value>,
    /// What it returned, if it only runs once.
    outcome: RefCell<Option<Value>>,
}

enum Kind {
    Test,
    /// A suite, and the promise of its function.
    Suite(OnceCell<Value>),
    Hook(Hook),
}

#[derive(Default)]
struct Hooks {
    before: Vec<Rc<Test>>,
    after: Vec<Rc<Test>>,
    before_each: Vec<Rc<Test>>,
    after_each: Vec<Rc<Test>>,
    own_after_each: usize,
}

impl Hooks {
    fn of(&self, kind: HookKind) -> &Vec<Rc<Test>> {
        match kind {
            HookKind::Before => &self.before,
            HookKind::After => &self.after,
            HookKind::BeforeEach => &self.before_each,
            HookKind::AfterEach => &self.after_each,
        }
    }

    fn of_mut(&mut self, kind: HookKind) -> &mut Vec<Rc<Test>> {
        match kind {
            HookKind::Before => &mut self.before,
            HookKind::After => &mut self.after,
            HookKind::BeforeEach => &mut self.before_each,
            HookKind::AfterEach => &mut self.after_each,
        }
    }
}

/// The arguments of `test` and its likes.
pub(super) struct Given {
    pub(super) name: Value,
    pub(super) options: Value,
    pub(super) function: Value,
    /// `skip`, `todo` or `only`, if it was called by that.
    pub(super) keyword: Option<&'static str>,
}

/// What of the options of a test is only looked at when it is made.
struct Settings {
    name: Value,
    function: Value,
    concurrency: Value,
    only: Value,
    timeout: Value,
    todo: Value,
    skip: Value,
    signal: Value,
    plan: Value,
}

impl Settings {
    fn read(options: &Value) -> Completion<Self> {
        Ok(Self {
            function: get!(options, "fn"),
            name: get!(options, "name"),
            concurrency: get!(options, "concurrency"),
            only: get!(options, "only"),
            timeout: get!(options, "timeout"),
            todo: get!(options, "todo"),
            skip: get!(options, "skip"),
            signal: get!(options, "signal"),
            plan: get!(options, "plan"),
        })
    }
}

fn is_false(value: &Value) -> bool {
    matches!(value, Value::Boolean(value) if !value.get())
}

/// Whether an option such as `skip` was given, which may be a reason in words.
fn is_on(option: &Value) -> bool {
    !option.is_undefined() && !is_false(option)
}

pub(super) struct Test {
    kind: Kind,
    pub(super) name: Value,
    parent: Option<Rc<Self>>,
    /// The first test above it. `None` if it has none above, as also for hooks.
    root: Option<Rc<Self>>,
    /// What all tests share, which a test above all others has.
    harness: Rc<Harness>,
    options: Rc<Options>,
    /// The async context that its function runs in.
    scope: OnceCell<Value>,
    concurrency: f64,
    nesting: u32,
    only: Value,
    reporter: RefCell<Rc<TestsStream>>,
    pub(super) runs_only_subtests: Cell<bool>,
    number_in_parent: usize,
    timeout: Option<f64>,
    pub(super) entry_file: Value,
    /// Whether `entry_file` is where it is. That isn't known of the tests in it.
    is_located: bool,
    is_filtered_by_name: Cell<bool>,
    has_only_tests: Cell<bool>,
    diagnostics: RefCell<Vec<Value>>,
    controller: RefCell<Value>,
    outer_signal: Value,
    abort_handler: OnceCell<Value>,
    function: RefCell<Option<Value>>,
    pub(super) mock: RefCell<Option<Rc<Tracker>>>,
    pub(super) plan: RefCell<Option<Rc<Plan>>>,
    expected_assertions: Value,
    is_cancelled: Cell<bool>,
    is_skipped: Cell<bool>,
    is_todo: Cell<bool>,
    started: Cell<Option<Instant>>,
    ended: Cell<Option<Instant>>,
    pub(super) has_passed: Cell<bool>,
    error: RefCell<Option<Value>>,
    /// Why it was skipped or is still to do.
    reason: RefCell<Value>,
    active_subtests: Cell<u32>,
    pending_subtests: RefCell<VecDeque<(Rc<Self>, Deferred)>>,
    ready_subtests: RefCell<BTreeMap<usize, Rc<Self>>>,
    subtests: RefCell<Vec<Rc<Self>>>,
    /// The number of the subtest that is the next to be reported.
    waiting_on: Cell<usize>,
    pub(super) is_finished: Cell<bool>,
    is_built: Cell<bool>,
    hooks: RefCell<Hooks>,
    number: Cell<u32>,
    reported_subtests: Cell<u32>,
    was_start_reported: Cell<bool>,
    /// Whether it was left out, and so doesn't run.
    is_filtered: Cell<bool>,
    is_silent: Cell<bool>,
    was_reported: Cell<bool>,
}

thread_local! {
    /// The stream of tests that a filter leaves out.
    static SILENT: RefCell<Option<Rc<TestsStream>>> = const { RefCell::new(None) };
}

fn new_controller() -> Completion {
    let class = js::host_global_at(js::site!("AbortController"))?;
    js::evaluate_new(&class, &[], "AbortController")
}

/// How many tests run at once at most, by the option.
fn concurrency_of(option: &Value, is_root: bool, inherited: f64) -> Completion<f64> {
    match option {
        Value::Number(_) => check_integer(option, "options.concurrency", 1.0, 4_294_967_295.0),
        Value::Boolean(is_on) if !is_on.get() => Ok(1.0),
        Value::Boolean(_) if is_root => {
            let count = std::thread::available_parallelism().map_or(1, usize::from);
            #[expect(clippy::cast_precision_loss, reason = "there aren't as many")]
            let count = count as f64;
            Ok((count - 1.0).max(1.0))
        }
        Value::Boolean(_) => Ok(f64::INFINITY),
        option if option.is_nullish() => Ok(inherited),
        option => Err(invalid_type(
            "options.concurrency",
            "one of type boolean or number",
            option,
        )),
    }
}

fn check_signal(signal: &Value) -> Completion<()> {
    let is_signal = match signal {
        Value::Undefined => true,
        Value::Object(object) if !object.is_callable() => {
            object.has_property(&js::key!("aborted"))?
        }
        _ => false,
    };
    if is_signal {
        return Ok(());
    }
    let expected = "an instance of AbortSignal";
    Err(invalid_type("options.signal", expected, signal))
}

impl Test {
    pub(super) fn create_root(
        harness: Rc<Harness>,
        options: Rc<Options>,
        entry_file: Value,
    ) -> Completion<Rc<Self>> {
        let given = plain([("name", "<root>".into()), ("only", options.only.into())]);
        let test = Self::create(
            Kind::Test,
            None,
            harness,
            options,
            &given.into(),
            entry_file,
        )?;
        test.runs_only_subtests.set(test.options.only);
        Ok(test)
    }

    fn create(
        kind: Kind,
        parent: Option<Rc<Self>>,
        harness: Rc<Harness>,
        options: Rc<Options>,
        given: &Value,
        entry_file: Value,
    ) -> Completion<Rc<Self>> {
        let given = Settings::read(given)?;
        let mut function = Some(given.function).filter(is_function);
        let mut name = given.name;
        let is_text = |name: &Value| matches!(name, Value::String(name) if !name.is_empty());
        if !is_text(&name) {
            // A test without a function has the name of Node's, which is empty.
            name = match &function {
                Some(function) => get!(function, "name"),
                None => Value::Undefined,
            };
            if !js::to_boolean(&name) {
                name = "<anonymous>".into();
            }
        }
        let mut is_misplaced = false;
        if let Some(parent) = &parent {
            let is_only = js::to_boolean(&given.only);
            if options.only {
                if is_only {
                    parent.note_only();
                } else if is_false(&given.only) {
                    function = None;
                }
            } else {
                is_misplaced = is_only || parent.runs_only_subtests.get();
            }
        }
        let above = parent.as_deref();
        let inherited = above.map_or(1.0, |it| it.concurrency);
        let concurrency = concurrency_of(&given.concurrency, above.is_none(), inherited)?;
        let timeout = match &given.timeout {
            Value::Number(number) if number.get() == f64::INFINITY => None,
            timeout if timeout.is_nullish() => None,
            timeout => Some(check_timeout(timeout, "options.timeout")?),
        };
        let is_skipped = is_on(&given.skip);
        if js::to_boolean(&given.skip) {
            function = None;
        }
        check_signal(&given.signal)?;
        let reason = [&given.skip, &given.todo]
            .into_iter()
            .find(|reason| matches!(reason, Value::String(_)));
        let test = Rc::new(Self {
            kind,
            name,
            root: parent.as_ref().map(Self::root),
            harness,
            options,
            scope: OnceCell::new(),
            concurrency,
            nesting: above.map_or(0, |it| it.nesting + u32::from(it.parent.is_some())),
            only: given.only,
            reporter: RefCell::new(match above {
                Some(parent) => parent.reporter(),
                None => TestsStream::create()?,
            }),
            runs_only_subtests: Cell::new(false),
            number_in_parent: above.map_or(0, |it| it.subtests.borrow().len() + 1),
            timeout: timeout.or_else(|| above.and_then(|it| it.timeout)),
            is_located: above.is_none() && js::to_boolean(&entry_file),
            entry_file,
            is_filtered_by_name: Cell::new(false),
            has_only_tests: Cell::new(false),
            diagnostics: RefCell::default(),
            controller: RefCell::new(new_controller()?),
            outer_signal: given.signal,
            abort_handler: OnceCell::new(),
            function: RefCell::new(function),
            mock: RefCell::default(),
            plan: RefCell::default(),
            expected_assertions: given.plan,
            is_cancelled: Cell::new(false),
            is_skipped: Cell::new(is_skipped),
            is_todo: Cell::new(is_on(&given.todo) || above.is_some_and(|it| it.is_todo.get())),
            started: Cell::new(None),
            ended: Cell::new(None),
            has_passed: Cell::new(false),
            error: RefCell::default(),
            reason: RefCell::new(reason.cloned().unwrap_or(Value::Null)),
            active_subtests: Cell::new(0),
            pending_subtests: RefCell::default(),
            ready_subtests: RefCell::default(),
            subtests: RefCell::default(),
            waiting_on: Cell::new(0),
            is_finished: Cell::new(false),
            is_built: Cell::new(false),
            hooks: RefCell::default(),
            number: Cell::new(0),
            reported_subtests: Cell::new(0),
            was_start_reported: Cell::new(false),
            is_filtered: Cell::new(false),
            is_silent: Cell::new(false),
            was_reported: Cell::new(false),
            parent,
        });
        test.scope
            .get_or_init(|| scope::context_of(Scope::Test(test.clone())));
        if test.parent.is_some() && test.harness.filters_by_name {
            test.filter_by_name()?;
        }
        if is_misplaced {
            let message = "'only' and 'runOnly' require the --test-only command-line option.";
            test.tell(message.into());
        }
        if !test.outer_signal.is_undefined() {
            let own = test.clone();
            let handler = js::native_closure("", move |_| {
                own.end_by_signal()?;
                Ok(Value::Undefined)
            });
            call!(
                &test.outer_signal,
                "addEventListener",
                "abort",
                handler.clone()
            );
            test.abort_handler.get_or_init(|| handler);
        }
        Ok(test)
    }

    /// The test above all others, which is itself if it has no parent.
    pub(super) fn root(self: &Rc<Self>) -> Rc<Self> {
        self.root.as_ref().unwrap_or(self).clone()
    }

    pub(super) fn harness(&self) -> Rc<Harness> {
        self.harness.clone()
    }

    pub(super) fn options(&self) -> &Options {
        &self.options
    }

    pub(super) fn reporter(&self) -> Rc<TestsStream> {
        self.reporter.borrow().clone()
    }

    pub(super) fn is_suite(&self) -> bool {
        matches!(self.kind, Kind::Suite(_))
    }

    pub(super) fn hook_kind(&self) -> Option<HookKind> {
        match &self.kind {
            Kind::Hook(hook) => Some(hook.kind),
            _ => None,
        }
    }

    /// The promise of a suite's function.
    pub(super) fn build_promise(&self) -> Option<Value> {
        match &self.kind {
            Kind::Suite(promise) => promise.get().cloned(),
            _ => None,
        }
    }

    fn type_name(&self) -> &'static str {
        match self.kind {
            Kind::Test => "test",
            Kind::Suite(_) => "suite",
            Kind::Hook(_) => "hook",
        }
    }

    pub(super) fn error(&self) -> Option<Value> {
        self.error.borrow().clone()
    }

    pub(super) fn signal(&self) -> Completion {
        Ok(get!(&*self.controller.borrow(), "signal"))
    }

    /// Whether a program without tests has hooks, which nothing else runs.
    pub(super) fn has_only_hooks(&self) -> bool {
        let hooks = self.hooks.borrow();
        self.subtests.borrow().is_empty() && !(hooks.before.is_empty() && hooks.after.is_empty())
    }

    /// Notes when it starts, unless it did already.
    pub(super) fn note_start(&self) {
        if self.started.get().is_none() {
            self.started.set(Some(Instant::now()));
        }
    }

    /// Notes that a test in it is one of the only ones to run.
    fn note_only(self: &Rc<Self>) {
        self.runs_only_subtests.set(true);
        if self.parent.is_some() && self.started.get().is_some() {
            return;
        }
        let mut next = Some(self);
        while let Some(test) = next.filter(|test| !test.has_only_tests.get()) {
            test.has_only_tests.set(true);
            next = test.parent.as_ref();
        }
    }

    fn about(&self) -> About<'_> {
        About {
            nesting: self.nesting,
            file: self.is_located.then_some(&self.entry_file),
        }
    }

    fn filter_by_name(self: &Rc<Self>) -> Completion<()> {
        let options = &self.options;
        let is_left_out = match &options.name_patterns {
            Some(patterns) if !self.matches(patterns)? => true,
            _ => match &options.skip_patterns {
                Some(patterns) => self.matches(patterns)?,
                None => false,
            },
        };
        self.is_filtered_by_name.set(is_left_out);
        if !is_left_out {
            let mut next = self.parent.as_ref();
            while let Some(test) = next.filter(|test| test.is_filtered_by_name.get()) {
                test.is_filtered_by_name.set(false);
                next = test.parent.as_ref();
            }
        }
        Ok(())
    }

    fn matches(&self, patterns: &[Value]) -> Completion<bool> {
        let full = self.name_with_ancestors()?;
        let names = [self.name.clone(), full.trim().into()];
        for pattern in patterns {
            for name in &names {
                if !matches!(call!(pattern, "exec", name.clone()), Value::Null) {
                    return Ok(true);
                }
            }
        }
        match &self.parent {
            Some(parent) => parent.matches(patterns),
            None => Ok(false),
        }
    }

    fn name_with_ancestors(&self) -> Completion<String> {
        let Some(parent) = &self.parent else {
            return Ok(String::new());
        };
        let above = parent.name_with_ancestors()?;
        Ok(format!("{above} {}", js::to_string(&self.name)?))
    }

    /// The names of the tests that it is in and its own.
    pub(super) fn full_name(self: &Rc<Self>) -> Completion {
        let mut name = self.name.clone();
        let mut next = self.parent.as_ref();
        while let Some(test) = next.filter(|test| test.parent.is_some()) {
            let above = js::to_string(&test.name)?;
            name = format!("{above} > {}", js::to_string(&name)?).into();
            next = test.parent.as_ref();
        }
        Ok(name)
    }

    pub(super) fn create_subtest(
        self: &Rc<Self>,
        is_suite: bool,
        given: Given,
    ) -> Completion<Rc<Self>> {
        let Given {
            name,
            mut options,
            mut function,
            keyword,
        } = given;
        if is_function(&name) {
            function = name.clone();
        } else if is_object(&name) {
            function = std::mem::replace(&mut options, name.clone());
        } else if is_function(&options) {
            function = options.clone();
        }
        // The root reports a test that comes too late for its own parent.
        let is_late = self.is_finished.get() || self.is_built.get();
        let parent = if is_late { self.root() } else { self.clone() };
        let all = plain([("fn", function), ("name", name)]);
        if is_object(&options) {
            js::copy_data_properties(&all, &options, &[])?;
        }
        if let Some(keyword) = keyword {
            all.define_value(keyword, true, Attributes::ALL);
        }
        let all = all.into();
        let kind = if is_suite {
            Kind::Suite(OnceCell::new())
        } else {
            Kind::Test
        };
        let (harness, shared) = (parent.harness.clone(), parent.options.clone());
        let file = parent.entry_file.clone();
        let test = Self::create(kind, Some(parent.clone()), harness, shared, &all, file)?;
        if let Kind::Suite(promise) = &test.kind {
            let skip = get!(&all, "skip");
            let options = &test.options;
            let has_both = options.name_patterns.is_some() && options.skip_patterns.is_some();
            if has_both && !js::to_boolean(&skip) {
                let own = get!(&all, "fn");
                if is_function(&own) {
                    test.function.replace(Some(own));
                }
                test.is_skipped.set(false);
            }
            let building = test.build()?;
            promise.get_or_init(|| building);
            test.function.replace(None);
        }
        if parent.waiting_on.get() == 0 {
            parent.waiting_on.set(test.number_in_parent);
        }
        if is_late {
            let message = "test could not be started because its parent finished";
            test.fail(test_failure(&message.into(), "parentAlreadyFinished")?);
        }
        parent.subtests.borrow_mut().push(test.clone());
        Ok(test)
    }

    pub(super) fn create_hook(
        self: &Rc<Self>,
        kind: HookKind,
        function: &Value,
        options: &Value,
    ) -> Completion<()> {
        let all = Object::create(None);
        js::copy_data_properties(&all, options, &[])?;
        // Hooks only have these of the options.
        let own = plain([
            ("fn", function.clone()),
            ("timeout", get!(&(&all).into(), "timeout")),
            ("signal", get!(&(&all).into(), "signal")),
        ]);
        let of = Kind::Hook(Hook {
            kind,
            of: self.clone(),
            context: RefCell::default(),
            outcome: RefCell::default(),
        });
        let (harness, shared) = (self.harness.clone(), self.options.clone());
        let hook = Self::create(of, None, harness, shared, &own.into(), Value::Undefined)?;
        if kind == HookKind::Before && self.started.get().is_some() {
            let running = hook.run_as_hook(self.run_argument()?)?;
            let (test, own) = (self.clone(), hook.clone());
            let note = js::native_closure("", move |_| {
                if let Some(error) = own.error() {
                    test.fail(error);
                }
                Ok(Value::Undefined)
            });
            call!(&running, "then", note);
        }
        let hooks = &mut *self.hooks.borrow_mut();
        if kind == HookKind::AfterEach {
            // Those of the test itself come before those of what it is in.
            hooks.after_each.insert(hooks.own_after_each, hook);
            hooks.own_after_each += 1;
        } else {
            hooks.of_mut(kind).push(hook);
        }
        Ok(())
    }

    fn inherit_hooks(&self) {
        let Some(parent) = &self.parent else { return };
        let above = parent.hooks.borrow();
        let own = &mut *self.hooks.borrow_mut();
        own.before_each
            .splice(0..0, above.before_each.iter().cloned());
        own.after_each.extend(above.after_each.iter().cloned());
    }

    /// Whether it has hooks of a kind.
    fn has_hooks(&self, kind: HookKind) -> bool {
        !self.hooks.borrow().of(kind).is_empty()
    }

    /// Aborts its signal.
    pub(super) fn abort(&self) -> Completion<()> {
        let controller = self.controller.borrow().clone();
        call!(&controller, "abort");
        Ok(())
    }

    /// Ends it since the signal of its options aborts.
    fn end_by_signal(&self) -> Completion<()> {
        let mut error = Value::Undefined;
        if !self.outer_signal.is_nullish() {
            error = get!(&self.outer_signal, "reason");
        }
        if !js::to_boolean(&error) {
            error = abort_error_saying("The test was aborted")?;
        }
        put!(&error, "failureType", ABORTED);
        self.cancel(Some(&error))
    }

    fn cancel(&self, error: Option<&Value>) -> Completion<()> {
        if self.ended.get().is_some() || self.error.borrow().is_some() {
            return Ok(());
        }
        let error = if let Some(error) = error {
            error.clone()
        } else {
            let message = "test did not finish before its parent and was cancelled";
            test_failure(&message.into(), CANCELLED_BY_PARENT)?
        };
        self.fail(error);
        self.is_cancelled.set(true);
        self.abort()
    }

    /// Whether a signal ended it before it started.
    fn should_abort(&self) -> Completion<bool> {
        let is_aborted = is!(&self.signal()?, "aborted")
            || (!self.outer_signal.is_nullish() && is!(&self.outer_signal, "aborted"));
        if is_aborted {
            self.end_by_signal()?;
        }
        Ok(is_aborted)
    }

    pub(super) fn fail(&self, error: Value) {
        if self.error.borrow().is_none() {
            self.has_passed.set(false);
            self.error.replace(Some(error));
        }
    }

    fn pass(&self) {
        if self.error.borrow().is_none() {
            self.has_passed.set(true);
        }
    }

    pub(super) fn skip(&self, reason: Value) {
        self.is_skipped.set(true);
        self.reason.replace(reason);
    }

    pub(super) fn todo(&self, reason: Value) {
        self.is_todo.set(true);
        self.reason.replace(reason);
    }

    /// Adds a message to its report.
    pub(super) fn tell(&self, message: Value) {
        self.diagnostics.borrow_mut().push(message);
    }

    fn apply_filters(&self) {
        // Errors are never left out.
        if self.error.borrow().is_some() {
            return;
        }
        if self.is_filtered_by_name.get() {
            self.is_filtered.set(true);
        } else if self.options.only
            && !js::to_boolean(&self.only)
            && !self.has_only_tests.get()
            && let Some(parent) = &self.parent
            && (parent.runs_only_subtests.get()
                || parent.has_only_tests.get()
                || is_false(&self.only))
        {
            self.is_filtered.set(true);
        }
    }

    fn has_concurrency(&self) -> bool {
        self.concurrency > f64::from(self.active_subtests.get())
    }

    /// Runs it, or has its parent do so once others have ended.
    pub(super) fn start(self: &Rc<Self>) -> Completion {
        let Some(parent) = &self.parent else {
            return self.run();
        };
        self.apply_filters();
        if self.is_filtered.get() {
            let silent = match SILENT.with_borrow(Clone::clone) {
                Some(silent) => silent,
                None => TestsStream::create()?,
            };
            SILENT.set(Some(silent.clone()));
            self.reporter.replace(silent);
        } else {
            self.take_number(parent);
        }
        let reporter = self.reporter();
        let kind = self.type_name();
        reporter.queue("test:enqueue", &self.about(), &self.name, kind)?;
        if self.harness.is_building.get() || !parent.has_concurrency() {
            let turn = Deferred::new();
            let promise = turn.promise();
            let pending = (self.clone(), turn);
            parent.pending_subtests.borrow_mut().push_back(pending);
            return Ok(promise);
        }
        reporter.queue("test:dequeue", &self.about(), &self.name, kind)?;
        self.run()
    }

    fn take_number(&self, parent: &Self) {
        let number = parent.reported_subtests.get() + 1;
        parent.reported_subtests.set(number);
        self.number.set(number);
    }

    fn process_pending_subtests(self: &Rc<Self>) -> Completion {
        let test = self.clone();
        js::async_function_start(|own| async move {
            while test.has_concurrency() {
                let next = test.pending_subtests.borrow_mut().pop_front();
                let Some((subtest, turn)) = next else { break };
                let about = subtest.about();
                let kind = test.type_name();
                let reporter = subtest.reporter();
                reporter.queue("test:dequeue", &about, &subtest.name, kind)?;
                own.await_value(subtest.run()?).await?;
                turn.resolve(Value::Undefined);
            }
            Ok(Value::Undefined)
        })
    }

    /// Reports the subtests that have ended, in their order, up to the first that hasn't.
    fn process_ready_subtests(self: &Rc<Self>, mut can_send: bool) -> Completion<()> {
        let start = self.waiting_on.get();
        let end = start + self.ready_subtests.borrow().len();
        for number in start..end {
            let subtest = self.ready_subtests.borrow().get(&number).cloned();
            let Some(subtest) = subtest else { break };
            can_send = can_send || self.is_clear_to_send();
            if !can_send {
                break;
            }
            subtest.finalize()?;
            self.ready_subtests.borrow_mut().remove(&number);
        }
        Ok(())
    }

    fn is_clear_to_send(&self) -> bool {
        self.parent.as_ref().is_none_or(|parent| {
            parent.waiting_on.get() == self.number_in_parent && parent.is_clear_to_send()
        })
    }

    /// Reports the test, which has ended and whose turn it is.
    fn finalize(self: &Rc<Self>) -> Completion<()> {
        self.process_ready_subtests(true)?;
        self.report()?;
        let Some(parent) = &self.parent else {
            return Ok(());
        };
        parent.waiting_on.set(parent.waiting_on.get() + 1);
        self.is_finished.set(true);
        // This gives `after` hooks a chance to close what keeps the process alive.
        let has_all_ended = parent.waiting_on.get() > parent.subtests.borrow().len();
        if parent.parent.is_none() && has_all_ended {
            parent.run_as_hook(Value::Undefined)?;
        }
        Ok(())
    }

    fn duration(&self) -> f64 {
        let (Some(started), Some(ended)) = (self.started.get(), self.ended.get()) else {
            return f64::NAN;
        };
        #[expect(clippy::cast_precision_loss, reason = "tests don't take years")]
        let nanoseconds = ended.saturating_duration_since(started).as_nanos() as f64;
        nanoseconds / 1_000_000.0
    }

    fn report_details(&self) -> (Object, Option<Directive>) {
        let reason = self.reason.borrow().clone();
        let directive = if self.is_skipped.get() {
            Some(Directive::Skip(reason))
        } else {
            self.is_todo.get().then_some(Directive::Todo(reason))
        };
        let details = plain([
            ("duration_ms", self.duration().into()),
            ("type", self.type_name().into()),
        ]);
        if !self.has_passed.get() {
            let error = self.error().unwrap_or(Value::Null);
            details.define_value("error", error, Attributes::ALL);
        }
        (details, directive)
    }

    fn count(&self) {
        let counters = &self.harness.counters;
        let add = |counter: &Cell<u32>| counter.set(counter.get() + 1);
        if self.nesting == 0 {
            add(&counters.top_level);
        }
        if self.is_suite() {
            add(&counters.suites);
            return;
        }
        if self.is_skipped.get() {
            add(&counters.skipped);
        } else if self.is_todo.get() {
            add(&counters.todo);
        } else {
            let has_passed = self.has_passed.get();
            add(if self.is_cancelled.get() {
                &counters.cancelled
            } else if has_passed {
                &counters.passed
            } else {
                &counters.failed
            });
            if self.is_cancelled.get() || !has_passed {
                self.harness.is_success.set(false);
            }
        }
        add(&counters.tests);
    }

    fn report(&self) -> Completion<()> {
        if self.is_silent.get() {
            return Ok(());
        }
        self.count();
        let (about, reporter) = (self.about(), self.reporter());
        let count = self.reported_subtests.get();
        let nesting = self.subtests.borrow().first().map(|first| first.nesting);
        match nesting {
            Some(nesting) if count > 0 => {
                let file = about.file;
                reporter.plan(&About { nesting, file }, count)?;
            }
            _ => self.report_start()?,
        }
        let kind = if self.has_passed.get() {
            "test:pass"
        } else {
            "test:fail"
        };
        let number = self.number.get().into();
        reporter.result(kind, &about, &number, &self.name, self.report_details())?;
        for message in self.diagnostics.borrow().iter() {
            reporter.diagnostic(&about, message.clone())?;
        }
        Ok(())
    }

    pub(super) fn report_start(&self) -> Completion<()> {
        let Some(parent) = &self.parent else {
            return Ok(());
        };
        if self.was_start_reported.replace(true) {
            return Ok(());
        }
        parent.report_start()?;
        self.reporter().start(&self.about(), &self.name)
    }

    /// Ends it, and what is left of the tests in it.
    pub(super) fn post_run(self: &Rc<Self>, pending: Option<&Value>) -> Completion<()> {
        if let Kind::Hook(hook) = &self.kind {
            return self.post_run_hook(hook);
        }
        if self.ended.get().is_none() {
            self.ended.set(Some(Instant::now()));
        }
        if self.started.get().is_none() {
            self.started.set(self.ended.get());
        }
        self.pending_subtests.borrow_mut().clear();
        let mut failed = 0;
        let subtests = self.subtests.borrow().clone();
        for subtest in subtests {
            if !subtest.is_finished.get() {
                subtest.cancel(pending)?;
                subtest.post_run(pending)?;
            }
            if !subtest.has_passed.get() && !subtest.is_todo.get() {
                failed += 1;
            }
        }
        if (self.has_passed.get() || self.parent.is_none()) && failed > 0 {
            let plural = if failed > 1 { "s" } else { "" };
            let message = format!("{failed} subtest{plural} failed");
            self.fail(test_failure(&message.into(), SUBTESTS_FAILED)?);
        }
        if let Some(handler) = self.abort_handler.get() {
            call!(
                &self.outer_signal,
                "removeEventListener",
                "abort",
                handler.clone()
            );
        }
        let mock = self.mock.borrow().clone();
        if let Some(mock) = mock {
            mock.reset()?;
        }
        let Some(parent) = &self.parent else {
            return self.report_all();
        };
        if !self.is_filtered.get() {
            let (details, directive) = self.report_details();
            details.define_value("passed", self.has_passed.get(), Attributes::ALL);
            if self.number.get() == 0 {
                self.take_number(parent);
            }
            let number = self.number.get().into();
            let result = (details, directive);
            let about = self.about();
            let reporter = self.reporter();
            reporter.result("test:complete", &about, &number, &self.name, result)?;
            parent
                .active_subtests
                .set(parent.active_subtests.get().saturating_sub(1));
        }
        let mut ready = parent.ready_subtests.borrow_mut();
        ready.insert(self.number_in_parent, self.clone());
        drop(ready);
        parent.process_ready_subtests(false)?;
        parent.process_pending_subtests()?;
        Ok(())
    }

    fn post_run_hook(&self, hook: &Hook) -> Completion<()> {
        // Nothing else tells of a failure in an `after` hook of the root's.
        let Some(error) = self.error() else {
            return Ok(());
        };
        if hook.of.parent.is_some() || hook.kind != HookKind::After {
            return Ok(());
        }
        if is_test_failure(&error) {
            put!(&error, "failureType", HOOK_FAILURE);
        }
        if self.ended.get().is_none() {
            self.ended.set(Some(Instant::now()));
        }
        let details = plain([("duration_ms", self.duration().into()), ("error", error)]);
        let about = About {
            nesting: 0,
            file: None,
        };
        let root = &hook.of;
        #[expect(clippy::cast_precision_loss, reason = "there aren't as many")]
        let number = (root.subtests.borrow().len() + 1) as f64;
        let name = &root.entry_file;
        let reporter = root.reporter();
        reporter.result("test:fail", &about, &number.into(), name, (details, None))
    }

    /// Ends the root's report.
    fn report_all(&self) -> Completion<()> {
        if self.was_reported.replace(true) {
            return Ok(());
        }
        let (about, reporter) = (self.about(), self.reporter());
        let counters = &self.harness.counters;
        reporter.plan(&about, counters.top_level.get())?;
        if let Some(snapshots) = &*self.harness.snapshots.borrow() {
            snapshots.write_files()?;
        }
        for message in self.diagnostics.borrow().iter() {
            reporter.diagnostic(&about, message.clone())?;
        }
        for (name, counter) in [
            ("tests", &counters.tests),
            ("suites", &counters.suites),
            ("pass", &counters.passed),
            ("fail", &counters.failed),
            ("cancelled", &counters.cancelled),
            ("skipped", &counters.skipped),
            ("todo", &counters.todo),
        ] {
            reporter.diagnostic(&about, format!("{name} {}", counter.get()).into())?;
        }
        let duration = self.duration();
        let shown = js::number_to_string(duration);
        reporter.diagnostic(&about, format!("duration_ms {shown}").into())?;
        let is_success = self.harness.is_success.get();
        reporter.end(about.file, is_success, counters.to_object(), duration)
    }
}

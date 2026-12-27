//! Running tests, hooks and suites.

use trioxide_ecma::{Abrupt, Coroutine, StatementCompletion, Throw};

use super::{
    CODE_FAILURE, Cell, Completion, Deferred, HOOK_FAILURE, HookKind, Instant, Kind, OnceCell, Rc,
    RefCell, Test, Value, call, context, get, is, is_function, is_test_failure, js, new_controller,
    promises, put, scope, set_timer, test_failure,
};
use crate::{events, test_runner::failure::TIMEOUT_FAILURE};

/// Something to race a test with, which ends when the test is aborted or takes too long.
struct Stop {
    promise: Value,
    listener: Value,
    timer: Option<Value>,
}

impl Stop {
    fn after(timeout: Option<f64>, signal: &Value) -> Completion<Self> {
        let stop = Deferred::new();
        let own = stop.clone();
        let resolve = js::native_closure("", move |call| {
            own.resolve(call.argument(0));
            Ok(Value::Undefined)
        });
        let listener = events::on_abort(signal, resolve)?;
        let Some(timeout) = timeout else {
            return Ok(Self {
                promise: stop.promise(),
                listener,
                timer: None,
            });
        };
        let own = stop.clone();
        let end = js::native_closure("", move |_| {
            own.resolve(Value::Undefined);
            Ok(Value::Undefined)
        });
        let timer = set_timer(end, timeout);
        let throw = js::native_closure("", move |_| {
            let shown = js::number_to_string(timeout);
            let message = format!("test timed out after {shown}ms");
            Err(Throw::new(test_failure(&message.into(), TIMEOUT_FAILURE)?))
        });
        Ok(Self {
            promise: call!(&stop.promise(), "then", throw),
            listener,
            timer: Some(timer),
        })
    }

    fn dispose(&self) -> Completion<()> {
        events::dispose(&self.listener)?;
        if let Some(timer) = &self.timer {
            js::clear_host_timer(timer);
        }
        Ok(())
    }
}

/// A callback for a test that takes one, and the promise of its call.
fn deferred_callback() -> (Value, Value) {
    let done = Deferred::new();
    let promise = done.promise();
    let calls = Cell::new(0);
    let callback = js::native_closure("callback", move |call| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            let message = "callback invoked multiple times".into();
            let kind = "multipleCallbackInvocations";
            return Err(Throw::new(test_failure(&message, kind)?));
        }
        if calls.get() == 1 {
            let error = call.borrowed(0);
            if js::to_boolean(error) {
                done.reject(error.clone());
            } else {
                done.resolve(Value::Undefined);
            }
        }
        Ok(Value::Undefined)
    });
    (promise, callback)
}

/// The value that was thrown.
fn thrown(abrupt: Abrupt) -> Value {
    match abrupt {
        Abrupt::Throw(error) => error,
        _ => Value::Undefined,
    }
}

impl Test {
    /// Calls a function with the test as what runs.
    fn call_in_scope(&self, function: &Value, this: &Value, arguments: &[Value]) -> Completion {
        let context = self.scope.get().cloned().unwrap_or_default();
        scope::run_in(&context, || js::call(function, this, arguments))
    }

    /// What its functions get as their argument.
    pub(super) fn run_argument(self: &Rc<Self>) -> Completion {
        match &self.kind {
            Kind::Test => context::of_test(self),
            Kind::Suite(_) => context::of_suite(self),
            Kind::Hook(hook) => Ok(hook.context.borrow().clone()),
        }
    }

    pub(in crate::test_runner) fn run(self: &Rc<Self>) -> Completion {
        if self.is_filtered.get() {
            return self.run_filtered();
        }
        match &self.kind {
            Kind::Suite(promise) => self.run_suite(promise.get().cloned().unwrap_or_default()),
            _ => self.run_test(),
        }
    }

    /// Ends a test that is left out.
    fn run_filtered(self: &Rc<Self>) -> Completion {
        self.pass();
        self.subtests.borrow_mut().clear();
        self.is_silent.set(true);
        let queue = js::host_global_at(js::site!("queueMicrotask"))?;
        let own = self.clone();
        let end = js::native_closure("", move |_| {
            own.post_run(None)?;
            Ok(Value::Undefined)
        });
        js::call(&queue, &Value::Undefined, &[end])?;
        promises::resolved(Value::Undefined)
    }

    /// Runs the hooks of a kind, one after another.
    fn run_hooks(self: &Rc<Self>, kind: HookKind, context: Value) -> Completion {
        let test = self.clone();
        js::async_function_start(|own| async move {
            let outcome: StatementCompletion = async {
                let mut index = 0;
                loop {
                    let hook = test.hooks.borrow().of(kind).get(index).cloned();
                    let Some(hook) = hook else { return Ok(()) };
                    own.await_value(hook.run_as_hook(context.clone())?).await?;
                    if let Some(error) = hook.error() {
                        return Err(Abrupt::Throw(error));
                    }
                    index += 1;
                }
            }
            .await;
            let Err(abrupt) = outcome else {
                return Ok(Value::Undefined);
            };
            let mut error = thrown(abrupt);
            let message = format!("failed running {} hook", kind.name());
            let failure = test_failure(&message.into(), HOOK_FAILURE)?;
            if is_test_failure(&error) {
                error = get!(&error, "cause");
            }
            put!(&failure, "cause", error);
            Err(Abrupt::Throw(failure))
        })
    }

    /// Runs a hook for a test, whose argument it gets.
    pub(super) fn run_as_hook(self: &Rc<Self>, context: Value) -> Completion {
        let Kind::Hook(hook) = &self.kind else {
            return self.run();
        };
        let runs_once = matches!(hook.kind, HookKind::Before | HookKind::After);
        if let Some(outcome) = hook.outcome.borrow().clone() {
            return Ok(outcome);
        }
        let is_aborted = !self.outer_signal.is_nullish() && is!(&self.outer_signal, "aborted");
        if self.error.borrow().is_some() && !is_aborted {
            self.has_passed.set(false);
            self.error.replace(None);
            self.abort()?;
            self.controller.replace(new_controller()?);
        }
        hook.context.replace(context);
        let outcome = self.run_test()?;
        if runs_once {
            hook.outcome.replace(Some(outcome.clone()));
        }
        Ok(outcome)
    }

    /// Calls the test, and returns what tells when it has ended.
    fn call_function(&self, context: &Value) -> Completion {
        let Some(function) = self.function.borrow().clone() else {
            return promises::resolved(Value::Undefined);
        };
        let length = get!(&function, "length");
        if !js::is_strictly_equal(&length, 2.0) {
            let result = self.call_in_scope(&function, context, std::slice::from_ref(context))?;
            return promises::resolved(result);
        }
        // It takes a callback, as in Node's older style.
        let (promise, callback) = deferred_callback();
        let result = self.call_in_scope(&function, context, &[context.clone(), callback])?;
        if js::object_kind(&result) != Some("Promise") {
            return Ok(promise);
        }
        let message = "passed a callback but also returned a Promise".into();
        self.fail(test_failure(&message, "callbackAndPromisePresent")?);
        Ok(result)
    }

    /// Runs its `after` hooks.
    fn run_after(self: &Rc<Self>, context: &Value) -> Completion {
        let (test, context) = (self.clone(), context.clone());
        js::async_function_start(|own| async move {
            if test.has_hooks(HookKind::After) {
                own.await_value(test.run_hooks(HookKind::After, context)?)
                    .await?;
            }
            Ok(Value::Undefined)
        })
    }

    /// Runs the `afterEach` hooks for it, once.
    fn run_after_each(
        self: &Rc<Self>,
        context: &Value,
        done: &RefCell<Option<Value>>,
    ) -> Completion {
        if let Some(done) = done.borrow().clone() {
            return Ok(done);
        }
        let (test, context) = (self.clone(), context.clone());
        let running = js::async_function_start(|own| async move {
            if let Some(parent) = &test.parent
                && parent.has_hooks(HookKind::AfterEach)
                && !test.is_skipped.get()
            {
                own.await_value(parent.run_hooks(HookKind::AfterEach, context)?)
                    .await?;
            }
            Ok(Value::Undefined)
        })?;
        done.replace(Some(running.clone()));
        Ok(running)
    }

    /// Runs the test with the hooks around it.
    async fn go_through(
        self: &Rc<Self>,
        own: &Coroutine,
        context: &Value,
        stop: &OnceCell<Stop>,
        after_each: &RefCell<Option<Value>>,
    ) -> StatementCompletion {
        if let Some(parent) = &self.parent {
            if parent.has_hooks(HookKind::Before) {
                let argument = parent.run_argument()?;
                own.await_value(parent.run_hooks(HookKind::Before, argument)?)
                    .await?;
            }
            if parent.has_hooks(HookKind::BeforeEach) && !self.is_skipped.get() {
                let running = parent.run_hooks(HookKind::BeforeEach, context.clone())?;
                own.await_value(running).await?;
            }
        }
        let made = Stop::after(self.timeout, &self.signal()?)?;
        let ending = made.promise.clone();
        stop.get_or_init(|| made);
        let running = self.call_function(context)?;
        own.await_value(promises::race(running, ending.clone())?)
            .await?;
        self.should_abort()?;
        let plan = self.plan.borrow().clone();
        if let Some(plan) = plan
            && let Some(more) = plan.check()?
        {
            own.await_value(promises::race(more, ending)?).await?;
        }
        self.pass();
        own.await_value(self.run_after_each(context, after_each)?)
            .await?;
        own.await_value(self.run_after(context)?).await?;
        Ok(())
    }

    fn run_test(self: &Rc<Self>) -> Completion {
        let test = self.clone();
        js::async_function_start(|own| async move {
            if let Some(parent) = &test.parent {
                parent.active_subtests.set(parent.active_subtests.get() + 1);
                test.inherit_hooks();
            }
            test.note_start();
            if test.should_abort()? {
                test.post_run(None)?;
                return Ok(Value::Undefined);
            }
            let context = test.run_argument()?;
            if test.plan.borrow().is_none() && js::to_boolean(&test.expected_assertions) {
                call!(&context, "plan", test.expected_assertions.clone());
            }
            let (stop, after_each) = (OnceCell::new(), RefCell::default());
            let outcome = test.go_through(&own, &context, &stop, &after_each).await;
            if let Err(abrupt) = outcome {
                let error = thrown(abrupt);
                if !is_test_failure(&error) {
                    test.fail(test_failure(&error, CODE_FAILURE)?);
                } else if js::is_text(&get!(&error, "failureType"), TIMEOUT_FAILURE) {
                    test.cancel(Some(&error))?;
                } else {
                    test.fail(error);
                }
                // The test has failed already, so what these throw doesn't matter.
                if let Ok(running) = test.run_after_each(&context, &after_each) {
                    let _ = own.await_value(running).await;
                }
                if let Ok(running) = test.run_after(&context) {
                    let _ = own.await_value(running).await;
                }
            }
            if let Some(stop) = stop.get() {
                stop.dispose()?;
            }
            // Hooks run again for other tests, and the root is never aborted.
            if test.parent.is_some() {
                test.abort()?;
            }
            // The root ends when the process does, to hear of what tests leave behind.
            if test.parent.is_some() || test.hook_kind().is_some() {
                test.post_run(None)?;
            } else if test.options.forces_exit {
                own.await_value(test.exit()?).await?;
            }
            Ok(Value::Undefined)
        })
    }

    /// Ends the process once the reporters have written everything.
    fn exit(self: &Rc<Self>) -> Completion {
        let test = self.clone();
        js::async_function_start(|own| async move {
            let destinations = test.options.destinations.borrow().clone();
            let mut closed = Vec::with_capacity(destinations.len());
            for destination in destinations {
                let done = Deferred::new();
                closed.push(done.promise());
                let stream = destination.clone();
                let close = js::native_closure("", move |_| {
                    let done = done.clone();
                    let resolve = js::native_closure("", move |_| {
                        done.resolve(Value::Undefined);
                        Ok(Value::Undefined)
                    });
                    if !is!(&stream, "closed") && is_function(&get!(&stream, "close")) {
                        call!(&stream, "close", resolve);
                    } else {
                        js::call(&resolve, &Value::Undefined, &[])?;
                    }
                    Ok(Value::Undefined)
                });
                call!(&destination, "on", "unpipe", close);
            }
            let tear_down = test.harness.tear_down.borrow().clone();
            js::call(&tear_down, &Value::Undefined, &[])?;
            own.await_value(promises::all(closed)?).await?;
            call!(&crate::common::process()?, "exit");
            Ok(Value::Undefined)
        })
    }

    /// Calls the function of a suite, which adds its tests.
    pub(super) fn build(self: &Rc<Self>) -> Completion {
        let test = self.clone();
        js::async_function_start(|own| async move {
            let outcome: Completion<()> = async {
                let context = test.run_argument()?;
                let function = test.function.borrow().clone();
                let result = match function {
                    Some(function) => {
                        test.call_in_scope(&function, &context, std::slice::from_ref(&context))?
                    }
                    None => Value::Undefined,
                };
                own.await_value(result).await?;
                Ok(())
            }
            .await;
            if let Err(error) = outcome {
                test.fail(test_failure(&error.into_value(), CODE_FAILURE)?);
            }
            test.is_built.set(true);
            Ok(Value::Undefined)
        })
    }

    fn run_suite(self: &Rc<Self>, building: Value) -> Completion {
        let test = self.clone();
        js::async_function_start(|own| async move {
            test.inherit_hooks();
            let context = test.run_argument()?;
            let (stop, after) = (OnceCell::new(), RefCell::new(None));
            let run_after = || -> Completion {
                if let Some(done) = after.borrow().clone() {
                    return Ok(done);
                }
                let running = test.run_hooks(HookKind::After, context.clone())?;
                after.replace(Some(running.clone()));
                Ok(running)
            };
            let outcome: StatementCompletion<bool> = async {
                let parent = test.parent.as_ref();
                if let Some(parent) = parent {
                    parent.active_subtests.set(parent.active_subtests.get() + 1);
                }
                own.await_value(building).await?;
                test.started.set(Some(Instant::now()));
                if test.should_abort()? {
                    test.subtests.borrow_mut().clear();
                    test.post_run(None)?;
                    return Ok(false);
                }
                if let Some(parent) = parent.filter(|it| it.has_hooks(HookKind::Before)) {
                    let argument = parent.run_argument()?;
                    own.await_value(parent.run_hooks(HookKind::Before, argument)?)
                        .await?;
                }
                own.await_value(test.run_hooks(HookKind::Before, context.clone())?)
                    .await?;
                let made = Stop::after(test.timeout, &test.signal()?)?;
                let ending = made.promise.clone();
                stop.get_or_init(|| made);
                let mut subtests = Vec::new();
                if !test.is_skipped.get() && test.error.borrow().is_none() {
                    subtests.clone_from(&test.subtests.borrow());
                }
                let running = subtests.iter().map(Self::start);
                let running = promises::all(running.collect::<Completion<Vec<_>>>()?)?;
                own.await_value(promises::race(running, ending)?).await?;
                own.await_value(run_after()?).await?;
                test.pass();
                Ok(true)
            }
            .await;
            let is_left = match outcome {
                Ok(is_left) => is_left,
                Err(abrupt) => {
                    if let Ok(running) = run_after() {
                        let _ = own.await_value(running).await;
                    }
                    let error = thrown(abrupt);
                    test.fail(if is_test_failure(&error) {
                        error
                    } else {
                        test_failure(&error, CODE_FAILURE)?
                    });
                    true
                }
            };
            if let Some(stop) = stop.get() {
                stop.dispose()?;
            }
            if is_left {
                test.post_run(None)?;
            }
            Ok(Value::Undefined)
        })
    }
}

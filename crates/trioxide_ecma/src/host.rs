//! The host: what Node provides around the language. The event loop, timers, `console` and
//! the parts of `process` programs commonly use.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{BTreeSet, VecDeque},
    io::{IsTerminal, Write as _, stderr, stdout},
    process::ExitCode,
    rc::Rc,
    sync::{Mutex, PoisonError, mpsc},
    thread::JoinHandle,
    time::Duration,
};

use rustc_hash::FxHashMap;

use crate::{
    Attributes, Boolean, Call, Completion, Coroutine, Object, PrivateElement, PrivateName,
    StatementCompletion, Symbol, Throw, Value, bind_async_context, call,
    clock::Instant,
    context, create_array_from_list, error, get_v_at, hooks,
    inspect::inspect,
    lasting,
    promise::{run_jobs, take_handled_late, take_unhandled_rejection},
    realm::{Intrinsics, intrinsics},
    replicas, site, thread, to_number, to_string,
};

mod embedded;

pub(crate) use embedded::embedded;
pub use embedded::{Embedder, embed, enter, run_timer};

/// Stack space for the program: far more than calls can use (`heap::FULL`), as not everything that
/// recurses checks that. Only what is used is ever backed by memory.
const STACK_SIZE: usize = 1 << 30;

type Task = Box<dyn FnOnce() -> Completion>;

/// The timers that are set, in the order they are due.
#[derive(Default)]
struct Timers {
    /// When each is due, a number that orders those due at the same time, and its id.
    queue: BTreeSet<(u64, u64, u64)>,
    by_id: FxHashMap<u64, Timer>,
    /// How many of them keep the program running.
    referenced: usize,
}

struct Timer {
    due: u64,
    order: u64,
    is_referenced: bool,
    object: Object,
}

impl Timers {
    /// Sets a timer that isn't set.
    fn insert(&mut self, id: u64, timer: Timer) {
        self.queue.insert((timer.due, timer.order, id));
        self.referenced += usize::from(timer.is_referenced);
        self.by_id.insert(id, timer);
    }

    #[must_use = "it must be dropped after the borrow, since its callback can own anything"]
    fn take(&mut self, id: u64) -> Option<Timer> {
        let timer = self.by_id.remove(&id)?;
        self.queue.remove(&(timer.due, timer.order, id));
        self.referenced -= usize::from(timer.is_referenced);
        Some(timer)
    }

    fn next(&self) -> Option<(u64, u64)> {
        self.queue.first().map(|&(due, _, id)| (due, id))
    }
}

/// What a timer object knows about itself: a timer that ran, or that was refreshed, can be set
/// again.
struct TimerFields {
    id: PrivateName,
    /// An array of the callback and its arguments, or `undefined` once cleared.
    call: PrivateName,
    delay: PrivateName,
    repeats: PrivateName,
    is_referenced: PrivateName,
}

/// Something outside the language that makes things happen while the program waits: sockets,
/// say. Its events are the tasks it passes to [`queue_event`].
pub trait EventSource {
    /// Whether it may still make something happen, which keeps the program running.
    fn is_active(&self) -> bool;
    /// Lets it work until it has queued an event, or for at most `timeout`. Called without a
    /// timeout only while something keeps the program running.
    fn wait(&self, timeout: Option<Duration>);
}

#[derive(Default)]
struct EventLoop {
    timers: RefCell<Timers>,
    immediates: RefCell<VecDeque<(u64, Task)>>,
    ticks: RefCell<VecDeque<Task>>,
    source: RefCell<Option<Rc<dyn EventSource>>>,
    events: RefCell<VecDeque<Task>>,
    /// How many of the events in the queue don't keep the program running.
    background_events: Cell<usize>,
    /// What runs at the end of a turn, last in first out as in libuv.
    closing: RefCell<Vec<Task>>,
    /// How many things keep the program running without anything to wait for.
    holds: Cell<usize>,
    /// The time this turn of the loop started.
    now: Cell<u64>,
    next_id: Cell<u64>,
    times: Cell<LoopTimes>,
}

/// What an event loop has done, for `node:perf_hooks`. Times are in milliseconds since the program
/// started.
#[derive(Debug, Clone, Copy, Default)]
pub struct LoopTimes {
    /// When it started.
    pub start: Option<f64>,
    /// When it ended.
    pub exit: Option<f64>,
    /// How long it has waited for something to happen.
    pub idle: f64,
    /// How many turns it took.
    pub turns: u64,
    /// How many events came.
    pub events: u64,
    /// How many of them it didn't have to wait for.
    pub waiting_events: u64,
}

thread_local! {
    static LOOP: EventLoop = EventLoop::default();
    static START: Instant = Instant::now();
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static FIELDS: TimerFields = TimerFields {
        id: PrivateName::new("id"),
        call: PrivateName::new("call"),
        delay: PrivateName::new("delay"),
        repeats: PrivateName::new("repeats"),
        is_referenced: PrivateName::new("isReferenced"),
    };
    /// Where to send the exit code of the program that runs on this thread.
    /// Emits an event of `process`, with whether something listened, once `node:process` is there.
    static PROCESS_EVENTS: RefCell<Value> = const { RefCell::new(Value::Undefined) };
    static IS_EXITING: Cell<bool> = const { Cell::new(false) };
    static BEGINS_WITH_TICKS: Cell<bool> = const { Cell::new(false) };
    static EXIT: OnceCell<mpsc::Sender<i32>> = const { OnceCell::new() };
}

/// Runs a program to its end: evaluates its modules, then its event loop.
pub fn run<F>(program: impl FnOnce(Coroutine) -> F + Send + 'static) -> ExitCode
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    let (sender, exited) = mpsc::channel();
    let program = move || {
        EXIT.with(|exit| exit.set(sender)).expect("a new thread");
        finish(run_to_end(program));
    };
    drop(spawn::<()>(program).expect("a thread can be started"));
    match exited.recv() {
        Ok(code) => end(code),
        Err(_) => ExitCode::from(70),
    }
}

/// Starts a thread with enough stack for a program.
pub(crate) fn spawn<T: Send + 'static>(
    run: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<JoinHandle<T>> {
    std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(run)
}

/// Runs a program on this thread, which is new, and returns its exit code.
pub(crate) fn run_to_end<F>(program: impl FnOnce(Coroutine) -> F + 'static) -> i32
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    START.with(|_| ());
    crate::heap::set_stack_start();
    let finished = crate::async_function_start(program);
    run_event_loop();
    while !thread::is_stopping() && tell_process("beforeExit", &[exit_code().into()]) {
        run_microtasks();
        if waits_for().is_none() {
            break;
        }
        take_turns();
    }
    if thread::is_stopping() {
        return 1;
    }
    if let Ok(Value::Object(promise)) = finished
        && crate::promise::is_pending(&promise)
    {
        write_error("Warning: Detected unsettled top-level await");
        return tell_exit(13);
    }
    tell_exit(exit_code())
}

/// Lets `process` emit events that only the runtime knows of: `emit(name, arguments)` says whether
/// something listened.
pub fn set_process_events(emit: Value) {
    PROCESS_EVENTS.set(emit);
}

fn tell_process(event: &str, arguments: &[Value]) -> bool {
    let emit = PROCESS_EVENTS.with_borrow(Clone::clone);
    if emit.is_undefined() {
        return false;
    }
    let arguments = create_array_from_list(arguments.iter().cloned()).into();
    match call(&emit, &Value::Undefined, &[event.into(), arguments]) {
        Ok(is_heard) => crate::to_boolean(&is_heard),
        // As in Node, an error in a listener for errors ends the program.
        Err(throw) => {
            PROCESS_EVENTS.set(Value::Undefined);
            report_uncaught(&throw);
            true
        }
    }
}

/// Emits `exit`, once. Returns the code to exit with, which a listener can change.
fn tell_exit(code: i32) -> i32 {
    if IS_EXITING.replace(true) || !tell_process("exit", &[code.into()]) {
        return code;
    }
    match process_exit_code() {
        Value::Undefined => code,
        changed => crate::to_int32(&changed).unwrap_or(code),
    }
}

fn process_exit_code() -> Value {
    let process =
        get_v_at(&intrinsics().host_global().into(), site!("process")).unwrap_or_default();
    get_v_at(&process, site!("exitCode")).unwrap_or_default()
}

fn exit_code() -> i32 {
    crate::to_int32(&process_exit_code()).unwrap_or(0)
}

/// Ends the process from its main thread, or only this thread if it is a worker. This thread's
/// objects are never dropped, which would only take time, unless other threads go on.
pub(crate) fn exit(code: i32) -> ! {
    flush();
    if thread::with_owner(|owner| owner.end(code)).is_some() {
        tear_down();
        // SAFETY: the thread runs no more code.
        drop(unsafe { lasting::take() });
        loop {
            std::thread::park();
        }
    }
    let is_sent = EXIT.with(|exit| exit.get().is_some_and(|exit| exit.send(code).is_ok()));
    if !is_sent {
        end(code);
    }
    loop {
        std::thread::park();
    }
}

/// Ends the program on this thread, and the process unless copies of the program go on.
pub(crate) fn finish(code: i32) -> ! {
    flush();
    if let Some(code) = replicas::leave(code) {
        exit(code);
    }
    loop {
        std::thread::park();
    }
}

static EXIT_ACTION: Mutex<Option<fn()>> = Mutex::new(None);

/// What to do last, whatever ends the program.
pub fn set_exit_action(action: fn()) {
    let mut own = EXIT_ACTION.lock().unwrap_or_else(PoisonError::into_inner);
    *own = Some(action);
}

fn end(code: i32) -> ! {
    let action = EXIT_ACTION.lock().ok().and_then(|own| *own);
    if let Some(action) = action {
        action();
    }
    std::process::exit(code)
}

/// Frees what a worker leaves behind.
pub(crate) fn tear_down() {
    crate::builtins::forget_waiters();
    clear_queues();
    crate::realm::tear_down();
}

/// Forgets everything that was still to happen.
fn clear_queues() {
    crate::promise::clear_jobs();
    LOOP.with(|own| {
        drop(own.timers.take());
        drop(own.immediates.take());
        drop(own.ticks.take());
        drop(own.events.take());
        own.background_events.set(0);
        drop(own.closing.take());
    });
}

/// Reports an error nothing caught, and stops the program as Node does. In a worker, its event
/// loop has nothing left to do then, so this is only for code that the loop calls.
pub(crate) fn report_uncaught(throw: &Throw) {
    let value = throw.value();
    context::enter_thrower();
    if tell_process("uncaughtException", std::slice::from_ref(value)) {
        hooks::tell_thrown();
        return;
    }
    if embedded(|embedder| embedder.report(value)).is_some() {
        return;
    }
    if thread::with_owner(|owner| {
        flush();
        owner.fail(value);
    })
    .is_some()
    {
        clear_queues();
        thread::inbox().stop();
        return;
    }
    replicas::hear_replica();
    let is_error = matches!(value, Value::Object(object) if object.is_error());
    let shown = inspect(value);
    write_error(&if is_error {
        format!("Uncaught:\n{shown}\n\nCompiled with trioxide")
    } else {
        format!("Uncaught {shown}\n(Use an Error to see where it was thrown)")
    });
    exit(tell_exit(1))
}

pub(crate) fn write_error(text: &str) {
    write_error_bytes(format!("{text}\n").as_bytes());
}

fn write_error_bytes(bytes: &[u8]) {
    if replicas::is_silent() {
        return;
    }
    flush();
    if embedded(|embedder| embedder.write(true, bytes)).is_none()
        && thread::with_owner(|owner| owner.write(true, bytes.to_vec())).is_none()
    {
        let _ = stderr().write_all(bytes);
    }
}

/// Writes to the standard output, or to that for errors.
pub fn write_standard(is_error: bool, bytes: &[u8]) {
    if is_error {
        write_error_bytes(bytes);
    } else {
        write_output(bytes);
    }
}

fn write_output(bytes: &[u8]) {
    if replicas::is_silent() {
        return;
    }
    let is_long = OUTPUT.with_borrow_mut(|output| {
        output.extend_from_slice(bytes);
        output.len() > 1 << 14
    });
    if is_long {
        flush();
    }
}

/// Writes what `console` and `process.stdout` hold back, before something else writes there.
pub fn flush_output() {
    flush();
}

pub(crate) fn flush() {
    OUTPUT.with_borrow_mut(|output| {
        if output.is_empty() {
            return;
        }
        if embedded(|embedder| embedder.write(false, output)).is_some() {
            output.clear();
            return;
        }
        if thread::with_owner(|owner| owner.write(false, std::mem::take(output))).is_some() {
            return;
        }
        let mut stdout = stdout().lock();
        let _ = stdout.write_all(output);
        let _ = stdout.flush();
        output.clear();
    });
}

/// Runs `process.nextTick` callbacks and jobs until there are none, then checks for unhandled
/// rejections.
fn run_microtasks() {
    loop {
        while let Some(tick) = LOOP.with(|own| own.ticks.borrow_mut().pop_front()) {
            run_task(tick);
        }
        run_jobs();
        if LOOP.with(|own| own.ticks.borrow().is_empty()) {
            break;
        }
    }
    let mut is_heard = false;
    for promise in take_handled_late() {
        is_heard |= tell_process("rejectionHandled", &[promise.into()]);
        context::clear();
    }
    while let Some((promise, throw, context)) = take_unhandled_rejection() {
        is_heard = true;
        drop(crate::set_async_context(context));
        let arguments = [throw.value().clone(), promise.into()];
        if tell_process("unhandledRejection", &arguments) {
            context::clear();
            continue;
        }
        report_uncaught(&match throw.value() {
            Value::Object(reason) if reason.is_error() => throw,
            reason if thread::with_owner(|_| ()).is_some() => rejection_error(reason),
            _ => throw,
        });
        context::clear();
    }
    if is_heard {
        run_microtasks();
    }
}

/// What a worker's parent hears of a rejection with something that isn't an error.
fn rejection_error(reason: &Value) -> Throw {
    let message = format!(
        "This error originated either by throwing inside of an async function without a catch \
         block, or by rejecting a promise which was not handled with .catch(). The promise \
         rejected with the reason \"{}\".",
        inspect(reason)
    );
    let throw = crate::builtins::dom_exception::plain_error("ERR_UNHANDLED_REJECTION", &message);
    if let Value::Object(error) = throw.value() {
        let name = "UnhandledPromiseRejection";
        error.define("name", name.into(), Attributes::HIDDEN);
    }
    throw
}

/// Runs a task at once as the event loop does, with the jobs and ticks that it causes. For what the
/// event loop called itself, when that has several things to tell the program.
pub fn run_now(task: impl FnOnce() -> Completion + 'static) {
    run_task(Box::new(task));
    run_microtasks();
}

fn run_task(task: Task) {
    if let Err(throw) = task() {
        report_uncaught(&throw);
    }
    context::clear();
    context::forget_thrower();
}

fn elapsed() -> u64 {
    START.with(|start| u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX))
}

/// Has `process.nextTick` callbacks of the program's start run before its jobs. They do in Node if
/// the program is a `CommonJS` module, while ES modules are themselves run by a job.
pub fn begin_with_ticks() {
    BEGINS_WITH_TICKS.set(true);
}

fn run_event_loop() {
    if !BEGINS_WITH_TICKS.get() {
        run_jobs();
    }
    run_microtasks();
    update_times(|times| times.start = Some(now()));
    thread::note_waiting(false);
    take_turns();
    update_times(|times| times.exit = Some(now()));
}

fn take_turns() {
    loop {
        update_times(|times| times.turns += 1);
        LOOP.with(|own| own.now.set(elapsed()));
        while let Some(timer) = next_due_timer() {
            run_task(timer);
            run_microtasks();
        }
        if thread::is_stopping() || !wait_for_events() || thread::is_stopping() {
            return;
        }
        run_waiting_tasks();
        if thread::is_stopping() {
            return;
        }
    }
}

/// Runs what waits for this turn, until the thread is to stop. Events that these cause wait for the
/// next turn, so that they can't keep timers from running.
fn run_waiting_tasks() {
    for _ in 0..LOOP.with(|own| own.events.borrow().len()) {
        let Some(event) = LOOP.with(|own| own.events.borrow_mut().pop_front()) else {
            break;
        };
        run_task(event);
        run_microtasks();
        if thread::is_stopping() {
            return;
        }
    }
    let immediates = LOOP.with(|own| own.immediates.take());
    for (_, immediate) in immediates {
        run_task(immediate);
        run_microtasks();
        if thread::is_stopping() {
            return;
        }
    }
    let closing = LOOP.with(|own| own.closing.take());
    hooks::tell_ended();
    for task in closing.into_iter().rev() {
        run_task(task);
        run_microtasks();
    }
}

fn update_times(update: impl FnOnce(&mut LoopTimes)) {
    LOOP.with(|own| {
        let mut times = own.times.get();
        update(&mut times);
        own.times.set(times);
    });
}

/// Waits until there is something to do, or says that nothing is left.
fn wait_for_events() -> bool {
    let Some((is_ready, next, source)) = waits_for() else {
        return false;
    };
    let timeout = if is_ready {
        Some(Duration::ZERO)
    } else {
        next.map(|next| Duration::from_millis(next.saturating_sub(elapsed())))
    };
    let waits_from = (timeout != Some(Duration::ZERO)).then(|| {
        flush();
        thread::note_waiting(true);
        Instant::now()
    });
    let can_be_woken = thread::has_inbox();
    match (source, timeout) {
        (Some(source), timeout) => source.wait(timeout),
        (None, Some(timeout)) if can_be_woken && !timeout.is_zero() => {
            std::thread::park_timeout(timeout);
        }
        (None, None) if can_be_woken => std::thread::park(),
        (None, Some(timeout)) if !timeout.is_zero() => std::thread::sleep(timeout),
        (None, Some(_)) => {}
        // Only something that never happens is left, as for a port nobody closes.
        (None, None) => loop {
            std::thread::park();
        },
    }
    if waits_from.is_some() {
        thread::note_waiting(false);
    }
    receive_tasks();
    let events = LOOP.with(|own| own.events.borrow().len()) as u64;
    update_times(|times| {
        times.events += events;
        match waits_from {
            Some(from) => times.idle += from.elapsed().as_secs_f64() * 1000.0,
            None => times.waiting_events += events,
        }
    });
    true
}

/// What [`waits_for`] finds.
type Wait = (bool, Option<u64>, Option<Rc<dyn EventSource>>);

/// Whether there is something to do at once, when the next timer is due, and what else to wait
/// for. `None` if nothing is left.
fn waits_for() -> Option<Wait> {
    receive_tasks();
    LOOP.with(|own| {
        let timers = own.timers.borrow();
        let next = timers.next().map(|(due, _)| due);
        let source = own.source.borrow().clone();
        let has_tasks = !own.immediates.borrow().is_empty() || !own.closing.borrow().is_empty();
        let is_ready = has_tasks || has_events();
        let is_alive = has_tasks
            || own.events.borrow().len() > own.background_events.get()
            || own.holds.get() > 0
            || timers.referenced > 0
            || source.as_ref().is_some_and(|source| source.is_active());
        is_alive.then_some((is_ready, next, source))
    })
}

/// Queues what other threads asked for. Only what a thread waits for keeps it running, not that
/// something came.
fn receive_tasks() {
    for task in thread::take_tasks() {
        queue_background_event(task);
    }
}

/// Sets what the event loop waits for besides timers.
pub fn set_event_source(source: Rc<dyn EventSource>) {
    LOOP.with(|own| own.source.replace(Some(source)));
}

/// Queues a task for the event loop's next turn. Jobs run after it, as after a timer.
pub fn queue_event(task: impl FnOnce() -> Completion + 'static) {
    LOOP.with(|own| own.events.borrow_mut().push_back(Box::new(task)));
}

/// Like [`queue_event`], but the program may end before the task ran.
pub fn queue_background_event(task: impl FnOnce() -> Completion + 'static) {
    LOOP.with(|own| own.background_events.update(|count| count + 1));
    queue_event(move || {
        LOOP.with(|own| own.background_events.update(|count| count - 1));
        task()
    });
}

/// Queues a task for the end of this turn of the event loop, where things that were closed say
/// so.
pub fn queue_closing(task: impl FnOnce() -> Completion + 'static) {
    LOOP.with(|own| own.closing.borrow_mut().push(Box::new(task)));
}

/// Keeps the program running, until it is called once with `false` for each time with `true`.
pub fn keep_running(is_running: bool) {
    LOOP.with(|own| {
        own.holds.update(|count| {
            if is_running {
                count + 1
            } else {
                count.saturating_sub(1)
            }
        });
    });
}

/// Whether tasks passed to [`queue_event`] are waiting to run.
pub fn has_events() -> bool {
    receive_tasks();
    LOOP.with(|own| !own.events.borrow().is_empty())
}

/// Takes the next timer that is due, and sets it again if it repeats.
fn next_due_timer() -> Option<Task> {
    let timer = LOOP.with(|own| {
        let mut timers = own.timers.borrow_mut();
        let (due, id) = timers.next()?;
        if due > own.now.get() {
            return None;
        }
        timers.take(id)
    })?;
    Some(call_of(timer))
}

/// What a timer does that was set, which it is again if it repeats.
fn call_of(timer: Timer) -> Task {
    let object = timer.object;
    let call = FIELDS.with(|fields| {
        if is_set(&object, &fields.repeats) {
            start_timer(&object, LOOP.with(|own| own.now.get()));
        }
        timer_field(&object, &fields.call)
    });
    Box::new(move || {
        let mut arguments = match &call {
            Value::Object(call) => call.dense_elements().unwrap_or_default(),
            _ => Vec::new(),
        };
        if arguments.is_empty() {
            return Ok(Value::Undefined);
        }
        let callback = arguments.remove(0);
        self::call(&callback, &object.into(), &arguments)
    })
}

/// Sets a timer that isn't set to run its delay after `now`.
fn start_timer(object: &Object, now: u64) {
    let (delay, is_referenced) = FIELDS.with(|fields| {
        let delay = timer_field(object, &fields.delay);
        (to_id(&delay), is_set(object, &fields.is_referenced))
    });
    let id = timer_id(&object.into());
    LOOP.with(|own| {
        let timer = Timer {
            due: now + delay,
            order: next_id(own),
            is_referenced,
            object: object.clone(),
        };
        own.timers.borrow_mut().insert(id, timer);
    });
    let _ = embedded(|embedder| embedder.set_timer(id, delay));
}

fn stop_timer(id: u64) -> Option<Timer> {
    let timer = LOOP.with(|own| own.timers.borrow_mut().take(id));
    if timer.is_some() {
        let _ = embedded(|embedder| embedder.clear_timer(id));
    }
    timer
}

fn timer_field(object: &Object, name: &PrivateName) -> Value {
    match object.private_element(name) {
        Some(PrivateElement::Field(value)) => value,
        _ => Value::Undefined,
    }
}

fn is_set(object: &Object, name: &PrivateName) -> bool {
    matches!(timer_field(object, name), Value::Boolean(Boolean::True))
}

fn set_timer_field(object: &Object, name: &PrivateName, value: Value) {
    object.set_private_element(name, PrivateElement::Field(value));
}

fn next_id(event_loop: &EventLoop) -> u64 {
    let id = event_loop.next_id.get() + 1;
    event_loop.next_id.set(id);
    id
}

/// The function that continues an operation of a type, which has `object`.
fn function_argument(call: &Call<'_>, kind: &str, once: bool, object: Value) -> Completion {
    let callback = call.argument(0);
    if callback.as_callable().is_none() {
        let error = error::type_error(&format!(
            "The \"callback\" argument must be of type function. Received {}",
            inspect(&callback)
        ));
        if let Value::Object(error) = error.value() {
            error.define("code", "ERR_INVALID_ARG_TYPE".into(), Attributes::ALL);
        }
        return Err(error);
    }
    Ok(hooks::bind_operation(
        bind_async_context(callback),
        kind,
        once,
        object,
    ))
}

fn number(id: u64) -> Value {
    #[expect(clippy::cast_precision_loss, reason = "there are fewer timers")]
    let id = id as f64;
    id.into()
}

/// The object `setTimeout`, `setInterval` and `setImmediate` return.
fn timer_object(name: &str, id: u64) -> Object {
    thread_local!(static PROTOTYPES: RefCell<Vec<(String, Object)>> = const { RefCell::new(Vec::new()) });
    let prototype = PROTOTYPES.with_borrow_mut(|prototypes| {
        if let Some((_, prototype)) = prototypes.iter().find(|(own, _)| own == name) {
            return prototype.clone();
        }
        let prototype = Object::new();
        let constructor = crate::function::builtin_constructor(name, 0, |_| {
            Err(error::type_error("Illegal constructor"))
        });
        constructor.define("prototype", (&prototype).into(), Attributes::NONE);
        prototype.define("constructor", constructor.into(), Attributes::HIDDEN);
        prototype.methods(&[
            ("ref", 0, |call| reference(call, true)),
            ("unref", 0, |call| reference(call, false)),
            ("hasRef", 0, |call| {
                Ok(FIELDS.with(|fields| match call.this {
                    Value::Object(object) => is_set(object, &fields.is_referenced).into(),
                    _ => false.into(),
                }))
            }),
            ("refresh", 0, |call| {
                refresh_host_timer(call.this);
                Ok(call.this.clone())
            }),
            ("close", 0, |call| {
                clear(call.this);
                Ok(call.this.clone())
            }),
        ]);
        prototype.symbol_method(Symbol::to_primitive(), 0, |call| {
            Ok(number(timer_id(call.this)))
        });
        prototype.symbol_method(Symbol::dispose(), 0, |call| {
            clear(call.this);
            Ok(Value::Undefined)
        });
        prototypes.push((name.into(), prototype.clone()));
        prototype
    });
    let object = Object::create(Some(prototype));
    FIELDS.with(|fields| {
        set_timer_field(&object, &fields.id, number(id));
        set_timer_field(&object, &fields.is_referenced, true.into());
    });
    object
}

#[expect(clippy::unnecessary_wraps, reason = "a built-in function")]
fn reference(call: &Call<'_>, is_referenced: bool) -> Completion {
    if let Value::Object(object) = call.this {
        FIELDS.with(|fields| {
            set_timer_field(object, &fields.is_referenced, is_referenced.into());
        });
        let id = timer_id(call.this);
        LOOP.with(|own| {
            let mut timers = own.timers.borrow_mut();
            if let Some(timer) = timers.take(id) {
                timers.insert(
                    id,
                    Timer {
                        is_referenced,
                        ..timer
                    },
                );
            }
        });
    }
    Ok(call.this.clone())
}

/// The id of a timer object, or of a number made from one. 0 is no timer's.
fn timer_id(value: &Value) -> u64 {
    match value {
        Value::Object(object) => to_id(&FIELDS.with(|fields| timer_field(object, &fields.id))),
        value => to_id(value),
    }
}

fn to_id(value: &Value) -> u64 {
    let id = match value {
        Value::Number(_) | Value::String(_) => to_number(value).unwrap_or(0.0),
        _ => 0.0,
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "saturates"
    )]
    let id = id as u64;
    id
}

fn clear(timer: &Value) {
    let id = timer_id(timer);
    let stopped = stop_timer(id);
    let object = stopped.as_ref().map(|timer| &timer.object);
    if let Some(object) = timer.as_object().or(object) {
        FIELDS.with(|fields| {
            set_timer_field(object, &fields.call, Value::Undefined);
            set_timer_field(object, &fields.is_referenced, false.into());
        });
    }
    LOOP.with(|own| own.immediates.borrow_mut().retain(|(own, _)| *own != id));
}

fn set_timer(call: &Call<'_>, repeats: bool) -> Completion {
    let object = timer_object("Timeout", LOOP.with(next_id));
    let callback = function_argument(call, "Timeout", !repeats, (&object).into())?;
    let delay = to_number(call.borrowed(1))?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "in range"
    )]
    let delay = if (1.0..=2_147_483_647.0).contains(&delay) {
        delay as u64
    } else {
        1
    };
    let arguments = call.arguments.get(2..).unwrap_or(&[]).iter().cloned();
    let own_call = create_array_from_list(std::iter::once(callback).chain(arguments));
    FIELDS.with(|fields| {
        set_timer_field(&object, &fields.call, own_call.into());
        set_timer_field(&object, &fields.delay, number(delay));
        set_timer_field(&object, &fields.repeats, repeats.into());
    });
    start_timer(&object, LOOP.with(|own| own.now.get()).max(elapsed()));
    if embedded(|_| ()).is_some() {
        // Only Node's timers are objects.
        return Ok(number(timer_id(&object.into())));
    }
    Ok(object.into())
}

/// `setTimeout(callback, delay)` for the code of a host. The timer doesn't keep the program running.
/// `callback` is a function, and `delay` is at least 1.
#[must_use]
pub fn set_host_timer(callback: Value, delay: u64) -> Value {
    let object = timer_object("Timeout", LOOP.with(next_id));
    let resource = (&object).into();
    let callback = hooks::bind_operation(bind_async_context(callback), "Timeout", false, resource);
    FIELDS.with(|fields| {
        set_timer_field(
            &object,
            &fields.call,
            create_array_from_list([callback]).into(),
        );
        set_timer_field(&object, &fields.delay, number(delay));
        set_timer_field(&object, &fields.is_referenced, false.into());
    });
    start_timer(&object, LOOP.with(|own| own.now.get()).max(elapsed()));
    object.into()
}

/// `timer.refresh()`: starts its delay again.
pub fn refresh_host_timer(timer: &Value) {
    if let Value::Object(object) = timer
        && FIELDS.with(|fields| timer_field(object, &fields.call).as_object().is_some())
    {
        drop(stop_timer(timer_id(timer)));
        start_timer(object, LOOP.with(|own| own.now.get()).max(elapsed()));
    }
}

/// `clearTimeout(timer)`.
pub fn clear_host_timer(timer: &Value) {
    clear(timer);
}

/// `setImmediate` for the code of a host.
pub fn set_immediate(task: impl FnOnce() -> Completion + 'static) {
    LOOP.with(|own| {
        let id = next_id(own);
        own.immediates.borrow_mut().push_back((id, Box::new(task)));
    });
}

/// Defines the host's globals.
pub(crate) fn set_up(realm: &Intrinsics) {
    realm.global.methods(&[
        ("setTimeout", 2, |call| set_timer(call, false)),
        ("setInterval", 2, |call| set_timer(call, true)),
        ("setImmediate", 1, |call| {
            let id = LOOP.with(next_id);
            let object = Value::from(timer_object("Immediate", id));
            let callback = function_argument(call, "Immediate", true, object.clone())?;
            let arguments = call.arguments[1..].to_vec();
            let this = object.clone();
            let task: Task = Box::new(move || self::call(&callback, &this, &arguments));
            LOOP.with(|own| own.immediates.borrow_mut().push_back((id, task)));
            Ok(object)
        }),
        ("clearTimeout", 1, clear_timer),
        ("clearInterval", 1, clear_timer),
        ("clearImmediate", 1, clear_timer),
    ]);
    crate::console::set_up(realm);
    set_up_process(realm);
    let performance = Object::create(Some(realm.object_prototype.clone()));
    performance.methods(&[("now", 0, |_| Ok(now().into()))]);
    performance.to_string_tag("Performance");
    realm.define_global("performance", performance.into());
}

/// `performance.now()`.
pub fn now() -> f64 {
    START.with(Instant::elapsed).as_secs_f64() * 1000.0
}

/// What this thread's event loop has done so far.
pub fn loop_times() -> LoopTimes {
    LOOP.with(|own| own.times.get())
}

/// `process.nextTick` for the code of a host.
pub fn next_tick(task: impl FnOnce() -> Completion + 'static) {
    let task: Task = if crate::async_context().is_undefined() && !hooks::is_told() {
        Box::new(task)
    } else {
        let task = Cell::new(Some(task));
        let function = crate::function::closure(0, move |_| match task.take() {
            Some(task) => task(),
            None => Ok(Value::Undefined),
        });
        let function = hooks::bind_operation(
            bind_async_context(function.into()),
            "TickObject",
            true,
            Value::Undefined,
        );
        Box::new(move || call(&function, &Value::Undefined, &[]))
    };
    LOOP.with(|own| own.ticks.borrow_mut().push_back(task));
}

/// Throws in a later tick, where nothing can catch it.
pub(crate) fn throw_later(throw: Throw) {
    let task: Task = Box::new(move || Err(throw));
    LOOP.with(|own| own.ticks.borrow_mut().push_back(task));
}

/// Runs `task` in a later turn of the event loop.
pub(crate) fn queue_task(task: impl FnOnce() + 'static) {
    let task: Task = Box::new(move || {
        task();
        Ok(Value::Undefined)
    });
    LOOP.with(|own| {
        let id = next_id(own);
        own.immediates.borrow_mut().push_back((id, task));
    });
}

/// Runs `task` after so many milliseconds and never earlier, unless the program has ended by then.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
pub(crate) fn set_background_timer(delay: f64, task: impl Fn() + 'static) {
    // `elapsed` may be a part of a millisecond behind.
    let due = (now() + delay).ceil() as u64;
    let callback = crate::function::closure(0, move |_| {
        task();
        Ok(Value::Undefined)
    });
    let call = create_array_from_list([Value::from(callback)]);
    let id = LOOP.with(|own| {
        let id = next_id(own);
        let object = Object::create(None);
        FIELDS.with(|fields| set_timer_field(&object, &fields.call, call.into()));
        let timer = Timer {
            due,
            order: id,
            is_referenced: false,
            object,
        };
        own.timers.borrow_mut().insert(id, timer);
        id
    });
    let _ = embedded(|embedder| embedder.set_timer(id, delay.ceil() as u64));
}

#[expect(clippy::unnecessary_wraps, reason = "a built-in function")]
fn clear_timer(call: &Call<'_>) -> Completion {
    clear(call.borrowed(0));
    Ok(Value::Undefined)
}

/// The number of this process, or where there are none, what Cloudflare Workers has.
pub(crate) fn process_id() -> u32 {
    if cfg!(target_family = "wasm") {
        1
    } else {
        std::process::id()
    }
}

fn set_up_process(realm: &Intrinsics) {
    let process = Object::create(Some(realm.object_prototype.clone()));
    let all = Attributes::ALL;
    let arguments = crate::module::process_arguments();
    process.define(
        "argv",
        create_array_from_list(arguments.into_iter().map(Value::from)).into(),
        all,
    );
    let environment = Object::create(Some(realm.object_prototype.clone()));
    // WebAssembly has none, and panics instead.
    let variables = (!cfg!(target_family = "wasm")).then(std::env::vars);
    let variables = variables.into_iter().flatten();
    let variables = variables.filter(|(name, _)| name != crate::module::PROCESS_VARIABLE);
    for (name, value) in variables {
        environment.define(name.as_str(), value.into(), all);
    }
    process.define("env", environment.into(), all);
    process.define("exitCode", Value::Undefined, all);
    process.define("pid", process_id().into(), all);
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        // Cloudflare Workers say that they run on Linux.
        "" => "linux",
        os => os,
    };
    process.define("platform", platform.into(), all);
    process.methods(&[
        ("cwd", 0, |_| {
            if cfg!(target_family = "wasm") {
                // Where Cloudflare Workers have the program's modules.
                return Ok("/bundle".into());
            }
            let directory = std::env::current_dir().unwrap_or_default();
            Ok(directory.to_string_lossy().into_owned().into())
        }),
        ("exit", 1, |call| {
            let code = match call.argument(0) {
                Value::Undefined => exit_code(),
                code => crate::to_int32(&code)?,
            };
            let code = tell_exit(code);
            if replicas::is_ending() {
                finish(code);
            }
            exit(code)
        }),
        ("nextTick", 1, |call| {
            let callback = function_argument(call, "TickObject", true, Value::Undefined)?;
            let arguments = call.arguments[1..].to_vec();
            let task: Task = Box::new(move || self::call(&callback, &Value::Undefined, &arguments));
            LOOP.with(|own| own.ticks.borrow_mut().push_back(task));
            Ok(Value::Undefined)
        }),
        ("uptime", 0, |_| {
            Ok(START.with(Instant::elapsed).as_secs_f64().into())
        }),
    ]);
    let time = crate::function::builtin("hrtime", 1, |_| {
        let elapsed = START.with(Instant::elapsed);
        Ok(create_array_from_list([
            elapsed.as_secs_f64().floor().into(),
            elapsed.subsec_nanos().into(),
        ])
        .into())
    });
    time.methods(&[("bigint", 0, |_| {
        Ok(crate::BigInt::from(START.with(Instant::elapsed).as_nanos()).into())
    })]);
    process.define("hrtime", time.into(), Attributes::HIDDEN);
    let write: [(&str, crate::Code, bool); 2] = [
        (
            "stdout",
            |call| write_chunk(call, false),
            stdout().is_terminal(),
        ),
        (
            "stderr",
            |call| write_chunk(call, true),
            stderr().is_terminal(),
        ),
    ];
    for (index, (name, code, is_terminal)) in (1..).zip(write) {
        let stream = Object::create(Some(realm.object_prototype.clone()));
        stream.methods(&[("write", 1, code)]);
        if is_terminal {
            stream.define("isTTY", true.into(), all);
        }
        stream.define("fd", Value::from(index), all);
        process.define(name, stream.into(), all);
    }
    process.to_string_tag("process");
    realm.define_global("process", process.into());
}

fn write_chunk(call: &Call<'_>, is_error: bool) -> Completion {
    let chunk = call.argument(0);
    if crate::with_bytes(&chunk, |bytes| write_standard(is_error, bytes)).is_none() {
        write_standard(is_error, to_string(&chunk)?.to_string().as_bytes());
    }
    Ok(true.into())
}

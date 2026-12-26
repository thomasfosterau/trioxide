//! Programs with more than one thread. Each has objects, a realm and an event loop of its own;
//! what they share is `SharedArrayBuffer`s, and the tasks that they post to each other.
//!
//! None of this exists before a program uses it, so one with a single thread only ever finds out
//! that it has no [`Inbox`].

use std::{
    cell::OnceCell,
    collections::VecDeque,
    io,
    process::ExitCode,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::Waker,
    thread::{JoinHandle, LocalKey, Thread},
    time::Duration,
};

use crate::{
    Abrupt, Completion, Coroutine, ModuleRecord, StatementCompletion, Throw, Value,
    clock::Instant,
    evaluate_module, host,
    lasting::{self, Lasting},
};

/// Something that a thread asks another one to do.
pub(crate) type RemoteTask = Box<dyn FnOnce() -> Completion + Send>;

/// Where other threads leave tasks for one.
#[derive(Default)]
pub struct Inbox {
    tasks: Mutex<VecDeque<RemoteTask>>,
    /// Wakes the event source that the thread waits for.
    waker: Mutex<Option<Waker>>,
    thread: OnceLock<Thread>,
    is_stopping: AtomicBool,
    /// How busy the thread's event loop is, once that runs.
    load: Mutex<Option<Load>>,
}

struct Load {
    start: Instant,
    /// How long it has waited, without what it still waits for.
    idle: Duration,
    waits_since: Option<Instant>,
}

impl std::fmt::Debug for Inbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inbox").finish_non_exhaustive()
    }
}

/// What a mutex guards. Threads don't panic while they have one, since a panic ends the program.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inbox {
    /// Asks the thread to do something in the next turn of its event loop, if there is one: a
    /// task doesn't keep the thread running.
    pub fn post(&self, task: impl FnOnce() -> Completion + Send + 'static) {
        lock(&self.tasks).push_back(Box::new(task));
        self.wake();
    }

    /// Ends the thread once its code lets the event loop run again.
    pub fn stop(&self) {
        self.is_stopping.store(true, Ordering::SeqCst);
        self.wake();
    }

    /// How many milliseconds the thread's event loop was idle and active, once it runs.
    pub fn load(&self) -> Option<(f64, f64)> {
        let load = lock(&self.load);
        let Load {
            start,
            idle,
            waits_since,
        } = load.as_ref()?;
        let total = start.elapsed();
        let idle = *idle + waits_since.map_or(Duration::ZERO, |since| since.elapsed());
        let active = total.saturating_sub(idle);
        Some((idle.as_secs_f64() * 1000.0, active.as_secs_f64() * 1000.0))
    }

    fn wake(&self) {
        if let Some(waker) = lock(&self.waker).take() {
            waker.wake();
        }
        if let Some(thread) = self.thread.get() {
            thread.unpark();
        }
    }
}

thread_local! {
    static INBOX: OnceCell<Arc<Inbox>> = const { OnceCell::new() };
    static OWNER: OnceCell<Box<dyn Owner>> = const { OnceCell::new() };
}

/// This thread's inbox.
pub fn inbox() -> Arc<Inbox> {
    INBOX.with(|own| {
        let inbox = own.get_or_init(Arc::default);
        let _ = inbox.thread.set(std::thread::current());
        inbox.clone()
    })
}

/// Lets other threads know that this one's event loop started, waits for something or doesn't.
pub(crate) fn note_waiting(is_waiting: bool) {
    INBOX.with(|own| {
        let Some(inbox) = own.get() else { return };
        let now = Instant::now();
        let mut load = lock(&inbox.load);
        let load = load.get_or_insert(Load {
            start: now,
            idle: Duration::ZERO,
            waits_since: None,
        });
        if let Some(since) = load.waits_since.take() {
            load.idle += since.elapsed();
        }
        load.waits_since = is_waiting.then_some(now);
    });
}

/// Has [`Inbox::post`] wake something that waits with this waker too. The caller looks at
/// [`has_events`](crate::has_events) afterwards.
pub fn set_waker(waker: &Waker) {
    INBOX.with(|own| {
        if let Some(inbox) = own.get() {
            lock(&inbox.waker).replace(waker.clone());
        }
    });
}

/// The tasks that came since the last time.
pub(crate) fn take_tasks() -> VecDeque<RemoteTask> {
    INBOX.with(|own| {
        own.get()
            .map(|inbox| std::mem::take(&mut *lock(&inbox.tasks)))
            .unwrap_or_default()
    })
}

/// Whether other threads can wake this one.
pub(crate) fn has_inbox() -> bool {
    INBOX.with(|own| own.get().is_some())
}

/// Whether another thread wants this one to end.
pub(crate) fn is_stopping() -> bool {
    INBOX.with(|own| {
        own.get()
            .is_some_and(|inbox| inbox.is_stopping.load(Ordering::SeqCst))
    })
}

/// The thread that a worker belongs to, as the worker sees it.
pub trait Owner {
    /// The worker is about to run its module.
    fn start(&self);
    /// The worker writes to its standard output, or to its standard error.
    fn write(&self, is_error: bool, bytes: Vec<u8>);
    /// Nothing caught this in the worker.
    fn fail(&self, error: &Value);
    /// The worker ends. Nothing of it runs after this.
    fn end(&self, code: i32);
}

/// Runs code with the owner of this thread, if it is a worker.
pub(crate) fn with_owner<T>(run: impl FnOnce(&dyn Owner) -> T) -> Option<T> {
    OWNER.with(|owner| owner.get().map(|owner| run(&**owner)))
}

type Module = &'static LocalKey<ModuleRecord>;

/// What the threads of a program can start with.
#[derive(Debug)]
pub struct Workers {
    /// The globals that the environment lacks.
    pub hidden: &'static [&'static str],
    /// The module of the library that sets up a worker.
    pub prelude: Module,
    /// The modules that workers can run, by their paths relative to the program's.
    pub modules: &'static [(&'static str, Module)],
}

static WORKERS: OnceLock<&'static Workers> = OnceLock::new();

/// The threads of workers, with what is to be freed once they have ended.
static THREADS: Mutex<Vec<JoinHandle<Option<Lasting>>>> = Mutex::new(Vec::new());

/// Whether the program can have more than one thread.
pub fn has_workers() -> bool {
    WORKERS.get().is_some()
}

/// Runs a program that can start workers. See [`run`](crate::run).
pub fn run_with_workers<F>(
    workers: &'static Workers,
    program: impl FnOnce(Coroutine) -> F + Send + 'static,
) -> ExitCode
where
    F: Future<Output = StatementCompletion<Value>> + 'static,
{
    let _ = WORKERS.set(workers);
    host::run(program)
}

/// Starts a thread that runs the module at `path`. `set_up` runs there first, and says whose
/// worker it is.
pub fn start_worker(
    path: String,
    inbox: Arc<Inbox>,
    set_up: impl FnOnce() -> Box<dyn Owner> + Send + 'static,
) -> io::Result<()> {
    let workers = WORKERS.get().expect("the program has workers");
    start(move || {
        let _ = inbox.thread.set(std::thread::current());
        let _ = INBOX.with(|own| own.set(inbox));
        let _ = OWNER.with(|own| own.set(set_up()));
        let program = async move |coroutine: Coroutine| {
            if !workers.hidden.is_empty() {
                crate::hide_globals(workers.hidden);
            }
            evaluate_module(&coroutine, workers.prelude).await?;
            with_owner(|owner| owner.start());
            let result = match crate::module::find_file(workers.modules, &path) {
                Ok(module) => evaluate_module(&coroutine, module).await,
                Err(throw) => Err(throw.into()),
            };
            // Reported as it is, unlike a rejection.
            if let Err(Abrupt::Throw(value)) = result {
                host::report_uncaught(&Throw::new(value));
            }
            Ok(Value::Undefined)
        };
        let code = if is_stopping() {
            1
        } else {
            host::run_to_end(program)
        };
        host::flush();
        with_owner(|owner| owner.end(code));
    })
}

/// Starts a thread that runs code of the runtime, and then its event loop. It has a realm and
/// objects of its own, the globals of this thread's program, and no owner: what it doesn't catch
/// ends the program.
pub fn start_agent(code: impl FnOnce() -> Completion + Send + 'static) -> io::Result<()> {
    let hidden = crate::realm::hidden_globals();
    start(move || {
        host::run_to_end(async move |_| {
            if !hidden.is_empty() {
                crate::hide_globals(hidden);
            }
            if let Err(throw) = code() {
                host::report_uncaught(&throw);
            }
            Ok(Value::Undefined)
        });
        host::flush();
    })
}

/// Starts a thread, whose objects and realm are freed once `run` returns.
fn start(run: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let thread = host::spawn(move || {
        lasting::remember();
        run();
        host::tear_down();
        // SAFETY: who joins the thread frees them, so not before it has ended.
        unsafe { lasting::take() }
    })?;
    let mut threads = lock(&THREADS);
    // Those that have ended are joined, since their destructors may still run.
    for ended in threads.extract_if(.., |thread| thread.is_finished()) {
        drop(ended.join());
    }
    threads.push(thread);
    Ok(())
}

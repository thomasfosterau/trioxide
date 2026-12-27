//! The threads of workers.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use trioxide_ecma::{self as js, Completion, Inbox, Message, Value};

use super::{errors, worker};

static LAST_THREAD: AtomicU32 = AtomicU32::new(0);

thread_local! {
    /// 0 on the main thread.
    static THREAD: Cell<u32> = const { Cell::new(0) };
    /// What the parent gave this thread.
    static START: RefCell<Option<Message>> = const { RefCell::new(None) };
    /// The workers of this thread that are running.
    static WORKERS: RefCell<HashMap<u32, Thread>> = RefCell::default();
}

struct Thread {
    inbox: Arc<Inbox>,
    /// The `Worker`, which hears what the thread does.
    worker: Value,
}

/// What a worker did.
pub(super) enum News {
    Online,
    /// It wrote text.
    Output {
        is_error: bool,
        text: String,
    },
    /// Nothing caught an error.
    Error(Value),
    Exit(i32),
}

/// The parent of a worker, as the worker has it.
struct Parent {
    inbox: Arc<Inbox>,
    /// The worker's thread.
    worker: u32,
}

impl Parent {
    /// Tells the `Worker` what happened to its thread.
    fn tell(&self, news: impl FnOnce() -> Completion<News> + Send + 'static) {
        let number = self.worker;
        self.inbox.post(move || {
            let news = news()?;
            let worker = WORKERS.with_borrow_mut(|workers| {
                if matches!(news, News::Exit(_)) {
                    workers.remove(&number).map(|thread| thread.worker)
                } else {
                    workers.get(&number).map(|thread| thread.worker.clone())
                }
            });
            if let Some(worker) = worker {
                worker::hear(&worker, news)?;
            }
            Ok(Value::Undefined)
        });
    }
}

impl js::Owner for Parent {
    fn start(&self) {
        self.tell(|| Ok(News::Online));
    }

    fn write(&self, is_error: bool, bytes: Vec<u8>) {
        // Programs only write text.
        let text = String::from_utf8_lossy(&bytes).into_owned();
        self.tell(move || Ok(News::Output { is_error, text }));
    }

    fn fail(&self, error: &Value) {
        let packed = errors::pack(error).and_then(|value| js::pack(&value));
        // Throws can't go to another thread.
        let packed = packed.ok();
        self.tell(|| {
            let error = packed.map_or(Ok(Value::Undefined), Message::unpack)?;
            Ok(News::Error(errors::unpack(&error)?))
        });
    }

    fn end(&self, code: i32) {
        // A thread's workers end with it.
        WORKERS.with_borrow(|workers| workers.values().for_each(|thread| thread.inbox.stop()));
        crate::mailbox::close_all();
        self.tell(move || Ok(News::Exit(code)));
    }
}

/// Runs a module of the program on a thread of its own for a `Worker`, and returns the thread's
/// number. `data` was cloned for it.
pub(super) fn start(path: String, data: &Value, worker: &Value) -> Completion<u32> {
    let data = js::pack(data)?;
    let number = LAST_THREAD.fetch_add(1, Ordering::Relaxed) + 1;
    let inbox = Arc::<Inbox>::default();
    let parent = Parent {
        inbox: js::inbox(),
        worker: number,
    };
    let started = js::start_worker(path, inbox.clone(), move || {
        THREAD.set(number);
        START.set(Some(data));
        Box::new(parent)
    });
    if let Err(error) = started {
        return Err(js::range_error(&format!(
            "The system can't start another thread: {error}"
        )));
    }
    let worker = worker.clone();
    WORKERS.with_borrow_mut(|workers| workers.insert(number, Thread { inbox, worker }));
    Ok(number)
}

/// Ends a worker, as soon as its code returns to the event loop.
pub(super) fn stop(number: u32) {
    WORKERS.with_borrow(|workers| {
        if let Some(thread) = workers.get(&number) {
            thread.inbox.stop();
        }
    });
}

/// How many milliseconds the event loop of a worker was idle and active, or nothing while it
/// doesn't run.
pub(super) fn load(number: u32) -> Option<(f64, f64)> {
    WORKERS.with_borrow(|workers| workers.get(&number)?.inbox.load())
}

/// What the parent of this thread gave it.
pub(super) fn take_start_data() -> Completion<Option<Value>> {
    START.take().map(Message::unpack).transpose()
}

/// This thread's number, which is 0 for the main thread.
pub(super) fn number() -> u32 {
    THREAD.get()
}

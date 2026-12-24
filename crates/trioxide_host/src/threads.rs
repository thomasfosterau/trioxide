//! `native:threads`: the threads of `node:worker_threads`.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use trioxide_ecma::{self as js, Call, Completion, Inbox, Message, Value};

static LAST_THREAD: AtomicU32 = AtomicU32::new(0);

thread_local! {
    /// 0 on the main thread.
    static THREAD: Cell<u32> = const { Cell::new(0) };
    /// What the parent gave this thread.
    static START: RefCell<Option<Message>> = const { RefCell::new(None) };
    /// What makes an error into something that can be sent.
    static ERROR_PACKER: OnceCell<Value> = const { OnceCell::new() };
    /// The workers of this thread that are running.
    static WORKERS: RefCell<HashMap<u32, Worker>> = RefCell::default();
}

struct Worker {
    inbox: Arc<Inbox>,
    /// Hears what the worker does.
    callback: Value,
}

/// The parent of a worker, as the worker has it.
struct Parent {
    inbox: Arc<Inbox>,
    /// The worker's thread.
    worker: u32,
}

impl Parent {
    /// Calls the callback of the worker with what happened to it.
    fn tell(&self, kind: &'static str, value: impl FnOnce() -> Completion + Send + 'static) {
        let worker = self.worker;
        self.inbox.post(move || {
            let callback = WORKERS.with_borrow_mut(|workers| {
                if kind == "exit" {
                    workers.remove(&worker).map(|worker| worker.callback)
                } else {
                    workers.get(&worker).map(|worker| worker.callback.clone())
                }
            });
            match callback {
                Some(callback) => js::call(&callback, &Value::Undefined, &[kind.into(), value()?]),
                None => Ok(Value::Undefined),
            }
        });
    }
}

impl js::Owner for Parent {
    fn start(&self) {
        self.tell("online", || Ok(Value::Undefined));
    }

    fn write(&self, is_error: bool, bytes: Vec<u8>) {
        let kind = if is_error { "stderr" } else { "stdout" };
        // Programs only write text.
        let text = String::from_utf8_lossy(&bytes).into_owned();
        self.tell(kind, || Ok(text.into()));
    }

    fn fail(&self, error: &Value) {
        let packer = ERROR_PACKER.with(|own| own.get().cloned());
        let packed = packer
            .ok_or(())
            .and_then(|packer| {
                js::call(&packer, &Value::Undefined, std::slice::from_ref(error)).map_err(drop)
            })
            .and_then(|value| js::pack(&value).map_err(drop));
        self.tell("error", || match packed {
            Ok(message) => message.unpack(),
            Err(()) => Ok(Value::Undefined),
        });
    }

    fn end(&self, code: i32) {
        // A thread's workers end with it.
        WORKERS.with_borrow(|workers| workers.values().for_each(|worker| worker.inbox.stop()));
        crate::mailbox::close_all();
        self.tell("exit", move || Ok(code.into()));
    }
}

/// `start_worker(path, data, callback)`: runs a module of the program on a thread of its own, and
/// returns the thread's number. `data` was cloned for it. `callback(kind, value)` hears of
/// `online`, `stdout`, `stderr`, `error` and `exit`.
pub fn start_worker(call: &Call<'_>) -> Completion {
    let path = js::to_string(&call.argument(0))?.to_string();
    let data = js::pack(&call.argument(1))?;
    let worker = LAST_THREAD.fetch_add(1, Ordering::Relaxed) + 1;
    let inbox = Arc::<Inbox>::default();
    let parent = Parent {
        inbox: js::inbox(),
        worker,
    };
    let started = js::start_worker(path, inbox.clone(), move || {
        THREAD.set(worker);
        START.set(Some(data));
        Box::new(parent)
    });
    if let Err(error) = started {
        return Err(js::range_error(&format!(
            "The system can't start another thread: {error}"
        )));
    }
    let own = Worker {
        inbox,
        callback: call.argument(2),
    };
    WORKERS.with_borrow_mut(|workers| workers.insert(worker, own));
    Ok(worker.into())
}

/// `stop_worker(thread)`: ends a worker, as soon as its code returns to the event loop.
pub fn stop_worker(call: &Call<'_>) -> Completion {
    let worker = js::to_uint32(&call.argument(0))?;
    WORKERS.with_borrow(|workers| {
        if let Some(worker) = workers.get(&worker) {
            worker.inbox.stop();
        }
    });
    Ok(Value::Undefined)
}

/// `worker_load(thread)`: how many milliseconds the event loop of a worker was idle and active, or
/// nothing while it doesn't run.
pub fn worker_load(call: &Call<'_>) -> Completion {
    let worker = js::to_uint32(&call.argument(0))?;
    let load = WORKERS.with_borrow(|workers| workers.get(&worker)?.inbox.load());
    Ok(load.map_or(Value::Undefined, |(idle, active)| {
        js::create_array_from_list([idle.into(), active.into()]).into()
    }))
}

/// `take_start_data()`: what the parent of this thread gave it.
pub fn take_start_data(_: &Call<'_>) -> Completion {
    START.take().map_or(Ok(Value::Undefined), Message::unpack)
}

/// `thread_id()`: this thread's number.
pub fn thread_id(_: &Call<'_>) -> Completion {
    Ok(THREAD.get().into())
}

/// `set_error_packer(callback)`: `callback(error)` returns something that says all about an error
/// and can be sent.
pub fn set_error_packer(call: &Call<'_>) -> Completion {
    let _ = ERROR_PACKER.with(|own| own.set(call.argument(0)));
    Ok(Value::Undefined)
}

/// `mark(object, isUncloneable)`: keeps an object from being transferred, or cloned.
pub fn mark(call: &Call<'_>) -> Completion {
    if let Value::Object(object) = &call.argument(0) {
        js::mark(object, js::to_boolean(&call.argument(1)));
    }
    Ok(Value::Undefined)
}

/// `is_untransferable(object)`.
pub fn is_untransferable(call: &Call<'_>) -> Completion {
    let object = call.argument(0);
    let is_marked = matches!(&object, Value::Object(object) if js::is_marked(object, false));
    Ok(is_marked.into())
}

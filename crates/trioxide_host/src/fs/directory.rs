//! `Dir`: directories that are read an entry at a time.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::VecDeque,
    fs::ReadDir,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Coroutine, ErrorKind, Object, Symbol, Throw, Value,
};

use super::{
    arguments::Text,
    entries,
    failure::{At, Explain, Names, shown},
    operation::{Way, at_once, call, rejected},
    path::{FilePath, normal},
    stats::{DIRECTORY_ENTRY, dirent},
};
use crate::errors::check_function;

/// The directory that is being read, which the thread that reads it uses.
type Reading = Arc<Mutex<Option<ReadDir>>>;

struct Directory {
    path: Value,
    /// The one that is being read, which may be further below.
    current: RefCell<FilePath>,
    reading: RefCell<Option<Reading>>,
    /// Those that are left to read.
    left: RefCell<VecDeque<PathBuf>>,
    entries: RefCell<VecDeque<(Object, u32, PathBuf)>>,
    /// How many entries it reads at once.
    size: usize,
    text: Text,
    is_recursive: bool,
    is_closed: Cell<bool>,
    /// Asynchronous operations wait for those before them.
    pending: Cell<usize>,
    last: RefCell<Option<Value>>,
}

thread_local! {
    static CLASS: OnceCell<(Object, Object)> = const { OnceCell::new() };
}

/// The class and its prototype.
fn class() -> (Object, Object) {
    CLASS.with(|own| own.get_or_init(make_class).clone())
}

pub(super) fn constructor() -> Object {
    class().0
}

fn make_class() -> (Object, Object) {
    let (class, prototype) =
        js::native_class("Dir", 3, None, construct).expect("it extends nothing");
    let shape = Attributes::CONFIGURABLE;
    prototype.define_accessor("path", |call| Ok(this(call)?.path.clone()), None, shape);
    prototype.define_methods(&[
        ("read", 1, read),
        ("readSync", 0, |call| {
            let own = this(call)?;
            own.check_waiting()?;
            at_once(own.next(&Way::Now))
        }),
        ("close", 1, close),
        ("closeSync", 0, |call| {
            let own = this(call)?;
            own.check_waiting()?;
            own.end();
            Ok(Value::Undefined)
        }),
        ("entries", 0, entries),
    ]);
    let entries = js::get_v(&(&prototype).into(), &js::key!("entries"));
    prototype.define_value(
        Symbol::async_iterator(),
        entries.unwrap_or_default(),
        Attributes::HIDDEN,
    );
    prototype.define_symbol_method(Symbol::dispose(), 0, |call| {
        let own = this(call)?;
        if !own.is_closed.get() {
            own.check_waiting()?;
            own.end();
        }
        Ok(Value::Undefined)
    });
    prototype.define_symbol_method(Symbol::async_dispose(), 0, |call| {
        let own = this(call)?;
        js::async_function_start(|coroutine| async move {
            if !own.is_closed.get() {
                coroutine.await_value(own.close()?).await?;
            }
            Ok(Value::Undefined)
        })
    });
    (class, prototype)
}

fn construct(_: &Call<'_>) -> Completion {
    Err(js::coded_error(
        ErrorKind::Type,
        "ERR_MISSING_ARGS",
        "The \"handle\" argument must be specified",
    ))
}

/// A `Dir` for a directory that was just opened.
pub(super) fn create(
    path: FilePath,
    directory: ReadDir,
    size: usize,
    text: Text,
    is_recursive: bool,
) -> Value {
    let own = Directory {
        path: path.value.clone(),
        current: RefCell::new(path),
        reading: RefCell::new(Some(Arc::new(Mutex::new(Some(directory))))),
        left: RefCell::default(),
        entries: RefCell::default(),
        size,
        text,
        is_recursive,
        is_closed: Cell::new(false),
        pending: Cell::new(0),
        last: RefCell::default(),
    };
    js::host_object(&class().1.into(), Box::new(Rc::new(own))).into()
}

fn this(call: &Call<'_>) -> Completion<Rc<Directory>> {
    js::host_data::<Rc<Directory>>(call.this)
        .cloned()
        .ok_or_else(|| js::type_error("Receiver must be an instance of class Dir"))
}

fn closed_error() -> Throw {
    js::coded_error(
        ErrorKind::Error,
        "ERR_DIR_CLOSED",
        "Directory handle was closed",
    )
}

impl Directory {
    fn check_waiting(&self) -> Completion<()> {
        if self.is_closed.get() {
            return Err(closed_error());
        }
        if self.pending.get() > 0 {
            return Err(js::coded_error(
                ErrorKind::Error,
                "ERR_DIR_CONCURRENT_OPERATION",
                "Cannot do synchronous work on directory handle with concurrent asynchronous \
                 operations",
            ));
        }
        Ok(())
    }

    fn end(&self) {
        self.is_closed.set(true);
        if let Some(reading) = self.reading.take() {
            reading
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
        }
    }

    /// The next entry, or `null` at the end.
    async fn next(&self, way: &Way) -> Completion {
        loop {
            let entry = self.entries.borrow_mut().pop_front();
            if let Some((entry, kind, path)) = entry {
                if self.is_recursive && kind == DIRECTORY_ENTRY {
                    self.left.borrow_mut().push_back(path);
                }
                return Ok(entry.into());
            }
            let Some(reading) = self.reading.borrow().clone() else {
                return Ok(Value::Null);
            };
            let size = self.size;
            let outcome = way
                .work(move || {
                    let mut directory = reading.lock().unwrap_or_else(PoisonError::into_inner);
                    match directory.as_mut() {
                        Some(directory) => entries::next(directory, size).at("scandir"),
                        None => Ok(None),
                    }
                })
                .await;
            let current = self.current.borrow().clone();
            let found = outcome.map_err(|failure| failure.explain(&Names::of(&current)))?;
            if let Some(found) = found {
                let mut entries = self.entries.borrow_mut();
                for (name, kind) in found.names.into_iter().zip(found.kinds) {
                    let path = normal(&current.own.join(&name));
                    let entry = dirent(self.text.give(name), kind, &current.value);
                    entries.push_back((entry, kind, path));
                }
                continue;
            }
            self.reading.replace(None);
            let below = self.left.borrow_mut().pop_front();
            if let Some(path) = below {
                self.open(way, path).await?;
            }
        }
    }

    /// Goes on with a directory further below.
    async fn open(&self, way: &Way, path: PathBuf) -> Completion<()> {
        let own = path.clone();
        let opened = way
            .work(move || std::fs::read_dir(&own).at("opendir"))
            .await;
        let path = FilePath {
            value: shown(&path),
            own: path,
        };
        let opened = opened.map_err(|failure| failure.explain(&Names::of(&path)))?;
        self.current.replace(path);
        self.reading
            .replace(Some(Arc::new(Mutex::new(Some(opened)))));
        Ok(())
    }
}

/// Runs something after all before it, for a promise.
fn enqueue<F>(own: &Rc<Directory>, act: impl FnOnce(Coroutine) -> F + 'static) -> Completion
where
    F: Future<Output = Completion> + 'static,
{
    own.pending.update(|count| count + 1);
    let before = own.last.take();
    let of = own.clone();
    let promise = js::async_function_start(|coroutine| async move {
        if let Some(before) = before {
            // Whoever asked for that one gets its error.
            let _ = coroutine.await_value(before).await;
        }
        let result = act(coroutine).await;
        of.pending.update(|count| count - 1);
        Ok(result?)
    })?;
    if own.pending.get() > 0 {
        own.last.replace(Some(promise.clone()));
    }
    Ok(promise)
}

/// Calls back with what a promise is settled with.
fn settle(promise: Value, callback: Value) -> Completion {
    js::async_function_start(|own| async move {
        let result = own.await_value(promise).await;
        js::next_tick(move || match result {
            Ok(Value::Undefined) => call(&callback, &[Value::Null]),
            Ok(value) => call(&callback, &[Value::Null, value]),
            Err(error) => call(&callback, &[error.into_value()]),
        });
        Ok(Value::Undefined)
    })?;
    Ok(Value::Undefined)
}

impl Directory {
    fn close(self: &Rc<Self>) -> Completion {
        if self.is_closed.get() {
            return Ok(rejected(closed_error()));
        }
        let own = self.clone();
        enqueue(self, |_| async move {
            own.end();
            Ok(Value::Undefined)
        })
    }

    fn read(self: &Rc<Self>) -> Completion {
        let own = self.clone();
        enqueue(self, |coroutine| async move {
            own.next(&Way::Later(coroutine)).await
        })
    }
}

/// `read(callback)`, or a promise without one.
fn read(call: &Call<'_>) -> Completion {
    let own = this(call)?;
    let callback = call.borrowed(0);
    let has_callback = !call.arguments.is_empty();
    if has_callback {
        check_function(callback, "callback")?;
    }
    if own.is_closed.get() {
        return if has_callback {
            Err(closed_error())
        } else {
            Ok(rejected(closed_error()))
        };
    }
    let promise = own.read()?;
    if has_callback {
        return settle(promise, callback.clone());
    }
    Ok(promise)
}

/// `close(callback)`, or a promise without one.
fn close(call: &Call<'_>) -> Completion {
    let own = this(call)?;
    let callback = call.borrowed(0);
    if callback.is_undefined() {
        return own.close();
    }
    check_function(callback, "callback")?;
    settle(own.close()?, callback.clone())
}

/// `entries()`, an async generator that closes the directory at the end.
fn entries(call: &Call<'_>) -> Completion {
    let own = this(call)?;
    js::async_generator(|coroutine| async move {
        let mut result = Ok(Value::Undefined);
        loop {
            let entry = match own.read() {
                Ok(promise) => coroutine.await_value(promise).await,
                Err(error) => Err(error),
            };
            match entry {
                Ok(Value::Null) => break,
                Ok(entry) => {
                    if let Err(abrupt) = coroutine.async_yield_value(entry).await {
                        result = Err(abrupt);
                        break;
                    }
                }
                Err(error) => {
                    result = Err(error.into());
                    break;
                }
            }
        }
        coroutine.await_value(own.close()?).await?;
        result
    })
}

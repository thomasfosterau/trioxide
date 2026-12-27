//! `fs.promises.watch`: what changes, as an iterator.

use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Coroutine, Deferred, ErrorKind, Object, Throw, Value,
};

use super::{check_signal, tree};
use crate::{
    access::{call, get, is},
    common::process,
    errors::{
        MAX_SAFE_INTEGER, abort_error, check_boolean, check_integer, check_object, invalid_value,
    },
    fs::path::FilePath,
};

struct Options {
    encoding: Value,
    most: f64,
    fails: bool,
    persists: bool,
    signal: Value,
}

impl Options {
    fn check(options: &Value) -> Completion<Self> {
        let or = |value: Value, other: Value| if value.is_undefined() { other } else { value };
        let encoding = or(get!(options, "encoding"), "utf8".into());
        let most = or(get!(options, "maxQueue"), 2048.into());
        let overflow = or(get!(options, "overflow"), "ignore".into());
        let persistent = or(get!(options, "persistent"), true.into());
        let signal = get!(options, "signal");
        check_boolean(&persistent, "options.persistent")?;
        let most = check_integer(
            &most,
            "options.maxQueue",
            -MAX_SAFE_INTEGER,
            MAX_SAFE_INTEGER,
        )?;
        let fails = js::is_text(&overflow, "error");
        if !fails && !js::is_text(&overflow, "ignore") {
            let reason = "must be one of: 'ignore', 'error'";
            return Err(invalid_value("options.overflow", &overflow, reason));
        }
        check_signal(&signal)?;
        if js::to_boolean(&encoding) && !js::is_text(&encoding, "buffer") {
            let is_known = matches!(&encoding, Value::String(name)
                if crate::buffer::Encoding::named(name).is_some());
            if !is_known {
                // Node has these two the wrong way round.
                let name = js::to_string(&encoding)?.to_string();
                return Err(invalid_value(
                    &name,
                    &"encoding".into(),
                    "is invalid encoding",
                ));
            }
        }
        Ok(Self {
            encoding,
            most,
            fails,
            persists: js::to_boolean(&persistent),
            signal,
        })
    }

    fn abortion(&self) -> Completion<Throw> {
        Ok(Throw::new(abort_error(Some(&get!(
            &self.signal,
            "reason"
        )))?))
    }

    fn is_aborted(&self) -> Completion<bool> {
        Ok(!self.signal.is_nullish() && is!(&self.signal, "aborted"))
    }
}

#[derive(Default)]
struct Queue {
    events: RefCell<VecDeque<Value>>,
    failure: RefCell<Option<Value>>,
    waiting: RefCell<Option<Deferred>>,
}

impl Queue {
    fn wake(&self) {
        if let Some(waiting) = self.waiting.take() {
            waiting.resolve(Value::Undefined);
        }
    }

    fn fail(&self, error: Value) {
        self.failure.borrow_mut().get_or_insert(error);
        self.wake();
    }

    fn add(&self, options: &Options, call: &Call<'_>) -> Completion {
        #[expect(clippy::cast_precision_loss, reason = "a queue is not as long")]
        let length = self.events.borrow().len() as f64;
        if length < options.most {
            let event = Object::create(None);
            event.define_value("eventType", call.argument(0), Attributes::ALL);
            event.define_value("filename", call.argument(1), Attributes::ALL);
            self.events.borrow_mut().push_back(event.into());
        } else if options.fails {
            self.events.borrow_mut().clear();
            let message = format!("fs.watch() queued more than {} events", options.most);
            let code = "ERR_FS_WATCH_QUEUE_OVERFLOW";
            self.fail(js::coded_error(ErrorKind::Error, code, &message).into_value());
        } else {
            call!(&process()?, "emitWarning", "fs.watch maxQueue exceeded");
        }
        self.wake();
        Ok(Value::Undefined)
    }
}

/// What the generator does while something watches for it.
async fn go_on(
    own: &Coroutine,
    options: &Options,
    queue: &Queue,
) -> js::StatementCompletion<Value> {
    while !options.is_aborted()? {
        loop {
            let event = queue.events.borrow_mut().pop_front();
            let Some(event) = event else { break };
            own.async_yield_value(event).await?;
        }
        if let Some(error) = queue.failure.borrow().clone() {
            return Err(Throw::new(error).into());
        }
        if options.is_aborted()? {
            break;
        }
        let waiting = Deferred::new();
        let promise = waiting.promise();
        queue.waiting.replace(Some(waiting));
        own.await_value(promise).await?;
    }
    Err(options.abortion()?.into())
}

/// `fs.promises.watch(path, options)`.
pub(super) fn watch(call: &Call<'_>) -> Completion {
    let [path, given] = [call.argument(0), call.argument(1)];
    js::async_generator(|own| async move {
        let given = if given.is_undefined() {
            Object::new().into()
        } else {
            given
        };
        check_object(&given, "options")?;
        let recursive = get!(&given, "recursive");
        if !recursive.is_nullish() {
            check_boolean(&recursive, "options.recursive")?;
        }
        let path = FilePath::check(&path, "path")?;
        let options = Rc::new(Options::check(&given)?);
        if options.is_aborted()? {
            return Err(options.abortion()?.into());
        }
        let queue = Rc::new(Queue::default());
        let is_tree = js::to_boolean(&recursive);
        let watcher = if is_tree {
            tree::create(&given)?
        } else {
            super::new_file_watcher()?
        };
        let (own_queue, own_options) = (queue.clone(), options.clone());
        let add = js::native_closure("add", move |call| own_queue.add(&own_options, call));
        call!(&watcher, "on", "change", add);
        let own_queue = queue.clone();
        let fail = js::native_closure("", move |call| {
            own_queue.fail(call.argument(0));
            Ok(Value::Undefined)
        });
        call!(&watcher, "on", "error", fail);
        let (own_queue, own_watcher) = (queue.clone(), watcher.clone());
        let abort = js::native_closure("abort", move |_| {
            call!(&own_watcher, "close");
            own_queue.wake();
            Ok(Value::Undefined)
        });
        let abort = abort;
        let signal = &options.signal;
        if !signal.is_nullish() {
            let once = crate::common::object([("once", true.into())]);
            call!(signal, "addEventListener", "abort", abort.clone(), once);
        }
        let started = if is_tree {
            tree::start(&watcher, &path)
        } else {
            let encoding = options.encoding.clone();
            super::start_file(&watcher, &path, encoding, options.persists)
        };
        let outcome = match started {
            Ok(()) => {
                if is_tree {
                    // What was there before isn't new.
                    queue.events.borrow_mut().clear();
                }
                go_on(&own, &options, &queue).await
            }
            Err(error) => Err(error.into()),
        };
        call!(&watcher, "close");
        if !signal.is_nullish() {
            call!(signal, "removeEventListener", "abort", abort);
        }
        outcome
    })
}

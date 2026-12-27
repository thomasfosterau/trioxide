//! `fs.watchFile`: files, by looking at them again and again.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    time::Instant,
};

use trioxide_ecma::{
    self as js, Attributes, Call, Completion, Face, Header, Instance, Object, Value, ValueLink,
};

use super::{emit_later, nothing, state_of};
use crate::{
    access::{call, get, is},
    common::is_object,
    errors::{check_function, check_integer},
    events,
    fs::{
        path::{FilePath, absolute},
        stats::Stats,
        system,
    },
    hidden::state,
    reactor,
};

/// What a watcher keeps, which all who listen to one path share.
#[derive(Default)]
struct StatWatcher {
    header: Header,
    face: Face,
    path: RefCell<PathBuf>,
    is_bigint: Cell<bool>,
    timer: ValueLink,
    /// How many of those who listen keep the program running, and how many there are.
    references: Cell<i32>,
    listeners: Cell<i32>,
    is_stopped: Cell<bool>,
    stats: RefCell<Option<Stats>>,
    /// The code of what went wrong the last time.
    failure: Cell<Option<&'static str>>,
}

state!(
    StatWatcher,
    STAT_WATCHER,
    STAT_WATCHERS,
    [timer],
    |_this, _links| {}
);

thread_local!(static WATCHED: RefCell<HashMap<PathBuf, Value>> = RefCell::default());

impl StatWatcher {
    fn set_references(&self, count: i32) -> Completion<()> {
        self.references.set(count.max(0));
        self.refer_timer()
    }

    fn refer_timer(&self) -> Completion<()> {
        let timer = self.timer.get();
        if timer.is_undefined() {
            return Ok(());
        }
        if self.references.get() > 0 {
            call!(&timer, "ref");
        } else {
            call!(&timer, "unref");
        }
        Ok(())
    }

    /// One of those who listen, or all of them, no longer do.
    fn leave(&self, is_everyone: bool) -> Completion<()> {
        let (listeners, references) = if is_everyone {
            (0, 0)
        } else {
            (self.listeners.get() - 1, self.references.get() - 1)
        };
        self.listeners.set(listeners);
        self.set_references(references)
    }

    fn shown(&self, stats: Option<Stats>) -> Value {
        stats
            .unwrap_or_else(Stats::none)
            .into_value(self.is_bigint.get())
    }
}

fn look(watcher: &Value, interval: u64) -> Completion<()> {
    let state = state_of!(watcher, StatWatcher, STAT_WATCHER);
    let started = Instant::now();
    let path = state.path.borrow().clone();
    let watcher = watcher.clone();
    reactor::perform(
        "FSREQCALLBACK",
        move || std::fs::metadata(path).map(|found| Stats::of(&found)),
        move |outcome| {
            if state.is_stopped.get() {
                return Ok(Value::Undefined);
            }
            let own = watcher.clone();
            let again = js::native_closure("", move |_| {
                look(&own, interval)?;
                Ok(Value::Undefined)
            });
            let past = u64::try_from(started.elapsed().as_millis()).unwrap_or(0);
            let timer = js::set_host_timer(again, interval - past % interval);
            state.link_value(|it| &it.timer, timer);
            state.refer_timer()?;
            let outcome = outcome.map_err(|error| system::code(&error).0);
            found(&watcher, &state, outcome)?;
            Ok(Value::Undefined)
        },
    );
    Ok(())
}

fn found(
    watcher: &Value,
    state: &Instance<StatWatcher>,
    outcome: Result<Stats, &'static str>,
) -> Completion<()> {
    let before = state.stats.borrow().clone();
    let current = match outcome {
        Ok(current) => current,
        Err(code) => {
            if state.failure.replace(Some(code)) != Some(code) {
                let (now, before) = (state.shown(None), state.shown(before));
                call!(watcher, "emit", "change", now, before);
            }
            return Ok(());
        }
    };
    let has_failed = state.failure.take().is_some();
    state.stats.replace(Some(current.clone()));
    let has_changed = before
        .as_ref()
        .is_some_and(|before| !current.is_unchanged(before));
    if has_failed || has_changed {
        let (now, before) = (state.shown(Some(current)), state.shown(before));
        call!(watcher, "emit", "change", now, before);
    }
    Ok(())
}

fn class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = events::class()?;
        let made = js::native_class("StatWatcher", 2, Some(&parent), |_| {
            Err(crate::common::illegal_constructor())
        })?;
        let (class, prototype) = made;
        prototype.define_methods(&[
            // Old programs may call it.
            ("start", 0, nothing),
            ("stop", 0, |call| {
                let state = state_of!(call.this, StatWatcher, STAT_WATCHER);
                if !state.is_stopped.replace(true) {
                    js::clear_host_timer(&state.timer.get());
                    emit_later(call.this, "stop");
                }
                Ok(Value::Undefined)
            }),
            ("ref", 0, |call| {
                let state = state_of!(call.this, StatWatcher, STAT_WATCHER);
                let references = state.references.get();
                if references < state.listeners.get() {
                    state.set_references(references + 1)?;
                }
                Ok(call.this.clone())
            }),
            ("unref", 0, |call| {
                let state = state_of!(call.this, StatWatcher, STAT_WATCHER);
                state.set_references(state.references.get() - 1)?;
                Ok(call.this.clone())
            }),
        ]);
        class
    }))
}

fn create(path: PathBuf, given: Option<&Value>) -> Completion {
    let options = Object::new();
    options.define_value("interval", 5007, Attributes::ALL);
    options.define_value("persistent", true, Attributes::ALL);
    if let Some(given) = given {
        js::copy_data_properties(&options, given, &[])?;
    }
    let options = options.into();
    let watcher = super::new_emitter(&class()?)?;
    let state = StatWatcher::default();
    state.path.replace(path);
    state.is_bigint.set(is!(&options, "bigint"));
    state.listeners.set(1);
    state.references.set(is!(&options, "persistent").into());
    let interval = get!(&options, "interval");
    let interval = check_integer(&interval, "interval", 0.0, f64::from(u32::MAX))?;
    state.put_into(&watcher);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it has 32 bits"
    )]
    look(&watcher, (interval as u64).max(1))?;
    Ok(watcher)
}

fn watched(path: &std::path::Path) -> Option<Value> {
    WATCHED.with_borrow(|watched| watched.get(path).cloned())
}

/// `fs.watchFile(path, options, listener)`.
pub(super) fn watch_file(call: &Call<'_>) -> Completion {
    let path = absolute(&FilePath::check(call.borrowed(0), "path")?.own);
    let given = call.borrowed(1);
    let given = (is_object(given) && !crate::common::is_function(given)).then_some(given);
    let listener = call.borrowed(if given.is_some() { 2 } else { 1 });
    check_function(listener, "listener")?;
    let watcher = if let Some(watcher) = watched(&path) {
        let state = state_of!(&watcher, StatWatcher, STAT_WATCHER);
        state.listeners.update(|count| count + 1);
        state.set_references(state.references.get() + 1)?;
        watcher
    } else {
        let watcher = create(path.clone(), given)?;
        WATCHED.with_borrow_mut(|watched| watched.insert(path, watcher.clone()));
        watcher
    };
    call!(&watcher, "addListener", "change", listener.clone());
    Ok(watcher)
}

fn count(watcher: &Value) -> Completion<f64> {
    js::to_number(&call!(watcher, "listenerCount", "change"))
}

/// `fs.unwatchFile(path, listener)`.
pub(super) fn unwatch_file(call: &Call<'_>) -> Completion {
    let path = absolute(&FilePath::check(call.borrowed(0), "path")?.own);
    let Some(watcher) = watched(&path) else {
        return Ok(Value::Undefined);
    };
    let state = state_of!(&watcher, StatWatcher, STAT_WATCHER);
    let listener = call.borrowed(1);
    if crate::common::is_function(listener) {
        let before = count(&watcher)?;
        call!(&watcher, "removeListener", "change", listener.clone());
        if count(&watcher)? < before {
            state.leave(false)?;
        }
    } else {
        call!(&watcher, "removeAllListeners", "change");
        state.leave(true)?;
    }
    if count(&watcher)? == 0.0 {
        call!(&watcher, "stop");
        WATCHED.with_borrow_mut(|watched| watched.remove(&path));
    }
    Ok(Value::Undefined)
}

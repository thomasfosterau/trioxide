//! `fs.watch`, `fs.watchFile` and `fs.promises.watch`.

mod iterate;
mod poll;
mod system;
mod tree;

use std::{cell::Cell, path::Path};

use trioxide_ecma::{self as js, Attributes, Call, Completion, Face, Header, Object, Value};

use super::{arguments, path::FilePath, system as files};
use crate::{
    access::{call, get, is, put},
    common::{closure, is_function},
    errors::{self, invalid_type},
    events,
    hidden::state,
    optional,
};

/// What a watcher of one file or directory keeps.
#[derive(Default)]
struct FileWatcher {
    header: Header,
    face: Face,
    /// The number of what watches, or 0 once it is closed.
    id: Cell<u32>,
}

state!(
    FileWatcher,
    FILE_WATCHER,
    FILE_WATCHERS,
    [],
    |_this, _links| {}
);

/// The state behind a watcher.
macro_rules! state_of {
    ($watcher:expr, $state:ident, $key:ident) => {
        js::instance_behind::<$state>(&js::get_v_at(
            $watcher,
            js::site!(symbol $key.with(Clone::clone)),
        )?)
        .ok_or_else(|| js::type_error("Illegal invocation"))?
    };
}
use state_of;

/// Makes an object of a class that only the library makes objects of.
fn new_emitter(class: &Object) -> Completion {
    let prototype = get!(&class.into(), "prototype");
    let emitter = Object::create(prototype.as_object().cloned()).into();
    events::start(&emitter, &Value::Undefined)?;
    Ok(emitter)
}

/// Watches a path until [`system::stop`], and says whether each change is a new name, and of what.
fn start(
    path: &FilePath,
    changed: impl Fn(bool, Vec<u8>) -> Completion<()> + 'static,
) -> Completion<u32> {
    let error = match system::start(&path.own, changed) {
        Ok(id) => return Ok(id),
        Err(error) => error,
    };
    let (code, number) = files::code(&error);
    let error = errors::of_file(code, number, "watch", Some(path.shown()), None).into_value();
    if code == "ENOSPC" {
        let shown = js::to_string(&path.shown())?;
        let message = "ENOSPC: System limit for number of file watchers reached";
        put!(&error, "message", format!("{message}, watch '{shown}'"));
    }
    put!(&error, "filename", path.value.clone());
    Err(js::Throw::new(error))
}

const fn kind(is_rename: bool) -> &'static str {
    if is_rename { "rename" } else { "change" }
}

/// The name of what changed as the program wants it.
fn named(name: Vec<u8>, encoding: &Value) -> Completion {
    if js::is_text(encoding, "buffer") {
        return Ok(crate::buffer::create(name));
    }
    if !js::to_boolean(encoding) || js::is_text(encoding, "utf8") {
        return Ok(String::from_utf8_lossy(&name).into_owned().into());
    }
    Ok(call!(
        &crate::buffer::create(name),
        "toString",
        encoding.clone()
    ))
}

fn start_file(watcher: &Value, path: &FilePath, encoding: Value, persists: bool) -> Completion<()> {
    let own = watcher.clone();
    let id = start(path, move |is_rename, name| {
        // What was found before it closed may come after that.
        if state_of!(&own, FileWatcher, FILE_WATCHER).id.get() != 0 {
            let name = named(name, &encoding)?;
            call!(&own, "emit", "change", kind(is_rename), name);
        }
        Ok(())
    })?;
    state_of!(watcher, FileWatcher, FILE_WATCHER).id.set(id);
    if !persists {
        call!(watcher, "unref");
    }
    Ok(())
}

#[expect(clippy::unnecessary_wraps, reason = "JavaScript calls it")]
fn nothing(_: &Call<'_>) -> Completion {
    Ok(Value::Undefined)
}

fn refer(call: &Call<'_>, is_referenced: bool) -> Completion {
    let id = state_of!(call.this, FileWatcher, FILE_WATCHER).id.get();
    if id != 0 {
        system::refer(id, is_referenced);
    }
    Ok(call.this.clone())
}

/// Emits an event without arguments once what runs now is done.
fn emit_later(emitter: &Value, name: &'static str) {
    let emitter = emitter.clone();
    js::next_tick(move || Ok(call!(&emitter, "emit", name)));
}

/// The class of what `fs.watch` returns.
fn file_watcher() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = events::class()?;
        let made = js::native_class("FSWatcher", 0, Some(&parent), |_| {
            Err(crate::common::illegal_constructor())
        })?;
        let (class, prototype) = made;
        prototype.define_methods(&[
            // Old programs may call it.
            ("start", 0, nothing),
            ("close", 0, |call| {
                let id = state_of!(call.this, FileWatcher, FILE_WATCHER).id.take();
                if id != 0 {
                    system::stop(id);
                    emit_later(call.this, "close");
                }
                Ok(Value::Undefined)
            }),
            ("ref", 0, |call| refer(call, true)),
            ("unref", 0, |call| refer(call, false)),
        ]);
        class
    }))
}

fn new_file_watcher() -> Completion {
    let watcher = new_emitter(&file_watcher()?)?;
    FileWatcher::default().put_into(&watcher);
    Ok(watcher)
}

fn check_signal(signal: &Value) -> Completion<()> {
    let is_signal = match signal {
        Value::Undefined | Value::Null => true,
        Value::Object(object) => object.has_property(&js::key!("aborted"))?,
        _ => false,
    };
    if is_signal {
        return Ok(());
    }
    let expected = "an instance of AbortSignal";
    Err(invalid_type("options.signal", expected, signal))
}

/// `fs.watch(path, options, listener)`.
fn watch(call: &Call<'_>) -> Completion {
    let [path, given, mut listener] = [0, 1, 2].map(|index| call.argument(index));
    if is_function(&given) {
        listener = given.clone();
    }
    let options = Object::new();
    options.define_value("persistent", true, Attributes::ALL);
    options.define_value("recursive", false, Attributes::ALL);
    js::copy_data_properties(&options, &arguments::options_object(&given)?, &[])?;
    let options = options.into();
    let path = FilePath::check(&path, "path")?;
    let watcher = if is!(&options, "recursive") {
        let watcher = tree::create(&options)?;
        tree::start(&watcher, &path)?;
        watcher
    } else {
        let watcher = new_file_watcher()?;
        let encoding = get!(&options, "encoding");
        start_file(&watcher, &path, encoding, is!(&options, "persistent"))?;
        watcher
    };
    if js::to_boolean(&listener) {
        call!(&watcher, "addListener", "change", listener);
    }
    let signal = get!(&options, "signal");
    if !js::to_boolean(&signal) {
        return Ok(watcher);
    }
    if is!(&signal, "aborted") {
        let own = watcher.clone();
        js::next_tick(move || Ok(call!(&own, "close")));
        return Ok(watcher);
    }
    let close = closure("close", [&watcher], |call| {
        let [watcher] = call.values();
        Ok(call!(watcher, "close"))
    });
    call!(&signal, "addEventListener", "abort", close.clone());
    let forget = closure("", [&signal, &close], |call| {
        let [signal, close] = call.values();
        Ok(call!(signal, "removeEventListener", "abort", close.clone()))
    });
    call!(&watcher, "once", "close", forget);
    Ok(watcher)
}

fn text_of(path: &Path) -> Value {
    path.to_string_lossy().into_owned().into()
}

/// Adds the functions to `node:fs` and `node:fs/promises`.
pub fn exports(_: &Call<'_>) -> Completion {
    let made = crate::exports!({
        let own = Object::new();
        own.define_functions(&[
            ("unwatchFile", 2, poll::unwatch_file),
            ("watch", 3, watch),
            ("watchFile", 3, poll::watch_file),
        ]);
        optional::provide_part("watch".into(), own.into());
        let iterate = js::native_method("watch", 1, iterate::watch);
        optional::provide_part("watch/promises".into(), iterate);
        Object::new()
    });
    Ok(made.into())
}

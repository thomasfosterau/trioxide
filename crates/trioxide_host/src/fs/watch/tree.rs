//! Watching all that is in a directory, which Linux can't by itself, with a watcher for each file
//! and directory.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs::Metadata,
    io,
    path::{Path, PathBuf},
};

use trioxide_ecma::{self as js, Completion, Face, Header, Instance, Object, Value};

use super::{state_of, system, text_of};
use crate::{
    access::{call, get, put},
    errors::{check_boolean, invalid_value},
    events,
    fs::{
        failure::{At, Explain, Names, Outcome},
        path::{FilePath, absolute},
    },
    hidden::state,
};

struct Entry {
    id: u32,
    is_link: bool,
}

/// What a watcher of a directory and all in it keeps.
#[derive(Default)]
struct TreeWatcher {
    header: Header,
    face: Face,
    persists: Cell<bool>,
    root: RefCell<PathBuf>,
    is_file: Cell<bool>,
    is_closed: Cell<bool>,
    entries: RefCell<BTreeMap<PathBuf, Entry>>,
}

state!(
    TreeWatcher,
    TREE_WATCHER,
    TREE_WATCHERS,
    [],
    |_this, _links| {}
);

fn is_missing(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
}

fn explain<T>(outcome: Outcome<T>, path: &Path) -> Completion<T> {
    let names = Names::of(&FilePath::of(path.to_string_lossy().as_ref().into()));
    outcome.map_err(|failure| failure.explain(&names))
}

fn emit(watcher: &Value, kind: &'static str, name: &Path) -> Completion<()> {
    call!(watcher, "emit", "change", kind, text_of(name));
    Ok(())
}

fn emit_error(watcher: &Value, error: js::Throw) -> Completion<()> {
    call!(watcher, "emit", "error", error.into_value());
    Ok(())
}

fn class() -> Completion<Object> {
    Ok(crate::exports!({
        let parent = events::class()?;
        let made = js::native_class("FSWatcher", 1, Some(&parent), |_| {
            Err(crate::common::illegal_constructor())
        })?;
        let (class, prototype) = made;
        prototype.define_methods(&[
            ("close", 0, |call| {
                let state = state_of!(call.this, TreeWatcher, TREE_WATCHER);
                if !state.is_closed.replace(true) {
                    for entry in state.entries.take().into_values() {
                        system::stop(entry.id);
                    }
                    call!(call.this, "emit", "close");
                }
                Ok(Value::Undefined)
            }),
            ("ref", 0, |call| refer(call, true)),
            ("unref", 0, |call| refer(call, false)),
        ]);
        class
    }))
}

fn refer(call: &js::Call<'_>, is_referenced: bool) -> Completion {
    let state = state_of!(call.this, TreeWatcher, TREE_WATCHER);
    for entry in state.entries.borrow().values() {
        system::refer(entry.id, is_referenced);
    }
    Ok(call.this.clone())
}

/// Makes a watcher that has not started.
pub(super) fn create(options: &Value) -> Completion {
    let recursive = get!(options, "recursive");
    if !recursive.is_nullish() {
        check_boolean(&recursive, "options.recursive")?;
    }
    let persistent = get!(options, "persistent");
    if !persistent.is_nullish() {
        check_boolean(&persistent, "options.persistent")?;
    }
    super::check_signal(&get!(options, "signal"))?;
    let encoding = get!(options, "encoding");
    if !encoding.is_nullish() && !matches!(encoding, Value::String(_)) {
        return Err(invalid_value("options.encoding", &encoding, "is invalid"));
    }
    let watcher = super::new_emitter(&class()?)?;
    let state = TreeWatcher::default();
    let persists = persistent.is_nullish() || js::to_boolean(&persistent);
    state.persists.set(persists);
    state.put_into(&watcher);
    Ok(watcher)
}

pub(super) fn start(watcher: &Value, path: &FilePath) -> Completion<()> {
    let state = state_of!(watcher, TreeWatcher, TREE_WATCHER);
    let root = absolute(&path.own);
    state.root.replace(root.clone());
    let found = match std::fs::metadata(&root) {
        Ok(found) => found,
        Err(error) if is_missing(&error) => {
            let Err(error) = explain(Err::<(), _>(error).at("stat"), &root) else {
                return Ok(());
            };
            let error = error.into_value();
            put!(&error, "filename", text_of(&root));
            return Err(js::Throw::new(error));
        }
        // Node says nothing of what else goes wrong here.
        Err(_) => return Ok(()),
    };
    state.is_file.set(found.is_file());
    if add(watcher, &state, &root, false).is_ok() && found.is_dir() {
        enter(watcher, &state, &root)?;
    }
    Ok(())
}

/// Watches what is new in a directory.
fn enter(watcher: &Value, state: &Instance<TreeWatcher>, directory: &Path) -> Completion<()> {
    let entries = std::fs::read_dir(directory).and_then(Iterator::collect::<io::Result<Vec<_>>>);
    let entries = match explain(entries.at("scandir"), directory) {
        Ok(entries) => entries,
        Err(error) => return emit_error(watcher, error),
    };
    for entry in entries {
        if state.is_closed.get() {
            return Ok(());
        }
        let path = entry.path();
        if state.entries.borrow().contains_key(&path) {
            continue;
        }
        emit(watcher, "rename", &below(state, &path))?;
        let kind = entry.file_type();
        let is_link = kind.as_ref().is_ok_and(std::fs::FileType::is_symlink);
        // It may be gone already.
        let is_there = match std::fs::metadata(&path) {
            Ok(_) => true,
            Err(error) if is_missing(&error) => false,
            Err(error) => {
                if let Err(error) = explain(Err::<(), _>(error).at("stat"), &path) {
                    emit_error(watcher, error)?;
                }
                false
            }
        };
        if !is_there {
            continue;
        }
        if let Err(error) = add(watcher, state, &path, is_link) {
            let error = error.into_value();
            if !js::is_text(&get!(&error, "code"), "ENOENT") {
                call!(watcher, "emit", "error", error);
            }
        } else if kind.is_ok_and(|kind| kind.is_dir()) {
            enter(watcher, state, &path)?;
        }
    }
    Ok(())
}

/// A path as the program sees it, which is from the root.
fn below(state: &Instance<TreeWatcher>, path: &Path) -> PathBuf {
    let root = state.root.borrow();
    path.strip_prefix(&*root).unwrap_or(path).to_owned()
}

fn add(
    watcher: &Value,
    state: &Instance<TreeWatcher>,
    path: &Path,
    is_link: bool,
) -> Completion<()> {
    if state.is_closed.get() || state.entries.borrow().contains_key(path) {
        return Ok(());
    }
    let (own, own_path) = (watcher.clone(), path.to_owned());
    let named = FilePath::of(path.to_string_lossy().as_ref().into());
    let id = super::start(&named, move |_, _| changed(&own, &own_path))?;
    if !state.persists.get() {
        system::refer(id, false);
    }
    let mut entries = state.entries.borrow_mut();
    entries.insert(path.to_owned(), Entry { id, is_link });
    Ok(())
}

fn changed(watcher: &Value, path: &Path) -> Completion<()> {
    let state = state_of!(watcher, TreeWatcher, TREE_WATCHER);
    let is_link = match state.entries.borrow().get(path) {
        Some(entry) => entry.is_link,
        None => return Ok(()),
    };
    let name = below(&state, path);
    let Ok(found) = std::fs::metadata(path) else {
        let own = state.entries.borrow_mut().remove(path);
        if let Some(entry) = own {
            system::stop(entry.id);
        }
        emit(watcher, "rename", &name)?;
        leave(&state, path);
        return Ok(());
    };
    if path == *state.root.borrow() && state.is_file.get() {
        return emit(
            watcher,
            "change",
            Path::new(path.file_name().unwrap_or_default()),
        );
    }
    if is_link {
        return emit(watcher, "rename", &name);
    }
    if Metadata::is_dir(&found) {
        return enter(watcher, &state, path);
    }
    emit(watcher, "change", &name)
}

/// Stops watching what was in a directory that is gone.
fn leave(state: &Instance<TreeWatcher>, directory: &Path) {
    state.entries.borrow_mut().retain(|path, entry| {
        let stays = !path.starts_with(directory);
        if !stays {
            system::stop(entry.id);
        }
        stays
    });
}

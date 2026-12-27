//! `native:watch`: what changes in files and directories, for `fs.watch`.
//!
//! Like libuv this has one inotify instance for all that a thread watches, and reports what
//! that does as it does. Other systems have none of this yet.

use trioxide_ecma::{Call, Completion};

#[cfg(any(target_os = "linux", target_os = "android"))]
use linux as system;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
use other as system;

/// `start(path, changed)`: the number of a new watcher, which keeps the program running, or
/// what `native:fs` returns for errors. It calls `changed(isRename, name)`, whose name is bytes.
pub fn start(call: &Call<'_>) -> Completion {
    Ok(system::start(call))
}

/// `stop(watcher)`.
pub fn stop(call: &Call<'_>) -> Completion {
    system::stop(call)
}

/// `reference(watcher, isReferenced)`: whether a watcher keeps the program running.
pub fn reference(call: &Call<'_>) -> Completion {
    system::reference(call)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux {
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
        io,
        mem::MaybeUninit,
        os::fd::OwnedFd,
        rc::Rc,
    };

    use rustix::{
        fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags},
        io::Errno,
    };
    use tokio::io::{Interest, unix::AsyncFd};
    use trioxide_ecma::{self as js, Call, Completion, Value};

    use crate::{buffer, fs, reactor::reactor};

    struct Watcher {
        id: u32,
        /// The last part of its path, which is the name of what changes if that is the file.
        name: Rc<[u8]>,
        changed: Value,
    }

    #[derive(Default)]
    struct Watched {
        instance: RefCell<Option<Rc<AsyncFd<OwnedFd>>>>,
        /// By the number that inotify gives a file, which all watchers of it share.
        watchers: RefCell<HashMap<i32, Vec<Watcher>>>,
        /// The numbers of the files, and whether each watcher keeps the program running.
        files: RefCell<HashMap<u32, (i32, bool)>>,
        last_id: Cell<u32>,
    }

    thread_local! {
        static WATCHED: Watched = Watched::default();
    }

    impl Watched {
        fn instance(&self) -> io::Result<Rc<AsyncFd<OwnedFd>>> {
            if let Some(instance) = &*self.instance.borrow() {
                return Ok(instance.clone());
            }
            let reactor = reactor();
            let _guard = reactor.runtime.enter();
            let own = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
            // SAFETY: the descriptor is the instance's own, which has no other until it closes.
            let own = unsafe { AsyncFd::register_with_interest(own, Interest::READABLE) }?;
            let instance = Rc::new(own);
            reactor.tasks.spawn_local(listen(instance.clone()));
            *self.instance.borrow_mut() = Some(instance.clone());
            Ok(instance)
        }

        fn add(&self, path: &std::path::Path, changed: Value) -> io::Result<u32> {
            let flags = WatchFlags::ATTRIB
                | WatchFlags::CREATE
                | WatchFlags::MODIFY
                | WatchFlags::DELETE
                | WatchFlags::DELETE_SELF
                | WatchFlags::MOVE_SELF
                | WatchFlags::MOVED_FROM
                | WatchFlags::MOVED_TO;
            let file = inotify::add_watch(self.instance()?.get_ref(), path, flags)?;
            let id = self.last_id.get() + 1;
            self.last_id.set(id);
            let name = path.file_name().unwrap_or(path.as_os_str());
            let name = name.as_encoded_bytes().into();
            self.watchers
                .borrow_mut()
                .entry(file)
                .or_default()
                .push(Watcher { id, name, changed });
            self.files.borrow_mut().insert(id, (file, true));
            reactor().pending.update(|count| count + 1);
            Ok(id)
        }

        fn remove(&self, id: u32) {
            self.refer(id, false);
            let Some((file, _)) = self.files.borrow_mut().remove(&id) else {
                return;
            };
            let mut all = self.watchers.borrow_mut();
            let Some(watchers) = all.get_mut(&file) else {
                return;
            };
            watchers.retain(|watcher| watcher.id != id);
            if watchers.is_empty() {
                all.remove(&file);
                if let Some(instance) = &*self.instance.borrow() {
                    // It fails for a file that is gone.
                    let _ = inotify::remove_watch(instance.get_ref(), file);
                }
            }
        }

        fn refer(&self, id: u32, is_referenced: bool) {
            if let Some((_, own)) = self.files.borrow_mut().get_mut(&id)
                && *own != is_referenced
            {
                *own = is_referenced;
                let change = if is_referenced { 1 } else { -1 };
                reactor()
                    .pending
                    .update(|count| count.saturating_add_signed(change));
            }
        }

        fn report(&self, event: &inotify::Event<'_>) {
            let changes = ReadFlags::ATTRIB | ReadFlags::MODIFY;
            let is_rename = !changes.contains(event.events());
            for watcher in self
                .watchers
                .borrow()
                .get(&event.wd())
                .into_iter()
                .flatten()
            {
                let name = match event.file_name() {
                    Some(name) => name.to_bytes().into(),
                    None => watcher.name.clone(),
                };
                reactor().emit(&watcher.changed, move || {
                    vec![is_rename.into(), buffer::create(name.to_vec())]
                });
            }
        }
    }

    async fn listen(instance: Rc<AsyncFd<OwnedFd>>) {
        let mut bytes = [MaybeUninit::uninit(); 4096];
        while let Ok(mut ready) = instance.readable().await {
            let mut events = inotify::Reader::new(instance.get_ref(), &mut bytes);
            loop {
                match events.next() {
                    Ok(event) => WATCHED.with(|watched| watched.report(&event)),
                    Err(Errno::INTR) => {}
                    Err(Errno::AGAIN) => break,
                    Err(_) => return,
                }
            }
            ready.clear_ready();
        }
    }

    pub fn start(call: &Call<'_>) -> Value {
        let path = fs::path_of(call.borrowed(0));
        let changed = js::bind_async_operation(call.argument(1), "FSEVENTWRAP", false);
        WATCHED.with(|watched| {
            watched
                .add(&path, changed)
                .map_or_else(|error| fs::listed(&error, "watch"), Value::from)
        })
    }

    pub fn stop(call: &Call<'_>) -> Completion {
        let id = js::to_uint32(&call.argument(0))?;
        WATCHED.with(|watched| watched.remove(id));
        Ok(Value::Undefined)
    }

    pub fn reference(call: &Call<'_>) -> Completion {
        let id = js::to_uint32(&call.argument(0))?;
        let is_referenced = js::to_boolean(&call.argument(1));
        WATCHED.with(|watched| watched.refer(id, is_referenced));
        Ok(Value::Undefined)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
#[expect(clippy::unnecessary_wraps, reason = "like those of Linux")]
mod other {
    use trioxide_ecma::{self as js, Call, Completion, Value};

    pub fn start(_: &Call<'_>) -> Value {
        let number = if cfg!(target_os = "macos") {
            -78
        } else {
            -4054
        };
        let parts = ["ENOSYS".into(), number.into(), "watch".into()];
        js::create_array_from_list(parts).into()
    }

    pub fn stop(_: &Call<'_>) -> Completion {
        Ok(Value::Undefined)
    }

    pub fn reference(_: &Call<'_>) -> Completion {
        Ok(Value::Undefined)
    }
}

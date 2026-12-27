//! What `node:process` asks the system: signals, among others.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

use tokio::task::AbortHandle;
use trioxide_ecma::{self as js, Call, Completion, Object, Value};

use crate::reactor::reactor;

/// The signals that are watched, by name: whether something still listens, and the task.
type Watched = HashMap<String, (std::rc::Rc<Cell<bool>>, AbortHandle)>;

thread_local!(static WATCHED: RefCell<Watched> = RefCell::default());

/// Calls `received` whenever the process gets the signal. Returns whether that signal can be
/// watched.
#[cfg(unix)]
pub(super) fn watch(name: &str, received: &Value) -> bool {
    use tokio::signal::unix::{SignalKind, signal};

    let kind = match name {
        "SIGALRM" => SignalKind::alarm(),
        "SIGCHLD" => SignalKind::child(),
        "SIGHUP" => SignalKind::hangup(),
        "SIGINT" => SignalKind::interrupt(),
        "SIGIO" => SignalKind::io(),
        "SIGPIPE" => SignalKind::pipe(),
        "SIGQUIT" => SignalKind::quit(),
        "SIGTERM" => SignalKind::terminate(),
        "SIGUSR1" => SignalKind::user_defined1(),
        "SIGUSR2" => SignalKind::user_defined2(),
        "SIGWINCH" => SignalKind::window_change(),
        _ => return false,
    };
    if let Some((is_heard, _)) = WATCHED.with_borrow(|watched| watched.get(name).cloned()) {
        is_heard.set(true);
        return true;
    }
    let received = received.clone();
    let reactor = reactor();
    let _guard = reactor.runtime.enter();
    let Ok(mut signals) = signal(kind) else {
        return false;
    };
    let is_heard = std::rc::Rc::new(Cell::new(true));
    let own = is_heard.clone();
    let task = reactor.tasks.spawn_local(async move {
        while signals.recv().await.is_some() {
            if !own.get() {
                // The system's own reaction, which can't be restored.
                js::flush_output();
                std::process::exit(128 + kind.as_raw_value());
            }
            if [
                SignalKind::interrupt(),
                SignalKind::quit(),
                SignalKind::terminate(),
            ]
            .contains(&kind)
            {
                js::end_replicas();
            }
            self::reactor().emit(&received, Vec::new);
        }
    });
    WATCHED.with_borrow_mut(|watched| {
        watched.insert(name.to_owned(), (is_heard, task.abort_handle()))
    });
    true
}

/// Calls `received` whenever the process gets the signal, which is only Ctrl+C here. Returns
/// whether that signal can be watched.
#[cfg(not(unix))]
pub(super) fn watch(name: &str, received: &Value) -> bool {
    if name != "SIGINT" {
        return false;
    }
    if let Some((is_heard, _)) = WATCHED.with_borrow(|watched| watched.get(name).cloned()) {
        is_heard.set(true);
        return true;
    }
    let received = received.clone();
    let is_heard = std::rc::Rc::new(Cell::new(true));
    let own = is_heard.clone();
    let task = reactor().tasks.spawn_local(async move {
        while tokio::signal::ctrl_c().await.is_ok() {
            if !own.get() {
                js::flush_output();
                std::process::exit(130);
            }
            js::end_replicas();
            self::reactor().emit(&received, Vec::new);
        }
    });
    WATCHED.with_borrow_mut(|watched| {
        watched.insert(name.to_owned(), (is_heard, task.abort_handle()))
    });
    true
}

/// Leaves the signal to the system again.
pub(super) fn unwatch(name: &str) {
    WATCHED.with_borrow(|watched| {
        if let Some((is_heard, _)) = watched.get(name) {
            is_heard.set(false);
        }
    });
}

/// Sends the signal of that number to a process, or with 0 only looks whether the process is
/// there. Returns 0 or the number of the error.
#[cfg(unix)]
pub(super) fn kill(process: i32, signal: i32) -> i32 {
    use rustix::process::{Pid, Signal, kill_process, test_kill_process};

    let Some(process) = Pid::from_raw(process) else {
        return rustix::io::Errno::SRCH.raw_os_error();
    };
    let result = match Signal::from_named_raw(signal) {
        Some(signal) => kill_process(process, signal),
        None if signal == 0 => test_kill_process(process),
        None => Err(rustix::io::Errno::INVAL),
    };
    result.map_or_else(rustix::io::Errno::raw_os_error, |()| 0)
}

/// Nothing here sends signals.
#[cfg(not(unix))]
pub(super) const fn kill(_: i32, _: i32) -> i32 {
    22
}

/// What Node calls the processor.
pub(super) fn architecture() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        "powerpc64" => "ppc64",
        "loongarch64" => "loong64",
        arch => arch,
    }
}

/// The path of the program.
pub(super) fn executable() -> String {
    let path = std::env::current_exe().unwrap_or_default();
    path.to_string_lossy().into_owned()
}

/// Whether it could.
pub(super) fn change_directory(path: &str) -> bool {
    std::env::set_current_dir(path).is_ok()
}

/// The number of the process that started this one.
pub(super) fn parent() -> u32 {
    #[cfg(unix)]
    let parent = std::os::unix::process::parent_id();
    #[cfg(not(unix))]
    let parent = 0;
    parent
}

/// Ends the process as a crash.
pub(super) fn abort() -> ! {
    js::flush_output();
    std::process::abort()
}

/// A module without anything to import: programs have it with `node:process`, unless they are for
/// where there are no processes.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(Object::new().into())
}

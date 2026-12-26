//! `native:process`: signals, and what else `node:process` asks the system.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

use tokio::task::AbortHandle;
use trioxide_ecma::{self as js, Call, Completion, Value};

use crate::reactor::reactor;

/// The signals that are watched, by name: whether something still listens, and the task.
type Watched = HashMap<String, (std::rc::Rc<Cell<bool>>, AbortHandle)>;

thread_local!(static WATCHED: RefCell<Watched> = RefCell::default());

/// `watch(signal, received)`: calls `received` whenever the process gets the signal. Returns
/// whether that signal can be watched.
#[cfg(unix)]
pub fn watch(call: &Call<'_>) -> Completion {
    use tokio::signal::unix::{SignalKind, signal};

    let name = crate::text(call, 0)?.to_string();
    let kind = match &*name {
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
        _ => return Ok(false.into()),
    };
    if let Some((is_heard, _)) = WATCHED.with_borrow(|watched| watched.get(&name).cloned()) {
        is_heard.set(true);
        return Ok(true.into());
    }
    let received = call.argument(1);
    let reactor = reactor();
    let _guard = reactor.runtime.enter();
    let Ok(mut signals) = signal(kind) else {
        return Ok(false.into());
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
    WATCHED.with_borrow_mut(|watched| watched.insert(name, (is_heard, task.abort_handle())));
    Ok(true.into())
}

/// `watch(signal, received)`: calls `received` whenever the process gets the signal, which is
/// only Ctrl+C here. Returns whether that signal can be watched.
#[cfg(not(unix))]
pub fn watch(call: &Call<'_>) -> Completion {
    let name = crate::text(call, 0)?.to_string();
    if name != "SIGINT" {
        return Ok(false.into());
    }
    if let Some((is_heard, _)) = WATCHED.with_borrow(|watched| watched.get(&name).cloned()) {
        is_heard.set(true);
        return Ok(true.into());
    }
    let received = call.argument(1);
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
    WATCHED.with_borrow_mut(|watched| watched.insert(name, (is_heard, task.abort_handle())));
    Ok(true.into())
}

/// `unwatch(signal)`: leaves the signal to the system again.
pub fn unwatch(call: &Call<'_>) -> Completion {
    let name = crate::text(call, 0)?.to_string();
    WATCHED.with_borrow(|watched| {
        if let Some((is_heard, _)) = watched.get(&name) {
            is_heard.set(false);
        }
    });
    Ok(Value::Undefined)
}

/// `kill(process, signal)`: sends the signal of that number, or with 0 only looks whether the
/// process is there. Returns 0 or the number of the error.
#[cfg(unix)]
pub fn kill(call: &Call<'_>) -> Completion {
    use rustix::process::{Pid, Signal, kill_process, test_kill_process};

    let process = js::to_int32(&call.argument(0))?;
    let signal = js::to_int32(&call.argument(1))?;
    let Some(process) = Pid::from_raw(process) else {
        return Ok(rustix::io::Errno::SRCH.raw_os_error().into());
    };
    let result = match Signal::from_named_raw(signal) {
        Some(signal) => kill_process(process, signal),
        None if signal == 0 => test_kill_process(process),
        None => Err(rustix::io::Errno::INVAL),
    };
    Ok(result
        .map_or_else(rustix::io::Errno::raw_os_error, |()| 0)
        .into())
}

/// `kill(process, signal)`, which nothing here does.
#[cfg(not(unix))]
pub fn kill(_: &Call<'_>) -> Completion {
    Ok(22.into())
}

/// `listen(emit)`: `emit(name, arguments)` is called with the events of `process` that the
/// runtime causes, and says whether something listened.
pub fn listen(call: &Call<'_>) -> Completion {
    js::set_process_events(call.argument(0));
    Ok(Value::Undefined)
}

/// `architecture()`: what Node calls the processor.
pub fn architecture(_: &Call<'_>) -> Completion {
    Ok(match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        "powerpc64" => "ppc64",
        "loongarch64" => "loong64",
        arch => arch,
    }
    .into())
}

/// `executable()`: the path of the program.
pub fn executable(_: &Call<'_>) -> Completion {
    let path = std::env::current_exe().unwrap_or_default();
    Ok(path.to_string_lossy().into_owned().into())
}

/// `change_directory(path)`: whether it could.
pub fn change_directory(call: &Call<'_>) -> Completion {
    let path = crate::text(call, 0)?.to_string();
    Ok(std::env::set_current_dir(path).is_ok().into())
}

/// `parent()`: the number of the process that started this one.
pub fn parent(_: &Call<'_>) -> Completion {
    #[cfg(unix)]
    let parent = std::os::unix::process::parent_id();
    #[cfg(not(unix))]
    let parent = 0;
    Ok(parent.into())
}

/// `abort()`: ends the process as a crash.
pub fn abort(_: &Call<'_>) -> Completion {
    js::flush_output();
    std::process::abort()
}

/// `mask(mode)`: sets the permissions that new files don't get, or leaves them if there is no
/// mode, and returns what they were.
pub fn mask(call: &Call<'_>) -> Completion {
    #[cfg(unix)]
    {
        use rustix::{fs::Mode, process::umask};

        let own = match call.argument(0) {
            Value::Undefined => {
                let old = umask(Mode::empty());
                umask(old);
                old
            }
            mode => umask(Mode::from_bits_truncate(js::to_uint32(&mode)?)),
        };
        Ok(f64::from(own.bits()).into())
    }
    #[cfg(not(unix))]
    Ok(js::to_uint32(&call.argument(0))?.into())
}

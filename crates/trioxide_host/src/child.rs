//! `native:child`: other programs, for `node:child_process`. Only Unix has them so far.
//!
//! A program's pipes are pairs of Unix sockets, as in Node. The own end of each is a descriptor
//! here, which `native:tcp` makes a stream of.

use std::io;

#[cfg(unix)]
pub use unix::{kill, reference, run, spawn};

use trioxide_ecma::{self as js, Call, Completion, Value};

/// An error, as its number.
fn failure(error: &io::Error) -> Value {
    // As libuv, where the system gave none.
    let number = error.raw_os_error().map_or(-4094, |number| -number);
    number.into()
}

/// `has_module(path)`: whether the program has the module at a path, and so can run it as another
/// process.
pub fn has_module(call: &Call<'_>) -> Completion {
    let path = crate::text(call, 0)?.to_string();
    Ok(js::has_process_module(&path).into())
}

#[cfg(unix)]
mod unix {
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
        io,
        mem::ManuallyDrop,
        os::{
            fd::{AsFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd},
            unix::{
                net::UnixStream,
                process::{CommandExt, ExitStatusExt},
            },
        },
        process::{Command, ExitStatus, Stdio},
        sync::{
            Arc, Mutex, PoisonError,
            atomic::{AtomicU64, Ordering},
        },
        time::Duration,
    };

    use rustix::{
        fs::{OFlags, fcntl_getfl, fcntl_setfl},
        io::Errno,
        process::{Pid, Signal, kill_process, test_kill_process},
    };
    use tokio::{process, task::JoinSet};
    use trioxide_ecma::{self as js, Call, Completion, Value};

    use super::failure;
    use crate::{buffer, reactor::reactor};

    /// Bytes read at once at most, as in Node.
    const READ_SIZE: usize = 1 << 16;

    struct Child {
        /// Until the system may give it to another process.
        pid: Option<Pid>,
        is_referenced: bool,
    }

    thread_local! {
        static CHILDREN: RefCell<HashMap<u32, Child>> = RefCell::default();
        static LAST_ID: Cell<u32> = const { Cell::new(0) };
    }

    /// What a program is started with, and the own ends of its pipes.
    struct Launch {
        command: Command,
        pipes: Vec<Option<UnixStream>>,
    }

    fn list(value: &Value) -> Completion<Vec<Value>> {
        js::create_list_from_array_like(value)
    }

    /// A descriptor of this program's, for the other one.
    fn share(descriptor: i32) -> io::Result<OwnedFd> {
        // SAFETY: a descriptor that isn't open makes the call fail.
        unsafe { BorrowedFd::borrow_raw(descriptor) }.try_clone_to_owned()
    }

    /// Has reads and writes wait, which programs expect of their standard streams.
    fn block(descriptor: &OwnedFd) -> io::Result<()> {
        let flags = fcntl_getfl(descriptor)?;
        if flags.contains(OFlags::NONBLOCK) {
            fcntl_setfl(descriptor, flags - OFlags::NONBLOCK)?;
        }
        Ok(())
    }

    /// Makes the program have these descriptors, whose numbers start at 3.
    fn give(command: &mut Command, descriptors: Vec<Option<OwnedFd>>) -> io::Result<()> {
        let end = 3 + i32::try_from(descriptors.len()).map_err(|_| Errno::MFILE)?;
        let Some(first) = descriptors.iter().flatten().next() else {
            return Ok(());
        };
        // Starting a program opens descriptors too. So that none has a number that's given here,
        // these take all those numbers, and what is given has others.
        let mut taken = Vec::new();
        loop {
            let own = rustix::io::fcntl_dupfd_cloexec(first, 3)?;
            let is_after = std::os::fd::AsRawFd::as_raw_fd(&own) >= end;
            taken.push(own);
            if is_after {
                break;
            }
        }
        let mut given = Vec::new();
        for (target, own) in (3..).zip(descriptors) {
            if let Some(own) = own {
                given.push((target, rustix::io::fcntl_dupfd_cloexec(own, end)?));
            }
        }
        let give = move || {
            let _ = &taken;
            for (target, own) in &given {
                // SAFETY: the number is this process's to use, and nothing closes it.
                let mut target = ManuallyDrop::new(unsafe { OwnedFd::from_raw_fd(*target) });
                rustix::io::dup2(own.as_fd(), &mut target)?;
            }
            Ok(())
        };
        // SAFETY: it only makes system calls.
        unsafe { command.pre_exec(give) };
        Ok(())
    }

    /// Reads the arguments that [`spawn`] and [`run`] share: the file, the arguments with the name
    /// that the program gets, the names and values of the environment, the directory, the
    /// descriptors, whether it gets a session of its own, its user and its group. Of the
    /// descriptors, `undefined` is nothing and -1 is a pipe.
    fn prepare(call: &Call<'_>) -> Completion<io::Result<Launch>> {
        let mut command = Command::new(crate::text(call, 0)?.to_string());
        let mut arguments = list(&call.argument(1))?.into_iter();
        if let Some(name) = arguments.next() {
            command.arg0(js::to_string(&name)?.to_string());
        }
        for argument in arguments {
            command.arg(js::to_string(&argument)?.to_string());
        }
        command.env_clear();
        for pair in list(&call.argument(2))?.chunks(2) {
            if let [name, value] = pair {
                let value = js::to_string(value)?.to_string();
                command.env(js::to_string(name)?.to_string(), value);
            }
        }
        if !call.argument(3).is_undefined() {
            command.current_dir(crate::text(call, 3)?.to_string());
        }
        let mut wanted = Vec::new();
        for descriptor in list(&call.argument(4))? {
            wanted.push(match descriptor {
                Value::Undefined => None,
                other => Some(js::to_int32(&other)?),
            });
        }
        let is_detached = js::to_boolean(&call.argument(5));
        if !call.argument(6).is_undefined() {
            command.uid(js::to_uint32(&call.argument(6))?);
        }
        if !call.argument(7).is_undefined() {
            command.gid(js::to_uint32(&call.argument(7))?);
        }
        if is_detached {
            // SAFETY: it only makes a system call.
            unsafe { command.pre_exec(|| Ok(rustix::process::setsid().map(|_| ())?)) };
        }
        Ok(connect(command, &wanted))
    }

    fn connect(mut command: Command, wanted: &[Option<i32>]) -> io::Result<Launch> {
        let mut pipes = Vec::new();
        let mut rest = Vec::new();
        for (index, descriptor) in wanted.iter().enumerate() {
            let mut own = None;
            let theirs = match descriptor {
                None => None,
                Some(-1) => {
                    let (ours, theirs) = UnixStream::pair()?;
                    own = Some(ours);
                    Some(OwnedFd::from(theirs))
                }
                Some(descriptor) => Some(share(*descriptor)?),
            };
            pipes.push(own);
            if index > 2 {
                rest.push(theirs);
                continue;
            }
            if let Some(theirs) = &theirs {
                block(theirs)?;
            }
            let theirs = theirs.map_or_else(Stdio::null, Stdio::from);
            match index {
                0 => command.stdin(theirs),
                1 => command.stdout(theirs),
                _ => command.stderr(theirs),
            };
        }
        give(&mut command, rest)?;
        Ok(Launch { command, pipes })
    }

    impl Launch {
        fn start(self) -> io::Result<(process::Child, Vec<Option<UnixStream>>)> {
            // What this program printed comes before what that one does.
            js::flush_output();
            let _guard = reactor().runtime.enter();
            let child = process::Command::from(self.command).spawn()?;
            Ok((child, self.pipes))
        }
    }

    /// How a program ended: its exit code or the number of a signal.
    fn ending(status: ExitStatus) -> [Value; 2] {
        [
            status.code().map(Value::from).unwrap_or_default(),
            status.signal().map(Value::from).unwrap_or_default(),
        ]
    }

    /// `spawn(…, exited)`, with what [`prepare`] reads: starts a program. Returns its number here,
    /// its process and its pipes' descriptors, or the number of an error. `exited` is called with
    /// its exit code and the signal that ended it.
    pub fn spawn(call: &Call<'_>) -> Completion {
        let (mut child, pipes) = match prepare(call)?.and_then(Launch::start) {
            Ok(started) => started,
            Err(error) => return Ok(failure(&error)),
        };
        let id = LAST_ID.get() + 1;
        LAST_ID.set(id);
        let pid = child.id().and_then(|id| Pid::from_raw(id.cast_signed()));
        let own = Child {
            pid,
            is_referenced: true,
        };
        CHILDREN.with_borrow_mut(|children| children.insert(id, own));
        let exited = js::bind_async_operation(call.argument(8), "PROCESSWRAP", true);
        let reactor = reactor();
        reactor.pending.update(|count| count + 1);
        reactor.tasks.spawn_local(async move {
            let status = child.wait().await;
            let reactor = self::reactor();
            let own = CHILDREN.with_borrow_mut(|children| children.remove(&id));
            if own.is_some_and(|own| own.is_referenced) {
                reactor.pending.update(|count| count - 1);
            }
            reactor.emit(&exited, move || {
                status.map(ending).unwrap_or_default().into()
            });
        });
        let pipes = pipes.into_iter().map(|own| {
            own.map(|own| Value::from(own.into_raw_fd()))
                .unwrap_or_default()
        });
        let pipes = js::create_array_from_list(pipes.collect::<Vec<_>>());
        let pid = pid.map(|pid| pid.as_raw_nonzero().get().into());
        Ok(js::create_array_from_list([id.into(), pid.unwrap_or_default(), pipes.into()]).into())
    }

    /// `kill(child, signal)`, with 0 or the number of an error.
    pub fn kill(call: &Call<'_>) -> Completion {
        let id = js::to_uint32(&call.argument(0))?;
        let signal = js::to_int32(&call.argument(1))?;
        let pid = CHILDREN.with_borrow(|children| children.get(&id)?.pid);
        let result = match (pid, Signal::from_named_raw(signal)) {
            (None, _) => Err(Errno::SRCH),
            (Some(pid), Some(signal)) => kill_process(pid, signal),
            (Some(pid), None) if signal == 0 => test_kill_process(pid),
            _ => Err(Errno::INVAL),
        };
        Ok(result
            .map_or_else(|error| -error.raw_os_error(), |()| 0)
            .into())
    }

    /// `reference(child, isReferenced)`: whether it keeps this program running.
    pub fn reference(call: &Call<'_>) -> Completion {
        let id = js::to_uint32(&call.argument(0))?;
        let wanted = js::to_boolean(&call.argument(1));
        let before = CHILDREN.with_borrow_mut(|children| {
            let own = children.get_mut(&id)?;
            Some(std::mem::replace(&mut own.is_referenced, wanted))
        });
        let pending = &reactor().pending;
        match (before, wanted) {
            (Some(false), true) => pending.update(|count| count + 1),
            (Some(true), false) => pending.update(|count| count - 1),
            _ => {}
        }
        Ok(Value::Undefined)
    }

    /// What a program wrote to its pipes.
    type Outputs = Vec<Option<Arc<Mutex<Vec<u8>>>>>;

    /// `run(…, inputs, timeout, limit, signal)`, with what [`prepare`] reads: runs a program to its
    /// end, and gives it the inputs. After `timeout` milliseconds, or once it has written more than
    /// `limit` bytes, it gets the signal. Returns its process, the number of an error, its exit
    /// code, the signal that ended it and its outputs.
    pub fn run(call: &Call<'_>) -> Completion {
        let launch = prepare(call)?;
        let mut inputs = Vec::new();
        for input in list(&call.argument(8))? {
            let mut bytes = Vec::new();
            if !input.is_undefined() {
                buffer::append(&mut bytes, &input, &Value::Undefined);
            }
            inputs.push(bytes);
        }
        let timeout = match crate::size(call, 9, 0)? {
            0 => Duration::MAX,
            time => Duration::from_millis(time as u64),
        };
        let limit = match call.argument(10) {
            Value::Undefined => f64::INFINITY,
            limit => js::to_number(&limit)?,
        };
        let signal = js::to_int32(&call.argument(11))?;
        let (child, pipes) = match launch.and_then(Launch::start) {
            Ok(started) => started,
            Err(error) => {
                let nothing = [0.into(), failure(&error)];
                return Ok(js::create_array_from_list(nothing).into());
            }
        };
        let pid = child.id().unwrap_or_default();
        let reactor = reactor();
        let finished = finish(child, pipes, inputs, timeout, limit, signal);
        let (error, status, outputs) = reactor.runtime.block_on(finished);
        let error = error.map(|error| failure(&error)).unwrap_or_default();
        let [code, signal] = status.map(ending).unwrap_or_default();
        let outputs = outputs.into_iter().map(|output| {
            let bytes = output.map(|output| {
                std::mem::take(&mut *output.lock().unwrap_or_else(PoisonError::into_inner))
            });
            bytes.map(buffer::create).unwrap_or_default()
        });
        let outputs = js::create_array_from_list(outputs.collect::<Vec<_>>());
        let result = [pid.into(), error, code, signal, outputs.into()];
        Ok(js::create_array_from_list(result).into())
    }

    async fn finish(
        mut child: process::Child,
        pipes: Vec<Option<UnixStream>>,
        inputs: Vec<Vec<u8>>,
        timeout: Duration,
        limit: f64,
        signal: i32,
    ) -> (Option<io::Error>, Option<ExitStatus>, Outputs) {
        let mut tasks = JoinSet::new();
        let total = Arc::<AtomicU64>::default();
        let mut outputs = Vec::new();
        for (index, pipe) in pipes.into_iter().enumerate() {
            let Some(pipe) = pipe else {
                outputs.push(None);
                continue;
            };
            let output = Arc::default();
            let input = inputs.get(index).cloned().unwrap_or_default();
            // Nothing reads the input of a program from this end.
            outputs.push((index > 0).then(|| Arc::clone(&output)));
            tasks.spawn(exchange(pipe, input, output, total.clone(), limit));
        }
        let work = async {
            while let Some(task) = tasks.join_next().await {
                if let Ok(false) = task {
                    return Err(Errno::NOBUFS.into());
                }
            }
            child.wait().await
        };
        let error = match tokio::time::timeout(timeout, work).await {
            Ok(Ok(status)) => return (None, Some(status), outputs),
            Ok(Err(error)) => error,
            Err(_) => Errno::TIMEDOUT.into(),
        };
        tasks.shutdown().await;
        let pid = child.id().and_then(|id| Pid::from_raw(id.cast_signed()));
        if let Some(pid) = pid {
            let signal = Signal::from_named_raw(signal).unwrap_or(Signal::TERM);
            if kill_process(pid, signal).is_err() {
                let _ = kill_process(pid, Signal::KILL);
            }
        }
        (Some(error), child.wait().await.ok(), outputs)
    }

    /// Writes all of the input to a pipe and reads from it until its end. Returns whether that was
    /// within the limit.
    async fn exchange(
        pipe: UnixStream,
        input: Vec<u8>,
        output: Arc<Mutex<Vec<u8>>>,
        total: Arc<AtomicU64>,
        limit: f64,
    ) -> bool {
        let ready = pipe.set_nonblocking(true);
        let Ok(pipe) = ready.and_then(|()| tokio::net::UnixStream::from_std(pipe)) else {
            return true;
        };
        let mut rest = &input[..];
        let mut buffer = vec![0; READ_SIZE];
        let is_retried = |error: &io::Error| {
            matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            )
        };
        if rest.is_empty() {
            let _ = socket2::SockRef::from(&pipe).shutdown(std::net::Shutdown::Write);
        }
        loop {
            let wanted = if rest.is_empty() {
                tokio::io::Interest::READABLE
            } else {
                tokio::io::Interest::READABLE | tokio::io::Interest::WRITABLE
            };
            let Ok(ready) = pipe.ready(wanted).await else {
                return true;
            };
            if ready.is_writable() && !rest.is_empty() {
                match pipe.try_write(rest) {
                    Ok(length) => rest = &rest[length..],
                    Err(error) if is_retried(&error) => {}
                    // The program doesn't want more.
                    Err(_) => rest = &[],
                }
                if rest.is_empty() {
                    let _ = socket2::SockRef::from(&pipe).shutdown(std::net::Shutdown::Write);
                }
            }
            if ready.is_readable() || ready.is_read_closed() {
                let length = match pipe.try_read(&mut buffer) {
                    Ok(0) => return true,
                    Ok(length) => length,
                    Err(error) if is_retried(&error) => continue,
                    Err(_) => return true,
                };
                let mut output = output.lock().unwrap_or_else(PoisonError::into_inner);
                output.extend_from_slice(&buffer[..length]);
                let length = length as u64;
                let total = total.fetch_add(length, Ordering::Relaxed) + length;
                #[expect(clippy::cast_precision_loss, reason = "no pipe has as much")]
                if total as f64 > limit {
                    return false;
                }
            }
        }
    }
}

#[cfg(not(unix))]
mod other {
    use super::{Call, Completion, Value, failure, io, js};

    fn unsupported() -> Value {
        // ENOSYS, as libuv has it here.
        let _ = failure(&io::ErrorKind::Unsupported.into());
        (-4054).into()
    }

    /// `spawn(…)`, which nothing here does: the number of an error.
    pub fn spawn(_: &Call<'_>) -> Completion {
        Ok(unsupported())
    }

    /// `run(…)`, which nothing here does: no process and the number of an error.
    pub fn run(_: &Call<'_>) -> Completion {
        Ok(js::create_array_from_list([0.into(), unsupported()]).into())
    }

    /// `kill(child, signal)`, where there are no children.
    pub fn kill(_: &Call<'_>) -> Completion {
        Ok(unsupported())
    }

    /// `reference(child, isReferenced)`, where there are no children.
    pub fn reference(_: &Call<'_>) -> Completion {
        Ok(Value::Undefined)
    }
}
#[cfg(not(unix))]
pub use other::{kill, reference, run, spawn};

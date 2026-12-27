//! Other programs, for `node:child_process`. Only Unix has them so far.
//!
//! A program's pipes are pairs of Unix sockets, as in Node. The own end of each is a descriptor
//! here, which [`crate::tcp`] makes a stream of.

#[cfg(not(unix))]
pub(crate) use self::other::{kill, reference, run, spawn};
#[cfg(unix)]
pub(crate) use self::unix::{kill, reference, run, spawn};

/// A descriptor that a program gets as a pipe to this one.
pub(crate) const PIPE: i32 = -1;

/// What to start a program with.
pub(crate) struct Request {
    pub(crate) file: String,
    /// The first is the name that the program gets.
    pub(crate) arguments: Vec<String>,
    /// The names and values of the environment.
    pub(crate) variables: Vec<(String, String)>,
    pub(crate) directory: Option<String>,
    /// Nothing, a [`PIPE`] or a descriptor of this program.
    pub(crate) descriptors: Vec<Option<i32>>,
    /// Whether it gets a session of its own.
    pub(crate) is_detached: bool,
    pub(crate) user: Option<u32>,
    pub(crate) group: Option<u32>,
}

/// A program that runs.
pub(crate) struct Started {
    /// Its number here.
    pub(crate) id: u32,
    pub(crate) process: Option<i32>,
    /// The descriptors of the own ends of its pipes.
    pub(crate) pipes: Vec<Option<i32>>,
}

/// What a program that [`run`] starts gets and may do.
pub(crate) struct Limits {
    pub(crate) input: Vec<u8>,
    /// In milliseconds, or 0 for none.
    pub(crate) timeout: u64,
    /// How many bytes it may write.
    pub(crate) size: f64,
    /// What it gets when it goes over one of these.
    pub(crate) signal: i32,
}

/// What came of a program that [`run`] started.
#[derive(Default)]
pub(crate) struct Finished {
    pub(crate) process: u32,
    pub(crate) error: Option<i32>,
    pub(crate) code: Option<i32>,
    pub(crate) signal: Option<i32>,
    /// What it wrote to its pipes, unless it never ran.
    pub(crate) outputs: Option<Vec<Option<Vec<u8>>>>,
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
    use trioxide_ecma::{self as js, Value};

    use super::{Finished, Limits, PIPE, Request, Started};
    use crate::reactor::reactor;

    /// The number of an error, as in libuv.
    fn number(error: &io::Error) -> i32 {
        error.raw_os_error().map_or(-4094, |number| -number)
    }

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

    fn prepare(request: Request) -> io::Result<Launch> {
        let mut command = Command::new(request.file);
        let mut arguments = request.arguments.into_iter();
        if let Some(name) = arguments.next() {
            command.arg0(name);
        }
        command.args(arguments);
        command.env_clear().envs(request.variables);
        if let Some(directory) = request.directory {
            command.current_dir(directory);
        }
        if let Some(user) = request.user {
            command.uid(user);
        }
        if let Some(group) = request.group {
            command.gid(group);
        }
        if request.is_detached {
            // SAFETY: it only makes a system call.
            unsafe { command.pre_exec(|| Ok(rustix::process::setsid().map(|_| ())?)) };
        }
        connect(command, &request.descriptors)
    }

    fn connect(mut command: Command, wanted: &[Option<i32>]) -> io::Result<Launch> {
        let mut pipes = Vec::new();
        let mut rest = Vec::new();
        for (index, descriptor) in wanted.iter().enumerate() {
            let mut own = None;
            let theirs = match descriptor {
                None => None,
                Some(PIPE) => {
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

    /// Starts a program, or returns the number of an error. `exited` is a function that gets its exit
    /// code and the number of the signal that ended it.
    pub(crate) fn spawn(request: Request, exited: impl FnOnce() -> Value) -> Result<Started, i32> {
        let started = prepare(request).and_then(Launch::start);
        let (mut child, pipes) = started.map_err(|error| number(&error))?;
        let id = LAST_ID.get() + 1;
        LAST_ID.set(id);
        let pid = child.id().and_then(|id| Pid::from_raw(id.cast_signed()));
        let own = Child {
            pid,
            is_referenced: true,
        };
        CHILDREN.with_borrow_mut(|children| children.insert(id, own));
        let exited = js::bind_async_operation(exited(), "PROCESSWRAP", true);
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
                let ending = |status: ExitStatus| [status.code(), status.signal()];
                let ending = status.map(ending).unwrap_or_default();
                ending
                    .map(|part| part.map(Value::from).unwrap_or_default())
                    .into()
            });
        });
        Ok(Started {
            id,
            process: pid.map(|pid| pid.as_raw_nonzero().get()),
            pipes: pipes
                .into_iter()
                .map(|own| own.map(IntoRawFd::into_raw_fd))
                .collect(),
        })
    }

    /// Sends a signal to a program, or 0 to see if it's there. Returns 0 or the number of an error.
    pub(crate) fn kill(id: u32, signal: i32) -> i32 {
        let pid = CHILDREN.with_borrow(|children| children.get(&id)?.pid);
        let result = match (pid, Signal::from_named_raw(signal)) {
            (None, _) => Err(Errno::SRCH),
            (Some(pid), Some(signal)) => kill_process(pid, signal),
            (Some(pid), None) if signal == 0 => test_kill_process(pid),
            _ => Err(Errno::INVAL),
        };
        result.map_or_else(|error| -error.raw_os_error(), |()| 0)
    }

    /// Whether a program keeps this one running.
    pub(crate) fn reference(id: u32, wanted: bool) {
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
    }

    /// What a program wrote to its pipes.
    type Outputs = Vec<Option<Arc<Mutex<Vec<u8>>>>>;

    /// Runs a program to its end.
    pub(crate) fn run(request: Request, limits: Limits) -> Finished {
        let (child, pipes) = match prepare(request).and_then(Launch::start) {
            Ok(started) => started,
            Err(error) => {
                return Finished {
                    error: Some(number(&error)),
                    ..Finished::default()
                };
            }
        };
        let process = child.id().unwrap_or_default();
        let finished = finish(child, pipes, limits);
        let (error, status, outputs) = reactor().runtime.block_on(finished);
        let outputs = outputs.into_iter().map(|output| {
            output.map(|output| {
                std::mem::take(&mut *output.lock().unwrap_or_else(PoisonError::into_inner))
            })
        });
        Finished {
            process,
            error: error.map(|error| number(&error)),
            code: status.and_then(|status| status.code()),
            signal: status.and_then(|status| status.signal()),
            outputs: Some(outputs.collect()),
        }
    }

    async fn finish(
        mut child: process::Child,
        pipes: Vec<Option<UnixStream>>,
        limits: Limits,
    ) -> (Option<io::Error>, Option<ExitStatus>, Outputs) {
        let Limits {
            mut input,
            timeout,
            size,
            signal,
        } = limits;
        let timeout = match timeout {
            0 => Duration::MAX,
            timeout => Duration::from_millis(timeout),
        };
        let mut tasks = JoinSet::new();
        let total = Arc::<AtomicU64>::default();
        let mut outputs = Vec::new();
        for (index, pipe) in pipes.into_iter().enumerate() {
            let Some(pipe) = pipe else {
                outputs.push(None);
                continue;
            };
            let output = Arc::default();
            let input = if index == 0 {
                std::mem::take(&mut input)
            } else {
                Vec::new()
            };
            // Nothing reads the input of a program from this end.
            outputs.push((index > 0).then(|| Arc::clone(&output)));
            tasks.spawn(exchange(pipe, input, output, total.clone(), size));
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
    use trioxide_ecma::Value;

    use super::{Finished, Limits, Request, Started};

    /// ENOSYS, as libuv has it here.
    const UNSUPPORTED: i32 = -4054;

    /// Nothing here starts programs.
    pub(crate) fn spawn(_: Request, _: impl FnOnce() -> Value) -> Result<Started, i32> {
        Err(UNSUPPORTED)
    }

    /// Nothing here runs programs.
    pub(crate) fn run(_: Request, _: Limits) -> Finished {
        Finished {
            error: Some(UNSUPPORTED),
            ..Finished::default()
        }
    }

    /// There are no children.
    pub(crate) fn kill(_: u32, _: i32) -> i32 {
        UNSUPPORTED
    }

    /// There are no children.
    pub(crate) fn reference(_: u32, _: bool) {}
}

//! What a program was started with or opened itself, as a connection: a pipe, a terminal or a file.

use std::{
    collections::VecDeque,
    io::{self, ErrorKind, Read},
    sync::{Arc, Mutex, PoisonError},
};

use tokio::sync::Notify;

/// Something that a thread reads, for what the system can't tell to be ready.
pub(super) struct Reading {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    has_changed: Notify,
    may_continue: std::sync::Condvar,
}

#[derive(Default)]
struct State {
    bytes: VecDeque<u8>,
    is_over: bool,
}

impl Reading {
    pub(super) fn new(mut source: impl Read + Send + 'static) -> Self {
        let shared = Arc::<Shared>::default();
        let own = shared.clone();
        std::thread::spawn(move || {
            let mut buffer = vec![0; super::READ_SIZE];
            loop {
                let length = match source.read(&mut buffer) {
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    result => result.unwrap_or(0),
                };
                let mut state = own.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.bytes.extend(&buffer[..length]);
                state.is_over = length == 0;
                own.has_changed.notify_one();
                if length == 0 {
                    return;
                }
                // Until the program has this, more would only take memory.
                drop(
                    own.may_continue
                        .wait_while(state, |state| !state.bytes.is_empty()),
                );
            }
        });
        Self { shared }
    }

    pub(super) fn is_ready(&self) -> bool {
        let state = self.shared.state.lock();
        let state = state.unwrap_or_else(PoisonError::into_inner);
        state.is_over || !state.bytes.is_empty()
    }

    pub(super) async fn readable(&self) {
        while !self.is_ready() {
            self.shared.has_changed.notified().await;
        }
    }

    pub(super) fn try_read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        let state = self.shared.state.lock();
        let mut state = state.unwrap_or_else(PoisonError::into_inner);
        if state.bytes.is_empty() && !state.is_over {
            return Err(ErrorKind::WouldBlock.into());
        }
        let length = state.bytes.read(buffer)?;
        if state.bytes.is_empty() {
            self.shared.may_continue.notify_one();
        }
        Ok(length)
    }
}

#[cfg(unix)]
pub(super) use unix::Descriptor;

#[cfg(unix)]
mod unix {
    use std::{
        fs::File,
        io::{self, ErrorKind},
        os::fd::{AsFd, BorrowedFd, OwnedFd},
    };

    use rustix::{
        event::{PollFd, PollFlags, Timespec, poll},
        fs::{FileType, OFlags, fcntl_getfl, fstat},
    };
    use tokio::io::{Interest, unix::AsyncFd};

    use super::Reading;

    /// What a pipe always takes at once when it takes anything.
    const PIPE_SIZE: usize = 512;

    /// A pipe or a terminal, which isn't made non-blocking, because that would be so for the other
    /// programs that have it too. It's asked before each operation whether that would block.
    pub(in super::super) enum Descriptor {
        Watched(AsyncFd<OwnedFd>),
        /// A file, which is always ready.
        File(OwnedFd),
        /// What the system can't watch, as terminals on macOS, and the same to write to.
        Read(Reading, OwnedFd),
    }

    impl Descriptor {
        pub(in super::super) fn new(own: OwnedFd) -> io::Result<Self> {
            let kind = FileType::from_raw_mode(fstat(&own)?.st_mode);
            if matches!(kind, FileType::RegularFile | FileType::BlockDevice) {
                return Ok(Self::File(own));
            }
            let mode = fcntl_getfl(&own)?;
            let interest = match mode & OFlags::RWMODE {
                OFlags::RDONLY => Interest::READABLE,
                OFlags::WRONLY => Interest::WRITABLE,
                _ => Interest::READABLE | Interest::WRITABLE,
            };
            // SAFETY: the descriptor is open, and an `OwnedFd` keeps it so until it's dropped.
            let own = match unsafe { AsyncFd::register_with_interest(own, interest) } {
                Ok(watched) => return Ok(Self::Watched(watched)),
                Err(error) => error.into_parts().0,
            };
            // As /dev/null on Linux.
            if is_ready(own.as_fd(), PollFlags::IN) {
                return Ok(Self::File(own));
            }
            let reading = Reading::new(File::from(own.try_clone()?));
            Ok(Self::Read(reading, own))
        }

        fn descriptor(&self) -> BorrowedFd<'_> {
            match self {
                Self::Watched(own) => own.as_fd(),
                Self::File(own) | Self::Read(_, own) => own.as_fd(),
            }
        }

        pub(in super::super) fn is_ready(&self) -> bool {
            match self {
                Self::Read(reading, _) => reading.is_ready(),
                _ => is_ready(self.descriptor(), PollFlags::IN),
            }
        }

        pub(in super::super) async fn readable(&self) -> io::Result<()> {
            match self {
                Self::Watched(own) => loop {
                    let mut guard = own.readable().await?;
                    if is_ready(own.as_fd(), PollFlags::IN) {
                        return Ok(());
                    }
                    guard.clear_ready();
                },
                Self::File(_) => Ok(()),
                Self::Read(reading, _) => {
                    reading.readable().await;
                    Ok(())
                }
            }
        }

        pub(in super::super) async fn writable(&self) -> io::Result<()> {
            if let Self::Watched(own) = self {
                loop {
                    let mut guard = own.writable().await?;
                    if is_ready(own.as_fd(), PollFlags::OUT) {
                        return Ok(());
                    }
                    guard.clear_ready();
                }
            }
            Ok(())
        }

        pub(in super::super) fn try_read(&self, buffer: &mut [u8]) -> io::Result<usize> {
            if let Self::Read(reading, _) = self {
                return reading.try_read(buffer);
            }
            if !self.is_ready() {
                return Err(ErrorKind::WouldBlock.into());
            }
            Ok(rustix::io::read(self.descriptor(), buffer)?)
        }

        pub(in super::super) fn try_write(&self, bytes: &[u8]) -> io::Result<usize> {
            if matches!(self, Self::Watched(_)) && !is_ready(self.descriptor(), PollFlags::OUT) {
                return Err(ErrorKind::WouldBlock.into());
            }
            let length = match self {
                Self::Watched(_) => bytes.len().min(PIPE_SIZE),
                _ => bytes.len(),
            };
            Ok(rustix::io::write(self.descriptor(), &bytes[..length])?)
        }
    }

    impl AsFd for Descriptor {
        fn as_fd(&self) -> BorrowedFd<'_> {
            self.descriptor()
        }
    }

    /// Whether an operation wouldn't block, which is also so when it would fail.
    fn is_ready(descriptor: BorrowedFd<'_>, wanted: PollFlags) -> bool {
        let mut all = [PollFd::from_borrowed_fd(descriptor, wanted)];
        let now = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        poll(&mut all, Some(&now)).is_ok_and(|count| count > 0)
    }
}

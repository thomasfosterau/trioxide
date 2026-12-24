//! `native:fs`: files and directories, for `node:fs`.
//!
//! Each function ends with a parameter `done`. With a function there, the work happens on
//! another thread and what comes of it is an event that calls `done`; without one, the program
//! waits. What fails is described by an array, which no function returns otherwise: the code,
//! number and name of the system call, and the path if it isn't the call's own.

#[cfg(unix)]
#[path = "fs/unix.rs"]
mod system;
#[cfg(windows)]
#[path = "fs/windows.rs"]
mod system;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    ffi::OsString,
    fs::{DirEntry, File, FileType, Metadata, ReadDir},
    hash::{BuildHasher, RandomState},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, UNIX_EPOCH},
};

use trioxide_ecma::{self as js, Call, Completion, Object, PropertyKey, Value, key};

use crate::{
    buffer::{self, Encoding},
    reactor::reactor,
};

/// What went wrong, and in which system call.
struct Failure {
    error: io::Error,
    call: &'static str,
    path: Option<PathBuf>,
}

type Outcome<T> = Result<T, Failure>;

trait At<T> {
    fn at(self, call: &'static str) -> Outcome<T>;
}

impl<T> At<T> for io::Result<T> {
    fn at(self, call: &'static str) -> Outcome<T> {
        self.map_err(|error| Failure {
            error,
            call,
            path: None,
        })
    }
}

impl Failure {
    fn with_path(self, path: &Path) -> Self {
        Self {
            path: Some(self.path.unwrap_or_else(|| path.to_owned())),
            ..self
        }
    }

    fn into_value(self) -> Value {
        let (code, number) = system::code(&self.error);
        let path = self
            .path
            .map(|path| path.to_string_lossy().into_owned().into());
        js::create_array_from_list(
            [code.into(), number.into(), self.call.into()]
                .into_iter()
                .chain(path),
        )
        .into()
    }
}

/// Does the work here, or on another thread if the argument at `done` is a function.
fn run<T: Send + 'static>(
    call: &Call<'_>,
    done: usize,
    work: impl FnOnce() -> Outcome<T> + Send + 'static,
    finish: impl FnOnce(T) -> Value + 'static,
) -> Value {
    let finish = |outcome: Outcome<T>| outcome.map_or_else(Failure::into_value, finish);
    let done = call.argument(done);
    if done.as_callable().is_none() {
        return finish(work());
    }
    let reactor = reactor();
    reactor.pending.update(|count| count + 1);
    let task = reactor.runtime.spawn_blocking(work);
    reactor.tasks.spawn_local(async move {
        let outcome = task.await;
        let reactor = self::reactor();
        reactor.pending.update(|count| count - 1);
        // It only fails if the work panics, which ends the program.
        if let Ok(outcome) = outcome {
            reactor.emit(&done, move || vec![finish(outcome)]);
        }
    });
    Value::Undefined
}

fn nothing((): ()) -> Value {
    Value::Undefined
}

/// A path, which is a string or bytes.
fn path(call: &Call<'_>, index: usize) -> PathBuf {
    let path = call.argument(index);
    match &path {
        Value::String(text) => text.to_string().into(),
        _ => js::with_bytes(&path, |bytes| system::path(bytes.to_vec())).unwrap_or_default(),
    }
}

/// How a name of the system's is given to the program.
#[derive(Clone, Copy)]
enum Names {
    Buffer,
    Text(Encoding),
}

impl Names {
    fn of(call: &Call<'_>, index: usize) -> Self {
        match call.argument(index) {
            Value::String(name) if name.as_ascii() == Some("buffer") => Self::Buffer,
            _ => Self::Text(Encoding::of(call, index)),
        }
    }

    fn value(self, name: OsString) -> Value {
        let bytes = system::bytes(name);
        match self {
            Self::Buffer => buffer::create(bytes),
            Self::Text(encoding) => buffer::decode(&bytes, encoding).into(),
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
fn position(call: &Call<'_>, index: usize) -> Option<u64> {
    match call.argument(index) {
        Value::Number(position) => Some(position as u64),
        _ => None,
    }
}

fn unsigned(call: &Call<'_>, index: usize) -> Completion<u32> {
    js::to_uint32(&call.argument(index))
}

fn is_true(call: &Call<'_>, index: usize) -> bool {
    js::to_boolean(&call.argument(index))
}

/// The files a program has open, by descriptor.
#[derive(Default)]
struct Files {
    open: RefCell<HashMap<i32, Arc<File>>>,
    /// Whether the program closed the standard streams, which are open from the start.
    closed: Cell<[bool; 3]>,
}

thread_local! {
    static FILES: Files = Files::default();
    static STATS: RefCell<[Option<Object>; 2]> = const { RefCell::new([None, None]) };
}

fn insert(file: File) -> Value {
    FILES.with(|files| {
        let mut open = files.open.borrow_mut();
        let descriptor = system::descriptor(&file, &open);
        open.insert(descriptor, Arc::new(file));
        descriptor.into()
    })
}

fn descriptor(call: &Call<'_>, index: usize) -> i32 {
    js::to_int32(&call.argument(index)).unwrap_or(-1)
}

/// The open file an argument stands for.
fn file(call: &Call<'_>, index: usize) -> io::Result<Arc<File>> {
    let descriptor = descriptor(call, index);
    FILES.with(|files| {
        let mut open = files.open.borrow_mut();
        if let Some(file) = open.get(&descriptor) {
            if descriptor == 1 {
                js::flush_output();
            }
            return Ok(file.clone());
        }
        let is_standard = usize::try_from(descriptor)
            .is_ok_and(|index| files.closed.get().get(index) == Some(&false));
        if !is_standard {
            return Err(system::bad_descriptor());
        }
        // What `console` still holds comes first.
        js::flush_output();
        let file = Arc::new(system::standard_stream(descriptor)?);
        open.insert(descriptor, file.clone());
        Ok(file)
    })
}

/// A file by path or by descriptor.
enum Target {
    Path(PathBuf),
    File(io::Result<Arc<File>>),
}

impl Target {
    fn of(call: &Call<'_>, index: usize) -> Self {
        match call.argument(index) {
            Value::Number(_) => Self::File(file(call, index)),
            _ => Self::Path(path(call, index)),
        }
    }

    /// `call` is what fails on a descriptor that isn't open.
    fn open(self, flags: u32, mode: u32, call: &'static str) -> Outcome<Arc<File>> {
        match self {
            Self::File(file) => file.at(call),
            Self::Path(path) => {
                let file = system::open(&path, flags, mode).at("open");
                Ok(Arc::new(file.map_err(|failure| failure.with_path(&path))?))
            }
        }
    }
}

/// `open(path, flags, mode, done)`: a descriptor.
pub fn open(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let (flags, mode) = (unsigned(call, 1)?, unsigned(call, 2)?);
    let work = move || system::open(&path, flags, mode).at("open");
    Ok(run(call, 3, work, insert))
}

/// `close(descriptor, done)`.
pub fn close(call: &Call<'_>) -> Completion {
    let descriptor = descriptor(call, 0);
    let file = file(call, 0).at("close");
    FILES.with(|files| {
        files.open.borrow_mut().remove(&descriptor);
        let mut closed = files.closed.get();
        if let Some(is_closed) = usize::try_from(descriptor)
            .ok()
            .and_then(|index| closed.get_mut(index))
        {
            *is_closed = true;
        }
        files.closed.set(closed);
    });
    Ok(run(call, 1, move || file.map(drop), nothing))
}

fn retry<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match attempt() {
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            outcome => return outcome,
        }
    }
}

fn read_into(mut file: &File, bytes: &mut [u8], position: Option<u64>) -> Outcome<usize> {
    retry(|| match position {
        Some(position) => system::read_at(file, bytes, position),
        None => file.read(bytes),
    })
    .at("read")
}

fn write_from(mut file: &File, bytes: &[u8], position: Option<u64>) -> Outcome<usize> {
    retry(|| match position {
        Some(position) => system::write_at(file, bytes, position),
        None => file.write(bytes),
    })
    .at("write")
}

/// `read(descriptor, view, offset, length, position, done)`: how many bytes it read.
pub fn read(call: &Call<'_>) -> Completion {
    let file = file(call, 0).at("read");
    let view = call.argument(1);
    let offset = crate::size(call, 2, 0)?;
    let length = crate::size(call, 3, 0)?;
    let position = position(call, 4);
    if call.argument(5).as_callable().is_none() {
        let count = file.and_then(|file| {
            js::with_bytes_mut(&view, |bytes| {
                let bytes = bytes.get_mut(offset..offset.saturating_add(length));
                read_into(&file, bytes.unwrap_or_default(), position)
            })
            .unwrap_or(Ok(0))
        });
        return Ok(count.map_or_else(Failure::into_value, Value::from));
    }
    let work = move || {
        let mut bytes = vec![0; length];
        let count = read_into(&*file?, &mut bytes, position)?;
        bytes.truncate(count);
        Ok(bytes)
    };
    Ok(run(call, 5, work, move |bytes| {
        js::with_bytes_mut(&view, |view| {
            if let Some(view) = view.get_mut(offset..offset + bytes.len()) {
                view.copy_from_slice(&bytes);
            }
        });
        bytes.len().into()
    }))
}

/// `read_vectors(descriptor, views, position, done)`: how many bytes it read.
pub fn read_vectors(call: &Call<'_>) -> Completion {
    let file = file(call, 0).at("read");
    let views = js::create_list_from_array_like(&call.argument(1))?;
    let position = position(call, 2);
    let length = views
        .iter()
        .filter_map(|view| js::with_bytes(view, <[u8]>::len))
        .sum();
    let work = move || {
        let mut bytes = vec![0; length];
        let count = read_into(&*file?, &mut bytes, position)?;
        bytes.truncate(count);
        Ok(bytes)
    };
    Ok(run(call, 3, work, move |bytes| {
        let mut rest = bytes.as_slice();
        for view in &views {
            js::with_bytes_mut(view, |view| {
                let count = view.len().min(rest.len());
                let (own, others) = rest.split_at(count);
                view[..count].copy_from_slice(own);
                rest = others;
            });
        }
        bytes.len().into()
    }))
}

/// `write(descriptor, view, offset, length, position, done)`: how many bytes it wrote.
pub fn write(call: &Call<'_>) -> Completion {
    let file = file(call, 0).at("write");
    let offset = crate::size(call, 2, 0)?;
    let length = crate::size(call, 3, 0)?;
    let position = position(call, 4);
    let is_waiting = call.argument(5).as_callable().is_none();
    let outcome = js::with_bytes(&call.argument(1), |bytes| {
        let bytes = bytes
            .get(offset..offset.saturating_add(length))
            .unwrap_or_default();
        if is_waiting {
            return Ok(file.and_then(|file| write_from(&file, bytes, position)));
        }
        let bytes = bytes.to_vec();
        Err(move || write_from(&*file?, &bytes, position))
    });
    Ok(match outcome {
        Some(Ok(count)) => count.map_or_else(Failure::into_value, Value::from),
        Some(Err(work)) => run(call, 5, work, Value::from),
        None => 0_u32.into(),
    })
}

/// `write_vectors(descriptor, views, position, done)`: how many bytes it wrote.
pub fn write_vectors(call: &Call<'_>) -> Completion {
    let file = file(call, 0).at("write");
    let mut bytes = Vec::new();
    for view in js::create_list_from_array_like(&call.argument(1))? {
        js::with_bytes(&view, |view| bytes.extend_from_slice(view));
    }
    let position = position(call, 2);
    let work = move || write_from(&*file?, &bytes, position);
    Ok(run(call, 3, work, Value::from))
}

/// `read_file(file, flags, encoding, done)`: a buffer, or text if there is an encoding.
pub fn read_file(call: &Call<'_>) -> Completion {
    let target = Target::of(call, 0);
    let flags = unsigned(call, 1)?;
    let names = match call.argument(2) {
        Value::String(_) => Names::of(call, 2),
        _ => Names::Buffer,
    };
    let work = move || {
        let file = target.open(flags, 0o666, "fstat")?;
        let mut bytes = Vec::new();
        (&*file).read_to_end(&mut bytes).at("read")?;
        Ok(bytes)
    };
    Ok(run(call, 3, work, move |bytes| match names {
        Names::Buffer => buffer::create(bytes),
        Names::Text(encoding) => buffer::decode(&bytes, encoding).into(),
    }))
}

/// `write_file(file, view, flags, mode, isFlushed, done)`.
pub fn write_file(call: &Call<'_>) -> Completion {
    let target = Target::of(call, 0);
    let (flags, mode) = (unsigned(call, 2)?, unsigned(call, 3)?);
    let is_flushed = is_true(call, 4);
    let save = move |bytes: &[u8]| {
        let file = target.open(flags, mode, "write")?;
        (&*file).write_all(bytes).at("write")?;
        if is_flushed {
            file.sync_all().at("fsync")?;
        }
        Ok(())
    };
    let is_waiting = call.argument(5).as_callable().is_none();
    let outcome = js::with_bytes(&call.argument(1), |bytes| {
        if is_waiting {
            return Ok(save(bytes));
        }
        let bytes = bytes.to_vec();
        Err(move || save(&bytes))
    });
    Ok(match outcome {
        Some(Ok(outcome)) => outcome.map_or_else(Failure::into_value, nothing),
        Some(Err(work)) => run(call, 5, work, nothing),
        None => Value::Undefined,
    })
}

/// `set_stats(prototype, bigintPrototype)`: what the results of [`stat`] inherit from.
pub fn set_stats(call: &Call<'_>) -> Completion {
    STATS.replace([0, 1].map(|index| call.argument(index).as_object().cloned()));
    Ok(Value::Undefined)
}

/// What a file's metadata says, in the order `Stats` has it.
struct Stats {
    numbers: [u64; 10],
    /// Seconds and nanoseconds.
    times: [(i64, u32); 4],
}

const NUMBERS: [&str; 10] = [
    "dev", "mode", "nlink", "uid", "gid", "rdev", "blksize", "ino", "size", "blocks",
];
const MILLISECONDS: [&str; 4] = ["atimeMs", "mtimeMs", "ctimeMs", "birthtimeMs"];
const NANOSECONDS: [&str; 4] = ["atimeNs", "mtimeNs", "ctimeNs", "birthtimeNs"];

thread_local! {
    static KEYS: [Vec<PropertyKey>; 3] = [&NUMBERS[..], &MILLISECONDS, &NANOSECONDS]
        .map(|names| names.iter().map(|&name| name.into()).collect());
}

#[expect(clippy::cast_precision_loss, reason = "as in Node")]
fn number(value: u64) -> Value {
    (value as f64).into()
}

impl Stats {
    #[expect(clippy::cast_precision_loss, reason = "as in Node")]
    fn into_value(self, is_bigint: bool) -> Value {
        let prototype = STATS.with_borrow(|own| own[usize::from(is_bigint)].clone());
        let stats = Object::create(prototype);
        KEYS.with(|[numbers, milliseconds, nanoseconds]| {
            for (key, value) in numbers.iter().zip(self.numbers) {
                let value = if is_bigint {
                    js::BigInt::from(value).into()
                } else {
                    number(value)
                };
                stats.literal_property(key.clone(), value);
            }
            if !is_bigint {
                for (key, (seconds, rest)) in milliseconds.iter().zip(self.times) {
                    let time = seconds as f64 * 1000.0 + f64::from(rest) / 1e6;
                    stats.literal_property(key.clone(), time.into());
                }
                return;
            }
            let times = self
                .times
                .map(|(seconds, rest)| i128::from(seconds) * 1_000_000_000 + i128::from(rest));
            for (key, time) in milliseconds.iter().zip(times) {
                stats.literal_property(key.clone(), js::BigInt::from(time / 1_000_000).into());
            }
            for (key, time) in nanoseconds.iter().zip(times) {
                stats.literal_property(key.clone(), js::BigInt::from(time).into());
            }
        });
        stats.into()
    }
}

/// When a file was made, if the system knows.
fn created(metadata: &Metadata) -> (i64, u32) {
    let Ok(time) = metadata.created() else {
        return (0, 0);
    };
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => (
            i64::try_from(after.as_secs()).unwrap_or(i64::MAX),
            after.subsec_nanos(),
        ),
        Err(before) => (
            -i64::try_from(before.duration().as_secs()).unwrap_or(i64::MAX),
            0,
        ),
    }
}

/// `stat(path, isBigint, done)`.
pub fn stat(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let is_bigint = is_true(call, 1);
    let work = move || {
        let metadata = std::fs::metadata(&path).at("stat")?;
        Ok(system::stats(&metadata))
    };
    Ok(run(call, 2, work, move |stats| stats.into_value(is_bigint)))
}

/// `lstat(path, isBigint, done)`.
pub fn lstat(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let is_bigint = is_true(call, 1);
    let work = move || {
        let metadata = std::fs::symlink_metadata(&path).at("lstat")?;
        Ok(system::stats(&metadata))
    };
    Ok(run(call, 2, work, move |stats| stats.into_value(is_bigint)))
}

/// `fstat(descriptor, isBigint, done)`.
pub fn fstat(call: &Call<'_>) -> Completion {
    let file = file(call, 0).at("fstat");
    let is_bigint = is_true(call, 1);
    let work = move || Ok(system::stats(&file?.metadata().at("fstat")?));
    Ok(run(call, 2, work, move |stats| stats.into_value(is_bigint)))
}

/// `statfs(path, isBigint, done)`: the numbers of a file system.
pub fn statfs(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let is_bigint = is_true(call, 1);
    let work = move || system::statfs(&path).at("statfs");
    Ok(run(call, 2, work, move |numbers| {
        let stats = Object::new();
        let names = [
            "type", "bsize", "blocks", "bfree", "bavail", "files", "ffree",
        ];
        for (name, value) in names.into_iter().zip(numbers) {
            let value = if is_bigint {
                js::BigInt::from(value).into()
            } else {
                number(value)
            };
            stats.literal_property(name.into(), value);
        }
        stats.into()
    }))
}

/// `access(path, mode, done)`.
pub fn access(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let mode = unsigned(call, 1)?;
    let work = move || system::access(&path, mode).at("access");
    Ok(run(call, 2, work, nothing))
}

/// `exists(path)`, for the program that waits.
pub fn exists(call: &Call<'_>) -> Completion {
    Ok(path(call, 0).exists().into())
}

/// `chmod(path, mode, done)`.
pub fn chmod(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let mode = unsigned(call, 1)?;
    let work = move || system::chmod(&path, mode).at("chmod");
    Ok(run(call, 2, work, nothing))
}

/// `fchmod(descriptor, mode, done)`.
pub fn fchmod(call: &Call<'_>) -> Completion {
    let file = file(call, 0).at("fchmod");
    let mode = unsigned(call, 1)?;
    let work = move || system::fchmod(&*file?, mode).at("fchmod");
    Ok(run(call, 2, work, nothing))
}

/// `chown(path, user, group, isFollowed, done)`.
pub fn chown(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let (user, group) = (unsigned(call, 1)?, unsigned(call, 2)?);
    let is_followed = is_true(call, 3);
    let work = move || {
        let changed = system::chown(&path, user, group, is_followed);
        changed.at(if is_followed { "chown" } else { "lchown" })
    };
    Ok(run(call, 4, work, nothing))
}

/// `fchown(descriptor, user, group, done)`.
pub fn fchown(call: &Call<'_>) -> Completion {
    let file = file(call, 0).at("fchown");
    let (user, group) = (unsigned(call, 1)?, unsigned(call, 2)?);
    let work = move || system::fchown(&*file?, user, group).at("fchown");
    Ok(run(call, 3, work, nothing))
}

/// Seconds since 1970, which may be before it, to the microsecond as in Node.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
fn time(call: &Call<'_>, index: usize) -> Completion<(i64, u32)> {
    let time = js::to_number(&call.argument(index))?;
    let seconds = time as i64;
    let rest = ((time - seconds as f64) * 1e9) as i64;
    let rest = rest - rest % 1000;
    Ok(if rest < 0 {
        (seconds - 1, (rest + 1_000_000_000) as u32)
    } else {
        (seconds, rest as u32)
    })
}

/// `utimes(path, accessed, modified, isFollowed, done)`.
pub fn utimes(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let (accessed, modified) = (time(call, 1)?, time(call, 2)?);
    let is_followed = is_true(call, 3);
    let work = move || {
        let changed = system::utimes(&path, accessed, modified, is_followed);
        changed.at(if is_followed { "utime" } else { "lutime" })
    };
    Ok(run(call, 4, work, nothing))
}

/// `futimes(descriptor, accessed, modified, done)`.
pub fn futimes(call: &Call<'_>) -> Completion {
    let file = file(call, 0).at("futime");
    let (accessed, modified) = (time(call, 1)?, time(call, 2)?);
    let work = move || system::futimes(&*file?, accessed, modified).at("futime");
    Ok(run(call, 3, work, nothing))
}

/// `ftruncate(descriptor, length, done)`.
pub fn ftruncate(call: &Call<'_>) -> Completion {
    let file = file(call, 0).at("ftruncate");
    let length = crate::size(call, 1, 0)? as u64;
    let work = move || file?.set_len(length).at("ftruncate");
    Ok(run(call, 2, work, nothing))
}

/// `fsync(descriptor, done)`.
pub fn fsync(call: &Call<'_>) -> Completion {
    let file = file(call, 0).at("fsync");
    Ok(run(call, 1, || file?.sync_all().at("fsync"), nothing))
}

/// `fdatasync(descriptor, done)`.
pub fn fdatasync(call: &Call<'_>) -> Completion {
    let file = file(call, 0).at("fdatasync");
    Ok(run(call, 1, || file?.sync_data().at("fdatasync"), nothing))
}

/// `unlink(path, done)`.
pub fn unlink(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let work = move || std::fs::remove_file(&path).at("unlink");
    Ok(run(call, 1, work, nothing))
}

/// `rename(from, to, done)`.
pub fn rename(call: &Call<'_>) -> Completion {
    let (from, to) = (path(call, 0), path(call, 1));
    let work = move || std::fs::rename(&from, &to).at("rename");
    Ok(run(call, 2, work, nothing))
}

/// `link(existing, new, done)`.
pub fn link(call: &Call<'_>) -> Completion {
    let (existing, new) = (path(call, 0), path(call, 1));
    let work = move || std::fs::hard_link(&existing, &new).at("link");
    Ok(run(call, 2, work, nothing))
}

/// `symlink(target, path, isDirectory, done)`.
pub fn symlink(call: &Call<'_>) -> Completion {
    let (target, path) = (path(call, 0), path(call, 1));
    let is_directory = is_true(call, 2);
    let work = move || system::symlink(&target, &path, is_directory).at("symlink");
    Ok(run(call, 3, work, nothing))
}

/// `readlink(path, encoding, done)`.
pub fn readlink(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let names = Names::of(call, 1);
    let work = move || std::fs::read_link(&path).at("readlink");
    Ok(run(call, 2, work, move |to| names.value(to.into())))
}

/// `realpath(path, encoding, done)`.
pub fn realpath(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let names = Names::of(call, 1);
    let work = move || std::fs::canonicalize(&path).at("realpath");
    Ok(run(call, 2, work, move |to| {
        names.value(system::without_prefix(to).into())
    }))
}

/// Makes a directory and those it is in, and returns the first it made.
fn make_directories(path: &Path, mode: u32) -> io::Result<Option<PathBuf>> {
    let mut first = None;
    let mut wanted = vec![path];
    let mut has_parent = false;
    while let Some(&path) = wanted.last() {
        match system::make_directory(path, mode) {
            Ok(()) => {
                first.get_or_insert_with(|| path.to_owned());
            }
            Err(error) if error.kind() == ErrorKind::NotFound && !has_parent => {
                match path.parent() {
                    Some(parent) if !parent.as_os_str().is_empty() => {
                        wanted.push(parent);
                        continue;
                    }
                    _ => return Err(error),
                }
            }
            Err(error) => {
                let is_directory = std::fs::metadata(path)?.is_dir();
                if !is_directory {
                    let is_file_above = wanted.len() > 1;
                    return Err(
                        if is_file_above && error.kind() == ErrorKind::AlreadyExists {
                            ErrorKind::NotADirectory.into()
                        } else {
                            error
                        },
                    );
                }
            }
        }
        has_parent = true;
        wanted.pop();
    }
    Ok(first)
}

/// `mkdir(path, mode, isRecursive, done)`: the first directory it made, if it makes those above.
pub fn mkdir(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let mode = unsigned(call, 1)?;
    let is_recursive = is_true(call, 2);
    let work = move || {
        if is_recursive {
            make_directories(&path, mode).at("mkdir")
        } else {
            system::make_directory(&path, mode).at("mkdir")?;
            Ok(None)
        }
    };
    Ok(run(call, 3, work, |first| {
        first.map_or(Value::Undefined, |path| {
            path.to_string_lossy().into_owned().into()
        })
    }))
}

/// `mkdtemp(prefix, encoding, done)`: the directory it made.
pub fn mkdtemp(call: &Call<'_>) -> Completion {
    const LETTERS: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let prefix = path(call, 0);
    let names = Names::of(call, 1);
    let work = move || {
        loop {
            // The keys of a map are random.
            let mut random = RandomState::new().hash_one(0);
            let mut path = prefix.clone().into_os_string();
            for _ in 0..6 {
                let letter = usize::try_from(random % 62).unwrap_or(0);
                path.push(char::from(LETTERS[letter]).to_string());
                random /= 62;
            }
            match system::make_directory(Path::new(&path), 0o700) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                outcome => return outcome.map(|()| path).at("mkdtemp"),
            }
        }
    };
    Ok(run(call, 2, work, move |path| names.value(path)))
}

/// `rmdir(path, done)`.
pub fn rmdir(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let work = move || std::fs::remove_dir(&path).at("rmdir");
    Ok(run(call, 1, work, nothing))
}

/// Removes whatever is at a path.
fn remove(path: &Path) -> Outcome<()> {
    let metadata = std::fs::symlink_metadata(path)
        .at("lstat")
        .map_err(|failure| failure.with_path(path))?;
    if !metadata.is_dir() {
        return std::fs::remove_file(path)
            .at("unlink")
            .map_err(|failure| failure.with_path(path));
    }
    let entries = std::fs::read_dir(path)
        .at("scandir")
        .map_err(|failure| failure.with_path(path))?;
    for entry in entries.flatten() {
        match remove(&entry.path()) {
            // Something else removed it first.
            Err(failure) if failure.error.kind() == ErrorKind::NotFound => {}
            outcome => outcome?,
        }
    }
    std::fs::remove_dir(path)
        .at("rmdir")
        .map_err(|failure| failure.with_path(path))
}

/// `rm(path, retries, delay, done)`: with what is in it, trying again when it is in use.
pub fn rm(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let retries = crate::size(call, 1, 0)?;
    let delay = crate::size(call, 2, 0)? as u64;
    let work = move || {
        let mut attempts = 0;
        loop {
            let outcome = remove(&path);
            let is_busy = outcome.as_ref().is_err_and(|failure| {
                let (code, _) = system::code(&failure.error);
                ["EBUSY", "EMFILE", "ENFILE", "ENOTEMPTY", "EPERM"].contains(&code)
            });
            if !is_busy || attempts == retries {
                return outcome;
            }
            attempts += 1;
            std::thread::sleep(Duration::from_millis(delay * attempts as u64));
        }
    };
    Ok(run(call, 3, work, nothing))
}

/// `copy_file(from, to, mode, done)`.
pub fn copy_file(call: &Call<'_>) -> Completion {
    let (from, to) = (path(call, 0), path(call, 1));
    let mode = unsigned(call, 2)?;
    let work = move || system::copy_file(&from, &to, mode).at("copyfile");
    Ok(run(call, 3, work, nothing))
}

/// A directory's entries: their names, what they are, and the directories below that they're in.
#[derive(Default)]
struct Entries {
    names: Vec<OsString>,
    kinds: Vec<u32>,
    parents: Vec<OsString>,
}

impl Entries {
    fn into_value(self, names: Names) -> Value {
        let list = |values: Vec<Value>| js::create_array_from_list(values).into();
        let entries = Object::new();
        let own = self.names.into_iter().map(|name| names.value(name));
        entries.literal_property(key!("names"), list(own.collect()));
        let kinds = self.kinds.into_iter().map(Value::from);
        entries.literal_property(key!("kinds"), list(kinds.collect()));
        let parents = self.parents.into_iter();
        let parents = parents.map(|parent| parent.to_string_lossy().into_owned().into());
        entries.literal_property(key!("parents"), list(parents.collect()));
        entries.into()
    }
}

/// `UV_DIRENT_DIR`.
const DIRECTORY: u32 = 2;

/// The `UV_DIRENT_…` of what an entry is.
fn kind(file_type: &io::Result<FileType>) -> u32 {
    match file_type {
        Ok(own) if own.is_file() => 1,
        Ok(own) if own.is_dir() => DIRECTORY,
        Ok(own) if own.is_symlink() => 3,
        Ok(own) => system::special_kind(*own),
        Err(_) => 0,
    }
}

/// `scandir(path, encoding, isTyped, order, done)`: a directory's entries in order, unless
/// `isTyped` only by name. If `order` isn't 0, those further below too, whose names include the
/// directories that they are in: 1 is a level at a time, and 2 the last directory first, which
/// doesn't follow links if `isTyped`.
pub fn scandir(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let names = Names::of(call, 1);
    let (is_typed, order) = (is_true(call, 2), unsigned(call, 3)?);
    let work = move || {
        let mut entries = Entries::default();
        let mut directories = VecDeque::from([PathBuf::new()]);
        while let Some(inner) = if order == 2 {
            directories.pop_back()
        } else {
            directories.pop_front()
        } {
            let directory = if inner.as_os_str().is_empty() {
                path.clone()
            } else {
                path.join(&inner)
            };
            let mut own = std::fs::read_dir(&directory)
                .and_then(Iterator::collect::<io::Result<Vec<_>>>)
                .at("scandir")
                .map_err(|failure| failure.with_path(&directory))?;
            own.sort_by_key(DirEntry::file_name);
            for entry in own {
                let (name, kind) = (entry.file_name(), kind(&entry.file_type()));
                let inside = inner.join(&name);
                let is_entered = match order {
                    0 => false,
                    2 if is_typed => kind == DIRECTORY,
                    _ => kind == DIRECTORY || directory.join(&name).is_dir(),
                };
                if is_typed {
                    entries.names.push(name);
                    entries.kinds.push(kind);
                    if order > 0 {
                        entries.parents.push(inner.clone().into());
                    }
                } else {
                    entries.names.push(inside.clone().into());
                }
                if is_entered {
                    directories.push_back(inside);
                }
            }
        }
        Ok(entries)
    };
    Ok(run(call, 4, work, move |entries| entries.into_value(names)))
}

/// `opendir(path, done)`: a function `(count, encoding, done)` that returns the next entries, or
/// `null` at the end, and closes the directory if `count` is 0.
pub fn opendir(call: &Call<'_>) -> Completion {
    let path = path(call, 0);
    let work = move || std::fs::read_dir(&path).at("opendir");
    Ok(run(call, 1, work, |directory| {
        let directory = Arc::new(Mutex::new(Some(directory)));
        js::native_closure("read", move |call| {
            let directory = directory.clone();
            let count = crate::size(call, 0, 0)?;
            let names = Names::of(call, 1);
            let work = move || {
                let mut directory = directory.lock().unwrap_or_else(PoisonError::into_inner);
                if count == 0 {
                    *directory = None;
                }
                next_entries(directory.as_mut(), count).at("scandir")
            };
            Ok(run(call, 2, work, move |entries| {
                entries.map_or(Value::Null, |entries| entries.into_value(names))
            }))
        })
    }))
}

fn next_entries(directory: Option<&mut ReadDir>, count: usize) -> io::Result<Option<Entries>> {
    let mut entries = Entries::default();
    for entry in directory.into_iter().flatten().take(count) {
        let entry = entry?;
        entries.names.push(entry.file_name());
        entries.kinds.push(kind(&entry.file_type()));
    }
    Ok((!entries.names.is_empty()).then_some(entries))
}

/// `constants()`: `fs.constants`.
pub fn constants(_: &Call<'_>) -> Completion {
    let constants = Object::create(None);
    let own = [("UV_FS_SYMLINK_DIR", 1), ("UV_FS_SYMLINK_JUNCTION", 2)];
    let copying = [
        ("UV_FS_COPYFILE_EXCL", 1),
        ("COPYFILE_EXCL", 1),
        ("UV_FS_COPYFILE_FICLONE", 2),
        ("COPYFILE_FICLONE", 2),
        ("UV_FS_COPYFILE_FICLONE_FORCE", 4),
        ("COPYFILE_FICLONE_FORCE", 4),
    ];
    let own = own.iter().chain(system::CONSTANTS).chain(&copying);
    for &(name, value) in own {
        constants.literal_property(name.into(), value.into());
    }
    Ok(constants.into())
}

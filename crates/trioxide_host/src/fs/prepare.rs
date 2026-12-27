//! What each function of `node:fs` checks and then does. Those of both `node:fs` and
//! `node:fs/promises` are here.

use std::{
    fs::File,
    hash::{BuildHasher, RandomState},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use trioxide_ecma::{self as js, Completion, ErrorKind as Kind, JsString, Value};

use super::{
    arguments::{
        self, Data, MAX_INT32, MAX_UINT32, Options, bits, descriptor, numeric, owner,
        reading_place, time, writing_place,
    },
    directory,
    entries::{self, Order},
    failure::{At, Explain, Failure, Names, Of, Outcome, Problem, Refusal},
    files::{self, Target},
    operation::{Operation, Way, aborted_by, at},
    path::FilePath,
    stats::{self, Stats},
    system,
};
use crate::{
    buffer,
    errors::{self, MAX_SAFE_INTEGER, check_boolean, check_integer, invalid_value},
    path as paths,
    util::types::is_view,
};

fn path_at(given: &[Value], index: usize, name: &str) -> Completion<FilePath> {
    FilePath::check(at(given, index), name)
}

fn path(given: &[Value]) -> Completion<FilePath> {
    path_at(given, 0, "path")
}

fn fd(given: &[Value]) -> Completion<i32> {
    descriptor(at(given, 0), "fd")
}

/// Something that is done to a path.
fn on_path(
    path: FilePath,
    call: &'static str,
    work: impl FnOnce(&Path) -> io::Result<()> + Send + 'static,
) -> Operation {
    let names = Names::of(&path);
    let own = path.own;
    Operation::act(names, move || work(&own).at(call))
}

/// Something that is done to two paths.
fn on_both(
    path: FilePath,
    dest: FilePath,
    call: &'static str,
    work: impl FnOnce(&Path, &Path) -> io::Result<()> + Send + 'static,
) -> Operation {
    let names = Names::both(&path, &dest);
    let (path, dest) = (path.own, dest.own);
    Operation::act(names, move || work(&path, &dest).at(call))
}

/// Something that is done to an open file.
fn on_file(
    descriptor: i32,
    call: &'static str,
    work: impl FnOnce(&File) -> io::Result<()> + Send + 'static,
) -> Operation {
    let file = files::get(descriptor);
    Operation::act(Names::default(), move || work(&*file.at(call)?).at(call))
}

// Files

pub(super) fn open(given: &[Value]) -> Completion<Operation> {
    let path = path(given)?;
    let flags = arguments::flags(at(given, 1), "flags")?;
    let mode = arguments::mode(at(given, 2), "mode", Some(0o666))?;
    let names = Names::of(&path);
    let own = path.own;
    let work = move || system::open(&own, flags, mode).at("open");
    Ok(Operation::new(names, work, |file| {
        Ok(files::insert(file).into())
    }))
}

pub(super) fn close(given: &[Value]) -> Completion<Operation> {
    Ok(closing(fd(given)?))
}

pub(super) fn closing(descriptor: i32) -> Operation {
    let file = files::remove(descriptor).at("close");
    Operation::act(Names::default(), move || file.map(drop))
}

/// Reads into a view, unless there is nothing to read.
pub(super) fn read_into(
    descriptor: i32,
    view: &Value,
    given: &[Value],
) -> Completion<Option<Operation>> {
    let Some(place) = reading_place(view, given)? else {
        return Ok(None);
    };
    let file = files::get(descriptor).at("read");
    let (offset, length, position) = (place.offset, place.length, place.position);
    let view = view.clone();
    Ok(Some(Operation::starting(move |done| {
        let Some(done) = done else {
            let count = file.and_then(|file| {
                js::with_bytes_mut(&view, |bytes| {
                    let bytes = bytes.get_mut(offset..offset.saturating_add(length));
                    files::read(&file, bytes.unwrap_or_default(), position)
                })
                .unwrap_or(Ok(0))
            });
            return counted(count);
        };
        let work = move || files::read_new(&*file?, length, position);
        let finish = move |bytes: Vec<u8>| {
            js::with_bytes_mut(&view, |view| {
                if let Some(view) = view.get_mut(offset..offset + bytes.len()) {
                    view.copy_from_slice(&bytes);
                }
            });
            Ok(bytes.len().into())
        };
        Operation::new(Names::default(), work, finish).begin(done)
    })))
}

/// How many bytes were read or written, or why none were.
fn counted(outcome: Outcome<usize>) -> Completion {
    match outcome {
        Ok(count) => Ok(count.into()),
        Err(failure) => Err(failure.explain(&Names::default())),
    }
}

/// Writes a view, or a string with a position and an encoding.
pub(super) fn write_from(descriptor: i32, value: &Value, given: &[Value]) -> Completion<Operation> {
    let encoding = at(given, 1);
    let data = Data::check(value, encoding, "buffer")?;
    let (range, position) = match &data {
        Data::View(view) => {
            let place = writing_place(view, given)?;
            let end = place.offset.saturating_add(place.length);
            (Some(place.offset..end), place.position)
        }
        Data::Text(text, buffer_encoding) => {
            if *buffer_encoding == buffer::Encoding::Hex && text.len() % 2 != 0 {
                let reason = format!("is invalid for data of length {}", text.len());
                return Err(invalid_value("encoding", encoding, &reason));
            }
            (None, numeric(at(given, 0)))
        }
    };
    let file = files::get(descriptor).at("write");
    Ok(Operation::starting(move |done| {
        let part = |bytes: &[u8]| match &range {
            Some(range) => bytes.get(range.clone()).unwrap_or_default().to_vec(),
            None => bytes.to_vec(),
        };
        let Some(done) = done else {
            return counted(file.and_then(|file| {
                data.with(|bytes| {
                    let bytes = match &range {
                        Some(range) => bytes.get(range.clone()).unwrap_or_default(),
                        None => bytes,
                    };
                    files::write(&file, bytes, position)
                })
            }));
        };
        let bytes = data.with(part);
        let work = move || files::write(&*file?, &bytes, position);
        Operation::new(Names::default(), work, |count: usize| Ok(count.into())).begin(done)
    }))
}

pub(super) fn read_vectors(descriptor: i32, given: &[Value]) -> Completion<Operation> {
    let views = arguments::views(at(given, 0))?;
    let position = numeric(at(given, 1));
    let file = files::get(descriptor).at("read");
    let length = views.iter().map(arguments::length_of).sum();
    let is_empty = views.is_empty();
    let work = move || {
        if is_empty {
            // Nowhere to read is an error, unlike nothing to write.
            return Err(io::Error::from(ErrorKind::InvalidInput)).at("read");
        }
        files::read_new(&*file?, length, position)
    };
    let finish = move |bytes: Vec<u8>| {
        let mut rest = bytes.as_slice();
        for view in &views {
            js::with_bytes_mut(view, |view| {
                let count = view.len().min(rest.len());
                let (own, others) = rest.split_at(count);
                view[..count].copy_from_slice(own);
                rest = others;
            });
        }
        Ok(bytes.len().into())
    };
    Ok(Operation::new(Names::default(), work, finish))
}

pub(super) fn write_vectors(descriptor: i32, given: &[Value]) -> Completion<Operation> {
    let mut bytes = Vec::new();
    for view in arguments::views(at(given, 0))? {
        js::with_bytes(&view, |view| bytes.extend_from_slice(view));
    }
    let position = numeric(at(given, 1));
    let file = files::get(descriptor).at("write");
    let work = move || {
        if bytes.is_empty() {
            return Ok(0);
        }
        files::write(&*file?, &bytes, position)
    };
    Ok(Operation::new(Names::default(), work, |count: usize| {
        Ok(count.into())
    }))
}

pub(super) fn read_file(given: &[Value]) -> Completion<Operation> {
    let options = Options::check(at(given, 1))?;
    let is_buffer = options.is_buffer();
    let target = Target::check(at(given, 0))?;
    let flags = arguments::flags(&options.get("flag")?, "options.flag")?;
    let encoding = options.has_encoding().then(|| options.text_encoding());
    let names = Names {
        path: target.path(),
        dest: None,
    };
    let opening = target.opening();
    let work = move || {
        let file = opening.open(flags, 0o666, "fstat")?;
        let mut bytes = Vec::new();
        (&*file).read_to_end(&mut bytes).at("read")?;
        Ok::<_, Failure>(bytes)
    };
    let finish = move |bytes: Vec<u8>| {
        if is_buffer {
            let message = "Unknown encoding: buffer";
            return Err(js::coded_error(Kind::Type, "ERR_UNKNOWN_ENCODING", message));
        }
        Ok(match encoding {
            None => buffer::create(bytes),
            Some(encoding) => buffer::decode(&bytes, encoding).into(),
        })
    };
    Ok(Operation::new(names, work, finish).with_signal(options.signal))
}

pub(super) fn write_file(given: &[Value]) -> Completion<Operation> {
    let options = Options::check(at(given, 2))?;
    write_with(at(given, 0), at(given, 1), options, "w")
}

pub(super) fn append_file(given: &[Value]) -> Completion<Operation> {
    let options = Options::check(at(given, 2))?;
    write_with(at(given, 0), at(given, 1), options, "a")
}

/// Writes a whole file, which `flag` says how to open if the options don't.
fn write_with(file: &Value, data: &Value, options: Options, flag: &str) -> Completion<Operation> {
    let flush = options.get("flush")?;
    let is_flushed = !flush.is_nullish() && check_boolean(&flush, "options.flush")?;
    let data = Data::check(data, &options.encoding, "data")?;
    let target = Target::check(file)?;
    let own = options.get("flag")?;
    let own = if js::to_boolean(&own) && !(flag == "a" && target.path().is_none()) {
        own
    } else {
        flag.into()
    };
    let flags = arguments::flags(&own, "flags")?;
    let mode = arguments::mode(&options.get("mode")?, "mode", Some(0o666))?;
    let names = Names {
        path: target.path(),
        dest: None,
    };
    let opening = target.opening();
    let save = move |bytes: &[u8]| {
        let file = opening.open(flags, mode, "write")?;
        (&*file).write_all(bytes).at("write")?;
        if is_flushed {
            file.sync_all().at("fsync")?;
        }
        Ok::<_, Failure>(())
    };
    let start = move |done| match done {
        None => match data.with(save) {
            Ok(()) => Ok(Value::Undefined),
            Err(failure) => Err(failure.explain(&names)),
        },
        Some(done) => {
            let bytes = data.to_vec();
            Operation::act(names, move || save(&bytes)).begin(done)
        }
    };
    Ok(Operation::starting(start).with_signal(options.signal))
}

/// Whether data comes from an iterator.
fn is_iterable(data: &Value) -> Completion<bool> {
    if data.is_nullish() || matches!(data, Value::String(_)) || is_view(data) {
        return Ok(false);
    }
    let method = js::get_v(data, &js::Symbol::async_iterator().into())?;
    let method = if method.is_nullish() {
        js::get_v(data, &js::Symbol::iterator().into())?
    } else {
        method
    };
    Ok(js::to_boolean(&method))
}

fn check_aborted(signal: &Value) -> Completion<()> {
    if !signal.is_undefined() && js::to_boolean(&js::get_v_at(signal, js::site!("aborted"))?) {
        return Err(aborted_by(signal)?);
    }
    Ok(())
}

/// Writes data, or each of what gives data, on from where a file is.
pub(super) fn write_all(descriptor: i32, data: &Value, options: &Value) -> Completion<Operation> {
    if !is_iterable(data)? {
        return write_file(&[descriptor.into(), data.clone(), options.clone()]);
    }
    let options = Options::check(options)?;
    let data = data.clone();
    Ok(Operation::steps(move |way| async move {
        write_each(&way, descriptor, &data, &options).await
    }))
}

async fn write_each(way: &Way, descriptor: i32, data: &Value, options: &Options) -> Completion {
    let Way::Later(own) = way else {
        unreachable!("only functions with promises take iterators");
    };
    check_aborted(&options.signal)?;
    let mut chunks = js::get_async_iterator(data, "data")?;
    loop {
        let next = own.await_value(chunks.start_next()?).await?;
        let Some(chunk) = chunks.complete_next(&next)? else {
            return Ok(Value::Undefined);
        };
        let write = || {
            check_aborted(&options.signal)?;
            let options = Options {
                encoding: options.encoding.clone(),
                ..Options::default()
            };
            if is_view(&chunk) || matches!(chunk, Value::String(_)) {
                return write_with(&descriptor.into(), &chunk, options, "a");
            }
            let class = Value::from(buffer::constructor());
            let from = js::Method::member(&class, js::site!("from"))?;
            let chunk = from.call(&[chunk], "Buffer.from")?;
            write_with(&descriptor.into(), &chunk, options, "a")
        };
        let written = match write() {
            Ok(operation) => way.run(operation).await,
            Err(error) => Err(error),
        };
        if let Err(error) = written {
            let error = error.into_value();
            let thrown = Err(js::Throw::new(error.clone()).into());
            // The error that ends it is the one that counts.
            let _ = chunks.close_after_async(own, thrown).await;
            return Err(js::Throw::new(error));
        }
    }
}

/// `writeFile` and `appendFile` of `node:fs/promises`, which also take iterators.
pub(super) fn write_file_or_iterator(given: &[Value], flag: &'static str) -> Completion<Operation> {
    let options = Options::check(at(given, 2))?;
    if !is_iterable(at(given, 1))? {
        return write_with(at(given, 0), at(given, 1), options, flag);
    }
    let (path, data) = (at(given, 0).clone(), at(given, 1).clone());
    Ok(Operation::steps(move |way| async move {
        check_aborted(&options.signal)?;
        let own = options.get("flag")?;
        let own = if js::to_boolean(&own) {
            own
        } else {
            flag.into()
        };
        let mode = options.get("mode")?;
        let descriptor = way.run(open(&[path, own, mode])?).await?;
        let descriptor = self::descriptor(&descriptor, "fd")?;
        let result = async {
            write_each(&way, descriptor, &data, &options).await?;
            if js::to_boolean(&options.get("flush")?) {
                way.run(fsync(&[descriptor.into()])?).await?;
            }
            Ok(Value::Undefined)
        }
        .await;
        way.run(closing(descriptor)).await?;
        result
    }))
}

/// How long to make a file.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "saturates"
)]
fn length(value: &Value) -> Completion<u64> {
    if value.is_undefined() {
        return Ok(0);
    }
    Ok(check_integer(value, "len", -MAX_SAFE_INTEGER, MAX_SAFE_INTEGER)? as u64)
}

pub(super) fn ftruncate(given: &[Value]) -> Completion<Operation> {
    let descriptor = fd(given)?;
    let length = length(at(given, 1))?;
    Ok(on_file(descriptor, "ftruncate", move |file| {
        file.set_len(length)
    }))
}

pub(super) fn truncate(given: &[Value]) -> Completion<Operation> {
    if matches!(at(given, 0), Value::Number(_)) {
        return ftruncate(given);
    }
    let length = length(at(given, 1))?;
    let path = path(given)?;
    let names = Names::of(&path);
    let own = path.own;
    let flags = system::O_RDWR;
    Ok(Operation::act(names, move || {
        let file = system::open(&own, flags, 0o666).at("open")?;
        file.set_len(length).at("ftruncate")
    }))
}

pub(super) fn fsync(given: &[Value]) -> Completion<Operation> {
    Ok(on_file(fd(given)?, "fsync", File::sync_all))
}

pub(super) fn fdatasync(given: &[Value]) -> Completion<Operation> {
    Ok(on_file(fd(given)?, "fdatasync", File::sync_data))
}

pub(super) fn copy_file(given: &[Value]) -> Completion<Operation> {
    let (from, to) = (path_at(given, 0, "src")?, path_at(given, 1, "dest")?);
    let mode = bits(at(given, 2))?;
    Ok(on_both(from, to, "copyfile", move |from, to| {
        system::copy_file(from, to, mode)
    }))
}

// What the system knows about files

pub(super) fn access(given: &[Value]) -> Completion<Operation> {
    let path = path(given)?;
    let mode = bits(at(given, 1))?;
    Ok(on_path(path, "access", move |path| {
        system::access(path, mode)
    }))
}

fn is_bigint(options: &Value) -> Completion<bool> {
    if options.is_nullish() {
        return Ok(false);
    }
    Ok(js::to_boolean(&js::get_v_at(options, js::site!("bigint"))?))
}

fn looking(
    given: &[Value],
    call: &'static str,
    look: fn(&Path) -> io::Result<std::fs::Metadata>,
) -> Completion<Operation> {
    let path = path(given)?;
    let is_bigint = is_bigint(at(given, 1))?;
    let names = Names::of(&path);
    let own = path.own;
    let work = move || Ok::<_, Failure>(Stats::of(&look(&own).at(call)?));
    Ok(Operation::new(names, work, move |stats| {
        Ok(stats.into_value(is_bigint))
    }))
}

pub(super) fn stat(given: &[Value]) -> Completion<Operation> {
    looking(given, "stat", |path| std::fs::metadata(path))
}

pub(super) fn lstat(given: &[Value]) -> Completion<Operation> {
    looking(given, "lstat", |path| std::fs::symlink_metadata(path))
}

/// `statSync` and `lstatSync`, which may return nothing where there is nothing.
pub(super) fn stat_now(given: &[Value], follows: bool) -> Completion {
    use std::io::ErrorKind::{NotADirectory, NotFound};

    let path = path(given)?;
    let options = at(given, 1);
    let is_bigint = is_bigint(options)?;
    let found = if follows {
        std::fs::metadata(&path.own)
    } else {
        std::fs::symlink_metadata(&path.own)
    };
    let error = match found {
        Ok(metadata) => return Ok(Stats::of(&metadata).into_value(is_bigint)),
        Err(error) => error,
    };
    let is_nothing = error.kind() == NotFound || (follows && error.kind() == NotADirectory);
    if is_nothing && !options.is_nullish() {
        let throws = js::get_v_at(options, js::site!("throwIfNoEntry"))?;
        if matches!(throws, Value::Boolean(js::Boolean::False)) {
            return Ok(Value::Undefined);
        }
    }
    let call = if follows { "stat" } else { "lstat" };
    let failure = Err::<(), _>(error).at(call).unwrap_err();
    Err(failure.explain(&Names::of(&path)))
}

pub(super) fn fstat(given: &[Value]) -> Completion<Operation> {
    let file = files::get(fd(given)?).at("fstat");
    let is_bigint = is_bigint(at(given, 1))?;
    let work = move || Ok::<_, Failure>(Stats::of(&file?.metadata().at("fstat")?));
    Ok(Operation::new(Names::default(), work, move |stats| {
        Ok(stats.into_value(is_bigint))
    }))
}

pub(super) fn statfs(given: &[Value]) -> Completion<Operation> {
    let path = path(given)?;
    let is_bigint = is_bigint(at(given, 1))?;
    let names = Names::of(&path);
    let own = path.own;
    let work = move || system::statfs(&own).at("statfs");
    Ok(Operation::new(names, work, move |numbers| {
        Ok(stats::statfs(numbers, is_bigint))
    }))
}

pub(super) fn chmod(given: &[Value]) -> Completion<Operation> {
    let path = path(given)?;
    let mode = arguments::mode(at(given, 1), "mode", None)?;
    Ok(on_path(path, "chmod", move |path| {
        system::chmod(path, mode)
    }))
}

pub(super) fn fchmod(given: &[Value]) -> Completion<Operation> {
    let descriptor = fd(given)?;
    let mode = arguments::mode(at(given, 1), "mode", None)?;
    Ok(on_file(descriptor, "fchmod", move |file| {
        system::fchmod(file, mode)
    }))
}

fn change_owner(given: &[Value], is_followed: bool) -> Completion<Operation> {
    let path = path(given)?;
    let (user, group) = (owner(at(given, 1), "uid")?, owner(at(given, 2), "gid")?);
    let call = if is_followed { "chown" } else { "lchown" };
    Ok(on_path(path, call, move |path| {
        system::chown(path, user, group, is_followed)
    }))
}

pub(super) fn chown(given: &[Value]) -> Completion<Operation> {
    change_owner(given, true)
}

pub(super) fn lchown(given: &[Value]) -> Completion<Operation> {
    change_owner(given, false)
}

pub(super) fn fchown(given: &[Value]) -> Completion<Operation> {
    let descriptor = fd(given)?;
    let (user, group) = (owner(at(given, 1), "uid")?, owner(at(given, 2), "gid")?);
    Ok(on_file(descriptor, "fchown", move |file| {
        system::fchown(file, user, group)
    }))
}

fn change_times(given: &[Value], is_followed: bool) -> Completion<Operation> {
    let path = path(given)?;
    let (accessed, modified) = (time(at(given, 1), "time")?, time(at(given, 2), "time")?);
    let call = if is_followed { "utime" } else { "lutime" };
    Ok(on_path(path, call, move |path| {
        system::utimes(path, accessed, modified, is_followed)
    }))
}

pub(super) fn utimes(given: &[Value]) -> Completion<Operation> {
    change_times(given, true)
}

pub(super) fn lutimes(given: &[Value]) -> Completion<Operation> {
    change_times(given, false)
}

pub(super) fn futimes(given: &[Value]) -> Completion<Operation> {
    let descriptor = fd(given)?;
    let (accessed, modified) = (time(at(given, 1), "atime")?, time(at(given, 2), "mtime")?);
    Ok(on_file(descriptor, "futime", move |file| {
        system::futimes(file, accessed, modified)
    }))
}

// Names

pub(super) fn rename(given: &[Value]) -> Completion<Operation> {
    let (from, to) = (path_at(given, 0, "oldPath")?, path_at(given, 1, "newPath")?);
    Ok(on_both(from, to, "rename", |from, to| {
        std::fs::rename(from, to)
    }))
}

pub(super) fn link(given: &[Value]) -> Completion<Operation> {
    let existing = path_at(given, 0, "existingPath")?;
    let added = path_at(given, 1, "newPath")?;
    Ok(on_both(existing, added, "link", |existing, added| {
        std::fs::hard_link(existing, added)
    }))
}

pub(super) fn symlink(given: &[Value]) -> Completion<Operation> {
    let kind = match at(given, 2) {
        Value::String(kind) if !kind.is_empty() => Some(kind.to_string()),
        _ => None,
    };
    if let Some(kind) = &kind
        && !["dir", "file", "junction"].contains(&kind.as_str())
    {
        let message = format!(
            "Symlink type must be one of \"dir\", \"file\", or \"junction\". Received \"{kind}\""
        );
        return Err(js::coded_error(
            Kind::Error,
            "ERR_FS_INVALID_SYMLINK_TYPE",
            &message,
        ));
    }
    let (target, path) = (path_at(given, 0, "target")?, path_at(given, 1, "path")?);
    Ok(on_both(target, path, "symlink", move |target, path| {
        // Windows has two kinds of links.
        let is_directory = match kind {
            Some(kind) => kind != "file",
            None if cfg!(windows) => super::path::parent(path).join(target).is_dir(),
            None => true,
        };
        system::symlink(target, path, is_directory)
    }))
}

pub(super) fn readlink(given: &[Value]) -> Completion<Operation> {
    let text = Options::check(at(given, 1))?.text();
    let path = path(given)?;
    let names = Names::of(&path);
    let own = path.own;
    let work = move || std::fs::read_link(&own).at("readlink");
    Ok(Operation::new(names, work, move |to: PathBuf| {
        Ok(text.give(to.into()))
    }))
}

pub(super) fn unlink(given: &[Value]) -> Completion<Operation> {
    Ok(on_path(path(given)?, "unlink", |path| {
        std::fs::remove_file(path)
    }))
}

fn resolve(path: &Path) -> Outcome<PathBuf> {
    let own = std::fs::canonicalize(path).at("realpath")?;
    Ok(system::without_prefix(own))
}

pub(super) fn native_realpath(given: &[Value]) -> Completion<Operation> {
    let text = Options::check(at(given, 1))?.text();
    let path = path(given)?;
    let names = Names::of(&path);
    let own = path.own;
    Ok(Operation::new(
        names,
        move || resolve(&own),
        move |to: PathBuf| Ok(text.give(to.into())),
    ))
}

pub(super) fn realpath(given: &[Value]) -> Completion<Operation> {
    let text = Options::check(at(given, 1))?.text();
    let path = path(given)?;
    let path = FilePath::of(paths::resolved(&[path.shown()])?);
    let names = Names::of(&path);
    let own = path.own;
    let work = move || resolve(&own).map_err(|failure| find_missing(&own, failure));
    Ok(Operation::new(names, work, move |to: PathBuf| {
        Ok(text.give(to.into()))
    }))
}

/// Node resolves one name after the other, and says which it couldn't.
fn find_missing(path: &Path, failure: Failure) -> Failure {
    let mut current = PathBuf::new();
    for part in path.components() {
        let next = current.join(part);
        let found = std::fs::symlink_metadata(&next)
            .at("lstat")
            .and_then(|found| {
                if found.is_symlink() {
                    std::fs::metadata(&next).at("stat")?;
                    return resolve(&next);
                }
                Ok(next.clone())
            });
        match found.of(&next) {
            Ok(found) => current = found,
            Err(failure) => return failure,
        }
    }
    failure
}

// Directories

pub(super) fn mkdir(given: &[Value]) -> Completion<Operation> {
    let options = at(given, 1);
    let (mode, is_recursive, name) = match options {
        Value::Number(_) | Value::String(_) => (options.clone(), false, "mode"),
        Value::Undefined | Value::Null => (Value::Undefined, false, "options.mode"),
        _ => {
            let mode = js::get_v_at(options, js::site!("mode"))?;
            let recursive = js::get_v_at(options, js::site!("recursive"))?;
            let is_recursive =
                !recursive.is_undefined() && check_boolean(&recursive, "options.recursive")?;
            (mode, is_recursive, "options.mode")
        }
    };
    let mode = arguments::mode(&mode, name, Some(0o777))?;
    let path = path(given)?;
    let names = Names::of(&path);
    let own = path.own;
    let work = move || {
        if is_recursive {
            return make_directories(&own, mode).at("mkdir");
        }
        system::make_directory(&own, mode).at("mkdir")?;
        Ok(None)
    };
    Ok(Operation::new(names, work, |first: Option<PathBuf>| {
        Ok(first.map_or(Value::Undefined, |path| super::failure::shown(&path)))
    }))
}

/// Makes a directory and those it is in, and returns the first it made.
pub(super) fn make_directories(path: &Path, mode: u32) -> io::Result<Option<PathBuf>> {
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

pub(super) fn mkdtemp(given: &[Value]) -> Completion<Operation> {
    let text = Options::check(at(given, 1))?.text();
    let prefix = path_at(given, 0, "prefix")?;
    let shown = JsString::from(format!("{}XXXXXX", prefix.text()));
    let names = Names::of(&FilePath::of(shown));
    let own = prefix.own;
    let work = move || make_temporary(&own).at("mkdtemp");
    Ok(Operation::new(names, work, move |path: PathBuf| {
        Ok(text.give(path.into()))
    }))
}

fn make_temporary(prefix: &Path) -> io::Result<PathBuf> {
    const LETTERS: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    loop {
        // The keys of a map are random.
        let mut random = RandomState::new().hash_one(0);
        let mut path = prefix.as_os_str().to_owned();
        for _ in 0..6 {
            let letter = usize::try_from(random % 62).unwrap_or(0);
            path.push(char::from(LETTERS[letter]).to_string());
            random /= 62;
        }
        let path = PathBuf::from(path);
        match system::make_directory(&path, 0o700) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            outcome => return outcome.map(|()| path),
        }
    }
}

/// `readdir`, given how it goes through what is below.
fn reading_directory(given: &[Value], order: Order) -> Completion<Operation> {
    let options = Options::check(at(given, 1))?;
    let recursive = options.get("recursive")?;
    let is_recursive = !recursive.is_nullish() && check_boolean(&recursive, "options.recursive")?;
    let path = path(given)?;
    let is_typed = js::to_boolean(&options.get("withFileTypes")?);
    let order = if is_recursive { order } else { Order::Only };
    let text = options.text();
    let own = path.own.clone();
    let work = move || entries::scan(&own, is_typed, order);
    Ok(Operation::new(Names::of(&path), work, move |entries| {
        Ok(entries.into_value(&path, text, is_typed))
    }))
}

pub(super) fn readdir(given: &[Value]) -> Completion<Operation> {
    reading_directory(given, Order::Levels)
}

/// The one of `node:fs/promises`.
pub(super) fn readdir_last_first(given: &[Value]) -> Completion<Operation> {
    reading_directory(given, Order::LastFirst)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it is checked"
)]
pub(super) fn opendir(given: &[Value]) -> Completion<Operation> {
    let path = path(given)?;
    let options = Options::check(at(given, 1))?;
    let size = if options.own.is_undefined()
        || !js::has_property(&options.own, &Value::from("bufferSize"))?
    {
        32
    } else {
        let size = options.get("bufferSize")?;
        check_integer(&size, "options.bufferSize", 1.0, MAX_UINT32)? as usize
    };
    let is_recursive = js::to_boolean(&options.get("recursive")?);
    let text = options.text();
    let own = path.own.clone();
    let work = move || std::fs::read_dir(&own).at("opendir");
    Ok(Operation::new(Names::of(&path), work, move |directory| {
        Ok(directory::create(path, directory, size, text, is_recursive))
    }))
}

/// How `rm` and `rmdir` remove.
struct Removal {
    is_recursive: bool,
    is_forced: bool,
    delay: u64,
    retries: usize,
}

impl Removal {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is checked"
    )]
    fn check(options: &Value) -> Completion<Self> {
        let mut own = Self {
            is_recursive: false,
            is_forced: false,
            delay: 100,
            retries: 0,
        };
        if options.is_undefined() {
            return Ok(own);
        }
        errors::check_object(options, "options")?;
        let flag = |name: &str| {
            let value = crate::common::own(options, name)?;
            Ok(!value.is_undefined() && check_boolean(&value, &format!("options.{name}"))?)
        };
        own.is_recursive = flag("recursive")?;
        own.is_forced = flag("force")?;
        let number = |name: &str, most: f64| {
            if !js::object_has_own(options, &Value::from(name))? {
                return Ok(None);
            }
            let value = crate::common::get(options, name)?;
            check_integer(&value, &format!("options.{name}"), 0.0, most).map(Some)
        };
        if let Some(delay) = number("retryDelay", MAX_INT32)? {
            own.delay = delay as u64;
        }
        if let Some(retries) = number("maxRetries", MAX_UINT32)? {
            own.retries = retries as usize;
        }
        Ok(own)
    }

    fn remove(&self, path: &Path) -> Result<(), Problem> {
        let found = match std::fs::symlink_metadata(path) {
            Err(error) if self.is_forced && error.kind() == ErrorKind::NotFound => return Ok(()),
            found => found.at("lstat")?,
        };
        if found.is_dir() && !self.is_recursive {
            return Err(Refusal {
                code: "ERR_FS_EISDIR",
                prefix: "Path is a directory",
                reason: "EISDIR",
                message: "is a directory".to_owned(),
                path: path.to_owned(),
                call: "rm",
            }
            .into());
        }
        let mut attempts = 0;
        loop {
            let outcome = remove_all(path);
            let is_busy = outcome.as_ref().is_err_and(|failure| {
                let (code, _) = system::code(&failure.error);
                ["EBUSY", "EMFILE", "ENFILE", "ENOTEMPTY", "EPERM"].contains(&code)
            });
            if !is_busy || attempts == self.retries {
                return Ok(outcome?);
            }
            attempts += 1;
            std::thread::sleep(Duration::from_millis(self.delay * attempts as u64));
        }
    }
}

/// Removes whatever is at a path.
fn remove_all(path: &Path) -> Outcome<()> {
    let metadata = std::fs::symlink_metadata(path).at("lstat").of(path)?;
    if !metadata.is_dir() {
        return std::fs::remove_file(path).at("unlink").of(path);
    }
    let entries = std::fs::read_dir(path).at("scandir").of(path)?;
    for entry in entries.flatten() {
        match remove_all(&entry.path()) {
            // Something else removed it first.
            Err(failure) if failure.error.kind() == ErrorKind::NotFound => {}
            outcome => outcome?,
        }
    }
    std::fs::remove_dir(path).at("rmdir").of(path)
}

pub(super) fn rm(given: &[Value]) -> Completion<Operation> {
    let path = path(given)?;
    let removal = Removal::check(at(given, 1))?;
    let names = Names::of(&path);
    let own = path.own;
    Ok(Operation::act(names, move || removal.remove(&own)))
}

pub(super) fn rmdir(given: &[Value]) -> Completion<Operation> {
    let path = path(given)?;
    let removal = Removal::check(at(given, 1))?;
    let names = Names::of(&path);
    let own = path.own;
    Ok(Operation::act(names, move || {
        if removal.is_recursive
            && std::fs::symlink_metadata(&own)
                .at("lstat")
                .map_err(Problem::from)?
                .is_dir()
        {
            return removal.remove(&own);
        }
        Ok(std::fs::remove_dir(&own).at("rmdir")?)
    }))
}

/// What `read` got: a view and where in it to read, or options with both.
pub(super) fn split_reading(given: &[Value]) -> Completion<(Value, Vec<Value>)> {
    let first = at(given, 0);
    if is_view(first) {
        return Ok((first.clone(), given[1..].to_vec()));
    }
    let mut view = Value::Undefined;
    if !first.is_nullish() {
        errors::check_object(first, "options")?;
        view = js::get_v_at(first, js::site!("buffer"))?;
    }
    if view.is_nullish() {
        view = buffer::create(vec![0; 16384]);
    }
    Ok((view, vec![first.clone()]))
}

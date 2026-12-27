//! `node:fs`: files and directories.
//!
//! Most functions come in three forms: one for which the program waits, one with a callback and
//! one that returns a promise. What each does is in `prepare`, which checks the arguments and
//! returns an [`Operation`](operation::Operation).

mod arguments;
mod copy;
mod directory;
mod entries;
mod failure;
mod files;
mod find;
mod handle;
mod operation;
mod path;
mod prepare;
mod promises;
mod stats;
#[cfg(unix)]
#[path = "fs/unix.rs"]
mod system;
#[cfg(windows)]
#[path = "fs/windows.rs"]
mod system;

use trioxide_ecma::{self as js, Attributes, Call, Completion, Object, Value};

#[cfg(all(feature = "watch", any(target_os = "linux", target_os = "android")))]
pub(crate) use failure::listed;
pub use promises::exports as promises;
pub use stats::exports as stats;

use self::{
    arguments::{check_view, descriptor, seconds, views},
    operation::{Operation, at, call, calling_back, waiting},
    path::FilePath,
};
use crate::{common, errors::check_function, optional, util};

/// The function that waits for what `prepare` does.
macro_rules! sync {
    ($name:literal $length:literal $prepare:expr) => {
        ($name, $length, |call: &Call<'_>| waiting(call, $prepare))
    };
}

/// The function that calls back with what comes of it.
macro_rules! later {
    ($name:literal $length:literal $prepare:expr) => {
        ($name, $length, |call: &Call<'_>| {
            calling_back(call, $prepare)
        })
    };
}

/// A function of a part that only some programs have.
macro_rules! part {
    ($name:literal $length:literal $part:literal) => {
        ($name, $length, |call: &Call<'_>| {
            let part = optional::required_part(&$part.into(), concat!("`fs.", $name, "`"))?;
            js::call(&common::get(&part, $name)?, &part, call.arguments)
        })
    };
}

/// In the order that Node has them.
const FUNCTIONS: &[(&str, u32, js::Code)] = &[
    later!("appendFile" 4 prepare::append_file),
    sync!("appendFileSync" 3 prepare::append_file),
    later!("access" 3 prepare::access),
    sync!("accessSync" 2 prepare::access),
    later!("chown" 4 prepare::chown),
    sync!("chownSync" 3 prepare::chown),
    later!("chmod" 3 prepare::chmod),
    sync!("chmodSync" 2 prepare::chmod),
    ("close", 1, close),
    sync!("closeSync" 1 prepare::close),
    later!("copyFile" 4 prepare::copy_file),
    sync!("copyFileSync" 3 prepare::copy_file),
    ("cp", 4, cp),
    sync!("cpSync" 3 copy::cp_sync),
    ("createReadStream", 2, |call| {
        new_stream(call, "ReadStream", "`fs.createReadStream`")
    }),
    ("createWriteStream", 2, |call| {
        new_stream(call, "WriteStream", "`fs.createWriteStream`")
    }),
    ("exists", 2, exists),
    (
        "existsSync",
        1,
        |call| Ok(does_exist(call.arguments).into()),
    ),
    later!("fchown" 4 prepare::fchown),
    sync!("fchownSync" 3 prepare::fchown),
    later!("fchmod" 3 prepare::fchmod),
    sync!("fchmodSync" 2 prepare::fchmod),
    later!("fdatasync" 2 prepare::fdatasync),
    sync!("fdatasyncSync" 1 prepare::fdatasync),
    later!("fstat" 1 prepare::fstat),
    sync!("fstatSync" 1 prepare::fstat),
    later!("fsync" 2 prepare::fsync),
    sync!("fsyncSync" 1 prepare::fsync),
    later!("ftruncate" 1 prepare::ftruncate),
    sync!("ftruncateSync" 1 prepare::ftruncate),
    later!("futimes" 4 prepare::futimes),
    sync!("futimesSync" 3 prepare::futimes),
    ("glob", 3, find::glob),
    ("globSync", 2, find::glob_sync),
    later!("lchown" 4 prepare::lchown),
    sync!("lchownSync" 3 prepare::lchown),
];

/// The others, after `lchmod`, which only macOS has.
const MORE_FUNCTIONS: &[(&str, u32, js::Code)] = &[
    later!("link" 3 prepare::link),
    sync!("linkSync" 2 prepare::link),
    later!("lstat" 1 prepare::lstat),
    ("lstatSync", 1, |call| {
        prepare::stat_now(call.arguments, false)
    }),
    later!("lutimes" 4 prepare::lutimes),
    sync!("lutimesSync" 3 prepare::lutimes),
    later!("mkdir" 3 prepare::mkdir),
    sync!("mkdirSync" 2 prepare::mkdir),
    later!("mkdtemp" 3 prepare::mkdtemp),
    sync!("mkdtempSync" 2 prepare::mkdtemp),
    later!("open" 4 prepare::open),
    sync!("openSync" 3 prepare::open),
    ("openAsBlob", 1, |call| {
        let open = optional::required_part(&"fs/blob".into(), "`fs.openAsBlob`")?;
        js::call(&open, &Value::Undefined, call.arguments)
    }),
    later!("readdir" 3 prepare::readdir),
    sync!("readdirSync" 2 prepare::readdir),
    ("read", 6, read),
    ("readSync", 5, |call| {
        let (view, place) = split(call, 1);
        match prepare::read_into(descriptor(call.borrowed(0), "fd")?, view, place)? {
            Some(operation) => operation.now(),
            None => Ok(0.into()),
        }
    }),
    ("readv", 4, |call| vectors(call, prepare::read_vectors)),
    ("readvSync", 3, |call| {
        vectors_now(call, prepare::read_vectors)
    }),
    later!("readFile" 3 prepare::read_file),
    sync!("readFileSync" 2 prepare::read_file),
    later!("readlink" 3 prepare::readlink),
    sync!("readlinkSync" 2 prepare::readlink),
    later!("realpath" 3 prepare::realpath),
    sync!("realpathSync" 2 prepare::realpath),
    later!("rename" 3 prepare::rename),
    sync!("renameSync" 2 prepare::rename),
    later!("rm" 3 prepare::rm),
    sync!("rmSync" 2 prepare::rm),
    later!("rmdir" 3 prepare::rmdir),
    sync!("rmdirSync" 2 prepare::rmdir),
    later!("stat" 1 prepare::stat),
    later!("statfs" 1 prepare::statfs),
    ("statSync", 1, |call| {
        prepare::stat_now(call.arguments, true)
    }),
    sync!("statfsSync" 1 prepare::statfs),
    later!("symlink" 4 prepare::symlink),
    sync!("symlinkSync" 3 prepare::symlink),
    later!("truncate" 3 prepare::truncate),
    sync!("truncateSync" 2 prepare::truncate),
    part!("unwatchFile" 2 "watch"),
    later!("unlink" 2 prepare::unlink),
    sync!("unlinkSync" 1 prepare::unlink),
    later!("utimes" 4 prepare::utimes),
    sync!("utimesSync" 3 prepare::utimes),
    part!("watch" 3 "watch"),
    part!("watchFile" 3 "watch"),
    later!("writeFile" 4 prepare::write_file),
    sync!("writeFileSync" 3 prepare::write_file),
    ("write", 6, write),
    ("writeSync", 5, |call| {
        let (data, place) = split(call, 1);
        prepare::write_from(descriptor(call.borrowed(0), "fd")?, data, place)?.now()
    }),
    ("writev", 4, |call| vectors(call, prepare::write_vectors)),
    ("writevSync", 3, |call| {
        vectors_now(call, prepare::write_vectors)
    }),
];

/// An argument and those after it.
fn split<'c>(call: &'c Call<'_>, index: usize) -> (&'c Value, &'c [Value]) {
    let rest = call.arguments.get(index + 1..).unwrap_or_default();
    (at(call.arguments, index), rest)
}

fn close(call: &Call<'_>) -> Completion {
    let operation = prepare::close(call.arguments)?;
    let callback = call.argument(1);
    if !callback.is_undefined() {
        check_function(&callback, "cb")?;
        return operation.call_back(&callback);
    }
    operation.for_function(|result| result)
}

fn cp(call: &Call<'_>) -> Completion {
    let (callback, given) = match call.arguments {
        [given @ .., callback] if !given.is_empty() => (callback.clone(), given),
        _ => (Value::Undefined, &[][..]),
    };
    check_function(&callback, "cb")?;
    // It gets a result, though there is none.
    copy::cp(given)?.for_function(move |result| match result {
        Ok(_) => self::call(&callback, &[Value::Null, Value::Undefined]),
        Err(error) => self::call(&callback, &[error.into_value()]),
    })
}

fn does_exist(given: &[Value]) -> bool {
    let path = FilePath::check(at(given, 0), "path");
    path.is_ok_and(|path| system::access(&path.own, 0).is_ok())
}

fn exists(call: &Call<'_>) -> Completion {
    let callback = call.argument(1);
    check_function(&callback, "cb")?;
    let Ok(path) = FilePath::check(call.borrowed(0), "path") else {
        return self::call(&callback, &[false.into()]);
    };
    prepare::access(&[path.value])?
        .for_function(move |result| self::call(&callback, &[result.is_ok().into()]))
}

/// Calls back with a count, and with what was read or written.
fn count(operation: Option<Operation>, callback: &Value, data: Value) -> Completion {
    let callback = callback.clone();
    let done = move |result: Completion| {
        let (error, count) = match result {
            Ok(count) => (Value::Null, count),
            Err(error) => (error.into_value(), 0.into()),
        };
        call(&callback, &[error, count, data])
    };
    if let Some(operation) = operation {
        return operation.for_function(done);
    }
    js::next_tick(move || done(Ok(0.into())));
    Ok(Value::Undefined)
}

fn read(call: &Call<'_>) -> Completion {
    let own = descriptor(call.borrowed(0), "fd")?;
    let (callback, given) = match call.arguments {
        [_, given @ .., callback] => (callback, given),
        _ => (at(&[], 0), &[][..]),
    };
    if given.len() > 1 {
        check_view(&given[0])?;
    }
    let (view, place) = prepare::split_reading(given)?;
    check_view(&view)?;
    check_function(callback, "cb")?;
    count(prepare::read_into(own, &view, &place)?, callback, view)
}

fn write(call: &Call<'_>) -> Completion {
    let own = descriptor(call.borrowed(0), "fd")?;
    let (data, rest) = split(call, 1);
    let Some(index) = rest.iter().position(common::is_function) else {
        return check_function(rest.last().unwrap_or(&Value::Undefined), "cb")
            .map(|()| Value::Undefined);
    };
    let operation = prepare::write_from(own, data, &rest[..index])?;
    count(Some(operation), &rest[index], data.clone())
}

type Vectors = fn(i32, &[Value]) -> Completion<Operation>;

fn vectors(call: &Call<'_>, prepare: Vectors) -> Completion {
    let own = descriptor(call.borrowed(0), "fd")?;
    views(call.borrowed(1))?;
    let callback = match call.borrowed(3) {
        Value::Undefined => call.borrowed(2),
        callback => callback,
    };
    check_function(callback, "cb")?;
    let operation = prepare(own, &call.arguments[1..])?;
    count(Some(operation), callback, call.argument(1))
}

fn vectors_now(call: &Call<'_>, prepare: Vectors) -> Completion {
    let own = descriptor(call.borrowed(0), "fd")?;
    prepare(own, &call.arguments[1..])?.now()
}

/// `ReadStream` or `WriteStream`, which programs may replace.
fn new_stream(call: &Call<'_>, name: &'static str, api: &str) -> Completion {
    let class = common::get(&make().into(), name)?;
    if class.is_undefined() {
        optional::required_part(&"streams".into(), api)?;
    }
    js::evaluate_new(&class, &[call.argument(0), call.argument(1)], name)
}

/// Defines a class of the streams, for programs that have those.
macro_rules! stream_class {
    ($own:ident $name:literal $class:literal) => {
        $own.define_accessor(
            $name,
            |_| match optional::part(&"streams".into()) {
                Value::Undefined => Ok(Value::Undefined),
                streams => common::get(&streams, $class),
            },
            Some(|call| {
                if let Value::Object(own) = call.this {
                    own.define_value($name, call.argument(0), Attributes::ALL);
                }
                Ok(Value::Undefined)
            }),
            Attributes::ALL,
        );
    };
}

fn make() -> Object {
    crate::exports!({
        let own = Object::new();
        own.define_functions(FUNCTIONS);
        own.define_value("lchmod", Value::Undefined, Attributes::ALL);
        own.define_value("lchmodSync", Value::Undefined, Attributes::ALL);
        own.define_functions(MORE_FUNCTIONS);
        let [stats, dirent] = stats::constructors();
        own.define_value("Dirent", dirent, Attributes::ALL);
        own.define_value("Stats", stats, Attributes::ALL);
        stream_class!(own "ReadStream" "ReadStream");
        stream_class!(own "WriteStream" "WriteStream");
        stream_class!(own "FileReadStream" "ReadStream");
        stream_class!(own "FileWriteStream" "WriteStream");
        let seconds = js::native_method("toUnixTimestamp", 1, |call| {
            Ok(seconds(call.borrowed(0), "time")?.into())
        });
        own.define_value("_toUnixTimestamp", seconds, Attributes::ALL);
        own.define_value("Dir", directory::constructor(), Attributes::ALL);
        own.define_functions(&[
            later!("opendir" 3 prepare::opendir),
            sync!("opendirSync" 2 prepare::opendir),
        ]);
        let constants = stats::constants();
        for name in ["F_OK", "R_OK", "W_OK", "X_OK"] {
            let value = common::get(&(&constants).into(), name).unwrap_or_default();
            own.define_value(name, value, Attributes::ENUMERABLE);
        }
        own.define_value("constants", constants, Attributes::ENUMERABLE);
        own.define_accessor(
            "promises",
            |_| Ok(optional::part(&"promises".into())),
            None,
            Attributes::ALL,
        );
        extend(&own);
        own
    })
}

/// Gives some functions properties: `realpath.native`, and how to make promises of others.
fn extend(own: &Object) {
    let function = |name: &str| {
        let found = common::get(&own.into(), name).unwrap_or_default();
        found.as_object().cloned().expect("it was just defined")
    };
    let native = [
        (
            "realpath",
            3,
            (|call| calling_back(call, prepare::native_realpath)) as js::Code,
        ),
        ("realpathSync", 2, |call| {
            waiting(call, prepare::native_realpath)
        }),
    ];
    for (name, length, code) in native {
        let own = js::native_method("native", length, code);
        function(name).define_value("native", own, Attributes::ALL);
    }
    for (name, names) in [
        ("read", ["bytesRead", "buffer"]),
        ("readv", ["bytesRead", "buffers"]),
        ("write", ["bytesWritten", "buffer"]),
        ("writev", ["bytesWritten", "buffer"]),
    ] {
        let names = js::create_array_from_list(names.map(Into::into));
        let key = util::promises::names_key();
        function(name).define_value(key, names, Attributes::NONE);
    }
    let promised = js::native_method("value", 1, |call| {
        let own = js::Deferred::new();
        own.resolve(does_exist(call.arguments).into());
        Ok(own.promise())
    });
    let key = js::shared_symbol("nodejs.util.promisify.custom");
    function("exists").define_value(key, promised, Attributes::NONE);
}

/// `node:fs`.
pub fn exports(_: &Call<'_>) -> Completion {
    Ok(make().into())
}

/// `internal/fs/operations`: checks for the modules that are JavaScript.
pub fn operations(_: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        let own = Object::new();
        own.define_functions(&[
            ("checkDescriptor", 1, |call| {
                descriptor(call.borrowed(0), "fd")?;
                Ok(call.argument(0))
            }),
            ("checkOptions", 1, arguments::checked_options),
            ("checkPath", 1, |call| {
                Ok(FilePath::check(call.borrowed(0), "path")?.value)
            }),
        ]);
        own
    });
    Ok(exports.into())
}

/// The path that one is for the system.
#[cfg(all(feature = "watch", any(target_os = "linux", target_os = "android")))]
pub(crate) fn path_of(value: &Value) -> std::path::PathBuf {
    FilePath::check(value, "path")
        .map(|path| path.own)
        .unwrap_or_default()
}

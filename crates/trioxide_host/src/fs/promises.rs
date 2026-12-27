//! `node:fs/promises`.

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Object, Value};

use super::{
    copy, find, handle,
    operation::{Prepare, promising},
    prepare, stats,
};
use crate::optional;

/// The function that returns a promise of what `prepare` does.
macro_rules! promise {
    ($name:literal $length:literal $prepare:expr) => {
        ($name, $length, |call: &Call<'_>| promising(call, $prepare))
    };
}

const FUNCTIONS: &[(&str, u32, js::Code)] = &[
    promise!("access" 1 prepare::access),
    promise!("copyFile" 3 prepare::copy_file),
    promise!("cp" 3 copy::cp),
    ("glob", 2, find::glob_generator),
    promise!("open" 3 open),
    promise!("opendir" 3 prepare::opendir),
    promise!("rename" 2 prepare::rename),
    promise!("truncate" 1 prepare::truncate),
    promise!("rm" 2 prepare::rm),
    promise!("rmdir" 2 prepare::rmdir),
    promise!("mkdir" 2 prepare::mkdir),
    promise!("readdir" 2 prepare::readdir_last_first),
    promise!("readlink" 2 prepare::readlink),
    promise!("symlink" 3 prepare::symlink),
    promise!("lstat" 1 prepare::lstat),
    promise!("stat" 1 prepare::stat),
    promise!("statfs" 1 prepare::statfs),
    promise!("link" 2 prepare::link),
    promise!("unlink" 1 prepare::unlink),
    promise!("chmod" 2 prepare::chmod),
    promise!("lchmod" 2 lchmod),
    promise!("lchown" 3 prepare::lchown),
    promise!("chown" 3 prepare::chown),
    promise!("utimes" 3 prepare::utimes),
    promise!("lutimes" 3 prepare::lutimes),
    promise!("realpath" 2 prepare::native_realpath),
    promise!("mkdtemp" 2 prepare::mkdtemp),
    ("writeFile", 3, |call| {
        writing(call, |given| prepare::write_file_or_iterator(given, "w"))
    }),
    ("appendFile", 3, |call| {
        writing(call, |given| prepare::write_file_or_iterator(given, "a"))
    }),
    ("readFile", 2, |call| match call.arguments {
        [own, given @ ..] if handle::is_handle(own) => handle::read_whole(own, given),
        _ => promising(call, prepare::read_file),
    }),
    ("watch", 1, watch),
];

fn open(given: &[Value]) -> Completion<super::operation::Operation> {
    Ok(prepare::open(given)?.map(|descriptor| handle::create(&descriptor)))
}

fn lchmod(_: &[Value]) -> Completion<super::operation::Operation> {
    Err(js::coded_error(
        ErrorKind::Error,
        "ERR_METHOD_NOT_IMPLEMENTED",
        "The lchmod() method is not implemented",
    ))
}

fn writing(call: &Call<'_>, prepare: Prepare) -> Completion {
    match call.arguments {
        [own, given @ ..] if handle::is_handle(own) => handle::write_whole(own, given),
        _ => promising(call, prepare),
    }
}

/// An async generator, which is a part of its own.
fn watch(call: &Call<'_>) -> Completion {
    match optional::required_part(&"watch/promises".into(), "`watch`") {
        Ok(watch) => js::call(&watch, &Value::Undefined, call.arguments),
        Err(error) => js::async_generator(|_| async move { Err(error.into()) }),
    }
}

/// `node:fs/promises`, given the class that `FileHandle` extends.
pub fn exports(call: &Call<'_>) -> Completion {
    let exports = crate::exports!({
        handle::define(call.borrowed(0))?;
        let own = Object::new();
        own.define_functions(FUNCTIONS);
        own.define_value("constants", stats::constants(), Attributes::ALL);
        optional::provide_part("promises".into(), (&own).into());
        own
    });
    Ok(exports.into())
}

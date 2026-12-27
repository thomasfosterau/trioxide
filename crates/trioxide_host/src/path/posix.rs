//! The paths of all systems but Windows.

use trioxide_ecma::{Attributes, Call, Completion, JsString, Object, Value};

use super::{
    Bytes, add_normal, all, basename, bytes::decode, extname, find_base, format, is_slash,
    matches_glob, only, parse_after, working_directory,
};
use crate::errors::check_string;

pub(super) fn functions() -> Object {
    let own = Object::new();
    own.define_functions(&[
        ("resolve", 0, resolve),
        ("normalize", 1, normalize),
        ("isAbsolute", 1, is_absolute),
        ("join", 0, join),
        ("relative", 2, relative),
        ("toNamespacedPath", 1, |call| Ok(call.argument(0))),
        ("dirname", 1, dirname),
        ("basename", 2, |call| basename(call, |_| 0, is_slash)),
        ("extname", 1, |call| extname(call, |_| 0, is_slash)),
        ("format", 1, |call| format(call, "/")),
        ("parse", 1, |call| {
            let path = only(call)?;
            Ok(parse_after(&path, path.starts_with(b"/").into(), is_slash))
        }),
        ("matchesGlob", 2, |call| matches_glob(call, false)),
    ]);
    own.define_value("sep", "/", Attributes::ALL);
    own.define_value("delimiter", ":", Attributes::ALL);
    own
}

/// The absolute path of several.
pub(super) fn resolved(paths: &[Value]) -> Completion<Vec<u8>> {
    let mut parts = Vec::with_capacity(paths.len() + 1);
    let mut is_absolute = false;
    for (index, path) in paths.iter().enumerate().rev() {
        let path = match path {
            Value::String(path) => path,
            _ => check_string(path, &format!("paths[{index}]"))?,
        };
        if path.is_empty() {
            continue;
        }
        let path = Bytes::of(path);
        is_absolute = path.starts_with(b"/");
        parts.push(path);
        if is_absolute {
            break;
        }
    }
    let directory;
    if !is_absolute {
        directory = working_directory()?;
        let path = Bytes::of(&directory);
        is_absolute = path.starts_with(b"/");
        parts.push(path);
    }
    let length = parts.iter().map(|part| part.len() + 1).sum();
    let mut joined = Vec::with_capacity(length);
    for part in parts.iter().rev() {
        joined.extend_from_slice(part);
        joined.push(b'/');
    }
    let mut out = Vec::with_capacity(length);
    if is_absolute {
        out.push(b'/');
    }
    add_normal(&mut out, &joined, !is_absolute, b'/', is_slash);
    if out.is_empty() {
        out.push(b'.');
    }
    Ok(out)
}

fn resolve(call: &Call<'_>) -> Completion {
    Ok(decode(&resolved(call.arguments)?).into())
}

fn normal(path: &[u8]) -> Vec<u8> {
    let is_absolute = path.starts_with(b"/");
    let mut out = Vec::with_capacity(path.len() + 1);
    if is_absolute {
        out.push(b'/');
    }
    add_normal(&mut out, path, !is_absolute, b'/', is_slash);
    if out == b"/" {
        return out;
    }
    if out.is_empty() {
        out.push(b'.');
    }
    if path.ends_with(b"/") {
        out.push(b'/');
    }
    out
}

fn normalize(call: &Call<'_>) -> Completion {
    let path = only(call)?;
    Ok(path.or_own(&normal(&path)).into())
}

fn is_absolute(call: &Call<'_>) -> Completion {
    Ok(only(call)?.starts_with(b"/").into())
}

fn join(call: &Call<'_>) -> Completion {
    Ok(joined(&all(call)?).into())
}

/// The normal path of several one after the other.
pub(super) fn joined(paths: &[Bytes<'_>]) -> JsString {
    let mut joined = Vec::new();
    for path in paths.iter().filter(|path| !path.is_empty()) {
        if !joined.is_empty() {
            joined.push(b'/');
        }
        joined.extend_from_slice(path);
    }
    decode(&normal(&joined))
}

fn relative(call: &Call<'_>) -> Completion {
    path_between(call.borrowed(0), call.borrowed(1))
}

/// `relative(from, to)`.
pub(super) fn path_between(from: &Value, to: &Value) -> Completion {
    if check_string(from, "from")? == check_string(to, "to")? {
        return Ok(JsString::empty().into());
    }
    let own = resolved(std::slice::from_ref(from))?;
    let target = resolved(std::slice::from_ref(to))?;
    let parts = |path| <[u8]>::split(path, |byte| *byte == b'/').filter(|part| !part.is_empty());
    let (mut own, mut target) = (parts(&own).peekable(), parts(&target).peekable());
    while own.peek().is_some() && own.peek() == target.peek() {
        own.next();
        target.next();
    }
    let parts: Vec<&[u8]> = own.map(|_| b"..".as_slice()).chain(target).collect();
    Ok(decode(&parts.join(&b'/')).into())
}

fn dirname(call: &Call<'_>) -> Completion {
    let path = only(call)?;
    if path.is_empty() {
        return Ok(".".into());
    }
    let is_absolute = path.starts_with(b"/");
    Ok(match find_base(&path, 1, is_slash) {
        (_, None) | (1, _) if is_absolute => "/".into(),
        (_, None) | (1, _) => ".".into(),
        (2, _) if is_absolute => "//".into(),
        (from, _) => path.part(0..from - 1).into(),
    })
}

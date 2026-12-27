//! `node:path`: both kinds of paths, and those of the system as the module itself.

mod posix;
mod win32;

use crate::bytes::{self, Bytes};
use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object, Value};

use crate::{
    errors::{check_object, check_string},
    glob,
};

#[inline]
fn is_slash(byte: u8) -> bool {
    byte == b'/'
}

#[inline]
fn is_any_slash(byte: u8) -> bool {
    matches!(byte, b'/' | b'\\')
}

type IsSeparator = fn(u8) -> bool;

/// Adds a path to `out` without `.`, `..` and repeated separators, and without any at its start and
/// end.
fn add_normal(
    out: &mut Vec<u8>,
    path: &[u8],
    is_relative: bool,
    separator: u8,
    is_separator: IsSeparator,
) {
    let start = out.len();
    for part in path.split(|&byte| is_separator(byte)) {
        if part.is_empty() || part == b"." {
            continue;
        }
        let own = &out[start..];
        if part == b".." {
            let last = own.iter().rposition(|&byte| byte == separator);
            let last = last.map_or(0, |at| at + 1);
            if !own.is_empty() && &own[last..] != b".." {
                out.truncate(start + last.saturating_sub(1));
                continue;
            }
            if !is_relative {
                continue;
            }
        }
        if !own.is_empty() {
            out.push(separator);
        }
        out.extend_from_slice(part);
    }
}

/// Where the last part of a path that begins at `start` is. It has no end if there is none.
fn find_base(path: &[u8], start: usize, is_separator: IsSeparator) -> (usize, Option<usize>) {
    let own = path.get(start..).unwrap_or(&[]);
    let Some(last) = own.iter().rposition(|&byte| !is_separator(byte)) else {
        return (start, None);
    };
    let before = own[..last].iter().rposition(|&byte| is_separator(byte));
    let from = before.map_or(start, |at| start + at + 1);
    (from, Some(start + last + 1))
}

/// Where the extension of a path's last part begins, or its end.
fn find_extension(base: &[u8]) -> usize {
    match base.iter().rposition(|&byte| byte == b'.') {
        None | Some(0) => base.len(),
        Some(_) if base == b".." => base.len(),
        Some(dot) => dot,
    }
}

fn base_of(
    path: &Bytes<'_>,
    suffix: Option<&Bytes<'_>>,
    start: usize,
    is_separator: IsSeparator,
) -> JsString {
    let (from, end) = find_base(path, start, is_separator);
    let suffix = suffix.filter(|it| !it.is_empty() && it.text().len() <= path.text().len());
    let Some(suffix) = suffix else {
        return path.part(from..end.unwrap_or(from));
    };
    if **suffix == **path {
        return JsString::empty();
    }
    // Node doesn't cut off what is after a path that is the end of the suffix.
    let Some(end) = end else {
        return path.part(from..path.len());
    };
    let base = &path[from..end];
    if base.len() < suffix.len() && suffix.ends_with(base) {
        return path.part(from..path.len());
    }
    if base.len() > suffix.len() && base.ends_with(suffix) {
        return path.part(from..end - suffix.len());
    }
    path.part(from..end)
}

/// The argument of a function that takes one path.
fn only<'c>(call: &'c Call<'_>) -> Completion<Bytes<'c>> {
    Ok(Bytes::of(check_string(call.borrowed(0), "path")?))
}

/// The arguments, all of which are paths.
fn all<'c>(call: &'c Call<'_>) -> Completion<Vec<Bytes<'c>>> {
    let paths = call.arguments.iter();
    paths
        .map(|path| Ok(Bytes::of(check_string(path, "path")?)))
        .collect()
}

fn basename(call: &Call<'_>, start: fn(&[u8]) -> usize, is_separator: IsSeparator) -> Completion {
    let suffix = match call.borrowed(1) {
        Value::Undefined => None,
        suffix => Some(Bytes::of(check_string(suffix, "suffix")?)),
    };
    let path = only(call)?;
    Ok(base_of(&path, suffix.as_ref(), start(&path), is_separator).into())
}

fn extname(call: &Call<'_>, start: fn(&[u8]) -> usize, is_separator: IsSeparator) -> Completion {
    let path = only(call)?;
    let (from, Some(end)) = find_base(&path, start(&path), is_separator) else {
        return Ok(JsString::empty().into());
    };
    let extension = from + find_extension(&path[from..end]);
    Ok(path.part(extension..end).into())
}

/// `parse(path)`, of a path whose first `root` bytes are its root.
fn parse_after(path: &Bytes<'_>, root: usize, is_separator: IsSeparator) -> Value {
    let (from, end) = find_base(path, root, is_separator);
    let end = end.unwrap_or(from);
    let base = &path[from..end];
    // As in Node, which counts from the root here.
    let is_odd = base == b".." && from == 1 && &path[..root] == b"/" && !is_separator(b'\\');
    let dot = from + if is_odd { 1 } else { find_extension(base) };
    let directory = if end > from && from > root {
        from - 1
    } else {
        root
    };
    let parts = Object::new();
    let add = |key, range| parts.literal_property(key, path.part(range).into());
    add(js::key!("root"), 0..root);
    add(js::key!("dir"), 0..directory);
    add(js::key!("base"), from..end);
    add(js::key!("ext"), dot..end);
    add(js::key!("name"), from..dot);
    parts.into()
}

/// `format(path)`.
fn format(call: &Call<'_>, separator: &str) -> Completion {
    let path = call.borrowed(0);
    check_object(path, "pathObject")?;
    let shown = |value: &Value| Ok(js::to_string(value)?.to_units());
    let mut directory = js::get_v_at(path, js::site!("dir"))?;
    if !js::to_boolean(&directory) {
        directory = js::get_v_at(path, js::site!("root"))?;
    }
    let mut base = js::get_v_at(path, js::site!("base"))?;
    if !js::to_boolean(&base) {
        let name = js::get_v_at(path, js::site!("name"))?;
        let mut text = if js::to_boolean(&name) {
            shown(&name)?
        } else {
            Vec::new()
        };
        let extension = js::get_v_at(path, js::site!("ext"))?;
        if js::to_boolean(&extension) {
            if !js::is_text(&js::get_element_at(&extension, 0)?, ".") {
                text.push(b'.'.into());
            }
            text.extend(shown(&extension)?);
        }
        base = JsString::from_utf16(&text).into();
    }
    if !js::to_boolean(&directory) {
        return Ok(base);
    }
    let mut text = shown(&directory)?;
    if !js::is_strictly_equal(&directory, &js::get_v_at(path, js::site!("root"))?) {
        text.extend(separator.encode_utf16());
    }
    text.extend(shown(&base)?);
    Ok(JsString::from_utf16(&text).into())
}

/// `matchesGlob(path, pattern)`.
fn matches_glob(call: &Call<'_>, is_windows: bool) -> Completion {
    let path = check_string(call.borrowed(0), "path")?.to_string();
    let pattern = check_string(call.borrowed(1), "pattern")?.to_string();
    let path = if is_windows {
        path.replace('\\', "/")
    } else {
        path
    };
    Ok(glob::parse(&pattern, is_windows)?.matches(&path).into())
}

/// `resolve(...paths)`.
pub(crate) fn resolved(paths: &[Value]) -> Completion<JsString> {
    let own = if cfg!(windows) {
        win32::resolved(paths)
    } else {
        posix::resolved(paths)
    };
    Ok(bytes::decode(&own?))
}

/// `join(...paths)`.
pub(crate) fn joined(paths: &[JsString]) -> JsString {
    let paths: Vec<Bytes<'_>> = paths.iter().map(Bytes::of).collect();
    if cfg!(windows) {
        win32::joined(&paths)
    } else {
        posix::joined(&paths)
    }
}

/// `dirname(path)` and `basename(path)` of an absolute path.
pub(crate) fn split(path: &JsString) -> (String, String) {
    let path = path.to_string();
    let own = std::path::Path::new(&path);
    let text = |part: &std::ffi::OsStr| part.to_string_lossy().into_owned();
    (
        own.parent().map_or(path.clone(), |it| text(it.as_os_str())),
        own.file_name().map(text).unwrap_or_default(),
    )
}

/// `path.relative(from, to)`.
#[cfg(any(feature = "cluster", feature = "test_runner"))]
pub(crate) fn relative(from: &Value, to: &Value) -> Completion<JsString> {
    let path = if cfg!(windows) {
        win32::path_between(from, to)
    } else {
        posix::path_between(from, to)
    };
    js::to_string(&path?)
}

/// `process.cwd()`, which programs may have replaced.
fn working_directory() -> Completion<JsString> {
    let process = js::host_global_at(js::site!("process"))?;
    let directory = js::Method::member(&process, js::site!("cwd"))?.call(&[], "process.cwd")?;
    js::to_string(&directory)
}

/// Both kinds of paths, which have each other.
fn kinds() -> Completion<[Object; 2]> {
    let kinds = [
        crate::exports!(posix::functions()),
        crate::exports!(win32::functions()),
    ];
    let [posix, win32] = &kinds;
    if posix.has_property(&js::key!("win32"))? {
        return Ok(kinds);
    }
    for own in &kinds {
        own.define_value("win32", win32, Attributes::ALL);
        own.define_value("posix", posix, Attributes::ALL);
        let long = js::get_v(&own.into(), &js::key!("toNamespacedPath"))?;
        own.define_value("_makeLong", long, Attributes::ALL);
    }
    Ok(kinds)
}

/// `node:path`: the paths of the system.
pub fn exports(call: &Call<'_>) -> Completion {
    if cfg!(windows) {
        win32(call)
    } else {
        posix(call)
    }
}

/// `node:path/posix`.
pub fn posix(_: &Call<'_>) -> Completion {
    let [posix, _] = kinds()?;
    Ok(posix.into())
}

/// `node:path/win32`.
pub fn win32(_: &Call<'_>) -> Completion {
    let [_, win32] = kinds()?;
    Ok(win32.into())
}

//! The paths of Windows.

use std::ops::Range;

use trioxide_ecma::{self as js, Attributes, Call, Completion, JsString, Object, Value};

use super::{
    Bytes, add_normal, all, basename, bytes::decode, extname, find_base, format, is_any_slash,
    matches_glob, only, parse_after, working_directory,
};
use crate::errors::check_string;

pub(super) fn functions() -> Object {
    let own = Object::new();
    own.define_functions(&[
        ("resolve", 0, |call| {
            Ok(decode(&resolved(call.arguments)?).into())
        }),
        ("normalize", 1, |call| {
            let path = only(call)?;
            Ok(path.or_own(&normal(&path)).into())
        }),
        ("isAbsolute", 1, |call| {
            let path = only(call)?;
            let start = if has_drive(&path) { 2 } else { 0 };
            Ok(is_slash_at(&path, start).into())
        }),
        ("join", 0, join),
        ("relative", 2, relative),
        ("toNamespacedPath", 1, to_namespaced_path),
        ("dirname", 1, dirname),
        ("basename", 2, |call| {
            basename(call, after_drive, is_any_slash)
        }),
        ("extname", 1, |call| {
            extname(call, after_drive, is_any_slash)
        }),
        ("format", 1, |call| format(call, "\\")),
        ("parse", 1, |call| {
            let path = only(call)?;
            Ok(parse_after(&path, root_length(&path), is_any_slash))
        }),
        ("matchesGlob", 2, |call| matches_glob(call, true)),
    ]);
    own.define_value("sep", "\\", Attributes::ALL);
    own.define_value("delimiter", ";", Attributes::ALL);
    own
}

fn is_slash_at(path: &[u8], index: usize) -> bool {
    path.get(index).copied().is_some_and(is_any_slash)
}

/// Whether a path begins as `c:`.
fn has_drive(path: &[u8]) -> bool {
    matches!(path, [letter, b':', ..] if letter.is_ascii_alphabetic())
}

fn after_drive(path: &[u8]) -> usize {
    if has_drive(path) { 2 } else { 0 }
}

/// The server and the name in a path that begins as `\\server\share`, or as one to a device does:
/// `\\.\pipe`.
fn share(path: &[u8]) -> Option<(Range<usize>, Range<usize>)> {
    if !is_slash_at(path, 0) || !is_slash_at(path, 1) {
        return None;
    }
    let next = |from: usize, is_slash: bool| {
        let rest = path[from..].iter();
        from + rest.take_while(|it| is_any_slash(**it) == is_slash).count()
    };
    let server = 2..next(2, false);
    let start = next(server.end, true);
    let name = start..next(start, false);
    let is_share = !server.is_empty() && start > server.end && !name.is_empty();
    is_share.then_some((server, name))
}

/// Whether this is the name of a device, as `CON` is.
fn is_reserved(name: &[u8]) -> bool {
    match name.to_ascii_uppercase().as_slice() {
        b"CON" | b"PRN" | b"AUX" | b"NUL" => true,
        [b'C', b'O', b'M', rest @ ..] | [b'L', b'P', b'T', rest @ ..] => {
            // Also for `¹`, `²` and `³`.
            matches!(rest, [b'1'..=b'9'] | [0xc2, 0xb9 | 0xb2 | 0xb3])
        }
        _ => false,
    }
}

/// The same of what is before the colon. Without one that is all but the last character, in Node
/// too.
fn is_reserved_before(path: &[u8], colon: Option<usize>) -> bool {
    let end = colon.unwrap_or_else(|| {
        let last = path.iter().rposition(|byte| byte & 0xc0 != 0x80);
        last.unwrap_or(0)
    });
    is_reserved(&path[..end])
}

fn find_colon(path: &[u8]) -> Option<usize> {
    path.iter().position(|&byte| byte == b':')
}

/// The length of the root of a path, with the separator after it.
fn root_length(path: &[u8]) -> usize {
    if has_drive(path) {
        return if is_slash_at(path, 2) { 3 } else { 2 };
    }
    if !is_slash_at(path, 0) {
        return 0;
    }
    let length = share(path).map_or(0, |(_, name)| name.end);
    path.len().min(length + 1)
}

/// The device of a path, how much of the path is its root, and whether the path is absolute.
fn split_device(path: &[u8]) -> (Vec<u8>, usize, bool) {
    if has_drive(path) {
        let is_absolute = is_slash_at(path, 2);
        return (
            path[..2].to_vec(),
            if is_absolute { 3 } else { 2 },
            is_absolute,
        );
    }
    if !is_slash_at(path, 0) {
        return (Vec::new(), 0, false);
    }
    if !is_slash_at(path, 1) {
        return (Vec::new(), 1, true);
    }
    let Some((server, name)) = share(path) else {
        return (Vec::new(), 0, true);
    };
    let (own, end) = (&path[server], name.end);
    if matches!(own, b"." | b"?") {
        return ([br"\\", own].concat(), 4, true);
    }
    ([br"\\", own, br"\", &path[name]].concat(), end, true)
}

/// A part of a path without its case.
fn lower(path: &[u8]) -> Vec<u8> {
    if path.is_ascii() {
        return path.to_ascii_lowercase();
    }
    decode(path).to_string().to_lowercase().into_bytes()
}

/// The current directory of a drive, which is in a variable of the environment.
fn directory_of(device: &[u8]) -> Completion<JsString> {
    let process = js::host_global_at(js::site!("process"))?;
    let environment = js::get_v_at(&process, js::site!("env"))?;
    let variable = decode(&[b"=", device].concat());
    let own = js::get_v(&environment, &(&variable).into())?;
    if !js::to_boolean(&own) {
        return working_directory();
    }
    js::to_string(&own)
}

/// The absolute path of several.
pub(super) fn resolved(paths: &[Value]) -> Completion<Vec<u8>> {
    let mut device = Vec::new();
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut is_absolute = false;
    let mut add = |path: &[u8], device: &mut Vec<u8>, is_absolute: &mut bool| {
        let (own, root, is_rooted) = split_device(path);
        if !own.is_empty() {
            if device.is_empty() {
                *device = own;
            } else if lower(&own) != lower(device) {
                return false;
            }
        }
        if !*is_absolute {
            parts.push(path.get(root..).unwrap_or(&[]).to_vec());
            *is_absolute = is_rooted;
        }
        *is_absolute && !device.is_empty()
    };
    let mut is_done = false;
    for (index, path) in paths.iter().enumerate().rev() {
        let path = check_string(path, &format!("paths[{index}]"))?;
        if !path.is_empty() && add(&Bytes::of(path), &mut device, &mut is_absolute) {
            is_done = true;
            break;
        }
    }
    if !is_done && device.is_empty() {
        let directory = working_directory()?;
        let path = Bytes::of(&directory);
        let is_only = match paths {
            [] => true,
            [Value::String(path)] => path.is_empty() || path.as_ascii() == Some("."),
            _ => false,
        };
        if is_only && is_slash_at(&path, 0) {
            let own = path.iter().map(|&it| if it == b'/' { b'\\' } else { it });
            return Ok(own.collect());
        }
        add(&path, &mut device, &mut is_absolute);
    } else if !is_done {
        let directory = directory_of(&device)?;
        let path = Bytes::of(&directory);
        let own = &path[..path.len().min(2)];
        if lower(own) != lower(&device) && path.get(2) == Some(&b'\\') {
            let root = [&device, br"\".as_slice()].concat();
            add(&root, &mut device, &mut is_absolute);
        } else {
            add(&path, &mut device, &mut is_absolute);
        }
    }
    let mut tail = Vec::new();
    for part in parts.iter().rev() {
        tail.extend_from_slice(part);
        tail.push(b'\\');
    }
    let mut out = device;
    if is_absolute {
        out.push(b'\\');
    }
    add_normal(&mut out, &tail, !is_absolute, b'\\', is_any_slash);
    if out.is_empty() {
        out.push(b'.');
    }
    Ok(out)
}

fn normal(path: &[u8]) -> Vec<u8> {
    if let [only] = path {
        return vec![if *only == b'/' { b'\\' } else { *only }];
    }
    if path.is_empty() {
        return b".".to_vec();
    }
    let colon = find_colon(path);
    let (mut device, mut root, is_absolute) = split_device(path);
    if device == br"\\." || device == br"\\?" {
        let name = colon.and_then(|colon| path.get(4..=colon)).unwrap_or(&[]);
        if let [own @ .., _] = name
            && is_reserved(own)
        {
            device = [br"\\?\", name].concat();
            root = 4 + name.len();
        }
    } else if root == path.len() && root > 2 && device.starts_with(br"\\") {
        device.push(b'\\');
        return device;
    } else if device.is_empty()
        && !is_absolute
        && let Some(colon) = colon.filter(|&colon| colon > 0)
        && is_reserved(&path[..colon])
    {
        device = path[..=colon].to_vec();
        root = colon + 1;
    }
    let mut tail = Vec::with_capacity(path.len());
    let rest = path.get(root..).unwrap_or(&[]);
    add_normal(&mut tail, rest, !is_absolute, b'\\', is_any_slash);
    if tail.is_empty() && !is_absolute {
        tail.push(b'.');
    }
    if !tail.is_empty() && path.last().copied().is_some_and(is_any_slash) {
        tail.push(b'\\');
    }
    // What was in the middle of a path must not become a drive at its start.
    if !is_absolute && device.is_empty() && colon.is_some() {
        let ends_name = |(at, &byte): (usize, &u8)| {
            byte == b':' && (at + 1 == path.len() || is_slash_at(path, at + 1))
        };
        if has_drive(&tail) || path.iter().enumerate().any(ends_name) {
            return [br".\", tail.as_slice()].concat();
        }
    }
    if is_reserved_before(path, colon) {
        return [br".\", device.as_slice(), &tail].concat();
    }
    if is_absolute {
        device.push(b'\\');
    }
    device.extend(tail);
    device
}

fn join(call: &Call<'_>) -> Completion {
    Ok(joined(&all(call)?).into())
}

/// The normal path of several one after the other.
pub(super) fn joined(paths: &[Bytes<'_>]) -> JsString {
    let paths: Vec<_> = paths.iter().filter(|path| !path.is_empty()).collect();
    let Some(first) = paths.first() else {
        return ".".into();
    };
    // Only a first path that is `\\server` itself begins a share.
    let is_share = is_slash_at(first, 0)
        && is_slash_at(first, 1)
        && first.get(2).is_some_and(|it| !is_any_slash(*it));
    let mut joined = paths
        .iter()
        .map(|it| &***it)
        .collect::<Vec<_>>()
        .join(&b'\\');
    if !is_share {
        let slashes = joined.iter().take_while(|it| is_any_slash(**it)).count();
        if slashes >= 2 {
            joined.splice(..slashes, *br"\");
        }
    }
    let mut parts = joined.split(|&byte| byte == b'\\');
    if parts.any(|part| find_colon(part).is_some_and(|colon| is_reserved(&part[..colon]))) {
        for byte in &mut joined {
            if *byte == b'/' {
                *byte = b'\\';
            }
        }
        return decode(&joined);
    }
    decode(&normal(&joined))
}

/// The parts of a path between backslashes, without those around it.
fn parts_of(path: &[u8]) -> Vec<&[u8]> {
    let is_other = |byte: &u8| *byte != b'\\';
    let Some(start) = path.iter().position(is_other) else {
        return Vec::new();
    };
    let end = path.iter().rposition(is_other).map_or(start, |at| at + 1);
    path[start..end].split(|&byte| byte == b'\\').collect()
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
    if lower(&own) == lower(&target) {
        return Ok(JsString::empty().into());
    }
    let (own, targets) = (parts_of(&own), parts_of(&target));
    let both = own.iter().zip(&targets);
    let common = both.take_while(|(a, b)| lower(a) == lower(b)).count();
    if common == 0 && !own.is_empty() && !targets.is_empty() {
        return Ok(decode(&target).into());
    }
    let mut parts = vec![b"..".as_slice(); own.len() - common];
    parts.extend(&targets[common..]);
    Ok(decode(&parts.join(&b'\\')).into())
}

fn to_namespaced_path(call: &Call<'_>) -> Completion {
    let path = call.argument(0);
    if !matches!(&path, Value::String(text) if !text.is_empty()) {
        return Ok(path);
    }
    let resolved = resolved(std::slice::from_ref(&path))?;
    Ok(match resolved.as_slice() {
        [] | [_] | [_, _] => path,
        [b'\\', b'\\', third, ..] if !matches!(third, b'?' | b'.') => {
            decode(&[br"\\?\UNC\", &resolved[2..]].concat()).into()
        }
        [_, _, b'\\', ..] if has_drive(&resolved) => {
            decode(&[br"\\?\", resolved.as_slice()].concat()).into()
        }
        _ => decode(&resolved).into(),
    })
}

fn dirname(call: &Call<'_>) -> Completion {
    let path = only(call)?;
    let root = root_length(&path);
    Ok(match find_base(&path, root, is_any_slash) {
        (from, Some(_)) if from > root => path.part(0..from - 1).into(),
        _ if root == 0 => ".".into(),
        _ => path.part(0..root).into(),
    })
}

//! Which file of the program something requires.

use std::path::Path;

use trioxide_ecma::{self as js, Attributes, Call, Completion, ErrorKind, Throw, Value};

use super::{PROGRAM, has_file, is_known, parent_of, text_of};
use crate::{access::get, path};

/// `path.dirname(path)`.
pub(super) fn directory_of(path: &str) -> String {
    match Path::new(path).parent().map(Path::to_string_lossy) {
        Some(parent) if parent.is_empty() => ".".to_owned(),
        Some(parent) => parent.into_owned(),
        None if path.is_empty() => ".".to_owned(),
        None => path.to_owned(),
    }
}

/// `path.isAbsolute(path)`.
pub(crate) fn is_absolute(path: &str) -> bool {
    // Rust has no absolute paths where there are no files.
    path.starts_with('/') || Path::new(path).is_absolute()
}

/// `path.resolve(...paths)`.
pub(super) fn resolve_path(paths: &[&str]) -> Completion<String> {
    let paths: Vec<_> = paths.iter().map(|&path| Value::from(path)).collect();
    Ok(path::resolved(&paths)?.to_string())
}

fn paths_from(from: &str) -> Completion<Vec<String>> {
    let mut paths = Vec::new();
    let mut directory = resolve_path(&[from])?;
    loop {
        if !directory.ends_with("/node_modules") {
            let start = directory.trim_end_matches('/');
            paths.push(format!("{start}/node_modules"));
        }
        let parent = directory_of(&directory);
        if parent == directory {
            return Ok(paths);
        }
        directory = parent;
    }
}

/// `Module._nodeModulePaths(from)`.
pub(super) fn node_module_paths(from: &str) -> Completion {
    let paths = paths_from(from)?.into_iter().map(Value::from);
    Ok(js::create_array_from_list(paths.collect::<Vec<_>>()).into())
}

fn is_relative(request: &str) -> bool {
    matches!(request, "." | "..") || request.starts_with("./") || request.starts_with("../")
}

fn member(module: &Value, name: &'static str) -> Completion {
    if module.is_nullish() {
        return Ok(Value::Undefined);
    }
    crate::common::get(module, name)
}

/// `Module._resolveLookupPaths(request, parent)`.
pub(super) fn lookup_paths(request: &Value, parent: &Value) -> Completion {
    if is_known(request) {
        return Ok(Value::Null);
    }
    if is_relative(&text_of(request)?) {
        let filename = member(parent, "filename")?;
        let directory = if js::to_boolean(&filename) {
            directory_of(&text_of(&filename)?)
        } else {
            ".".to_owned()
        };
        return Ok(js::create_array_from_list([directory.into()]).into());
    }
    let paths = member(parent, "paths")?;
    Ok(if paths.is_nullish() {
        js::create_array_from_list([]).into()
    } else {
        paths
    })
}

const ENDINGS: [&str; 16] = [
    "",
    ".js",
    ".json",
    ".cjs",
    ".mjs",
    ".ts",
    ".cts",
    ".mts",
    ".tsx",
    ".jsx",
    "/index.js",
    "/index.json",
    "/index.cjs",
    "/index.ts",
    "/index.cts",
    "/index.tsx",
];

/// The file of the program that a path means, if there is one.
fn find_file(path: &str) -> Option<String> {
    let mut found = ENDINGS.iter().map(|ending| format!("{path}{ending}"));
    if let Some(found) = found.find(|path| has_file(path)) {
        return Some(found);
    }
    // What programs call `a.js` may have been `a.ts`.
    let start = path.strip_suffix("js")?;
    let is_script = [".", ".c", ".m"].iter().any(|dot| start.ends_with(dot));
    Some(format!("{start}ts")).filter(|typed| is_script && has_file(typed))
}

/// What a file requires by a constant specifier.
fn linked(filename: &str, request: &str) -> Completion<Option<String>> {
    let at = PROGRAM.with_borrow(|program| program.linked.get(filename).copied());
    at.map_or(Ok(None), |at| linked_at(at, request))
}

fn linked_at(at: usize, request: &str) -> Completion<Option<String>> {
    let (filename, wrapped, modules) = PROGRAM.with_borrow(|program| {
        let links = &program.links[at];
        let filename = links.filename.clone();
        (filename, links.wrapped.clone(), links.modules.clone())
    });
    let get_file = crate::common::own(&wrapped, request)?;
    if !get_file.is_undefined() {
        let file = js::call(&get_file, &Value::Undefined, &[])?;
        return text_of(&get!(&file, "filename")).map(Some);
    }
    let module = crate::common::own(&modules, request)?;
    if module.is_undefined() {
        return Ok(None);
    }
    let path = text_of(&js::get_element(&module, 0.0)?)?;
    resolve_path(&[&directory_of(&filename), &path]).map(Some)
}

fn resolve_from(
    request: &str,
    filename: Option<&str>,
    paths: &[String],
) -> Completion<Option<String>> {
    if let Some(filename) = filename
        && let Some(found) = linked(filename, request)?
    {
        return Ok(Some(found));
    }
    if is_absolute(request) {
        return Ok(find_file(&resolve_path(&[request])?));
    }
    if is_relative(request) {
        let Some(filename) = filename else {
            return Ok(None);
        };
        return Ok(find_file(&resolve_path(&[
            &directory_of(filename),
            request,
        ])?));
    }
    let count = PROGRAM.with_borrow(|program| program.links.len());
    for directory in paths {
        let path = format!("{directory}/{request}");
        if let Some(found) = find_file(&path) {
            return Ok(Some(found));
        }
        // Which file a package starts with is only known where something requires it by its name.
        for at in 0..count {
            if let Some(other) = linked_at(at, request)?
                && other
                    .strip_prefix(&path)
                    .is_some_and(|rest| rest.starts_with('/'))
            {
                return Ok(Some(other));
            }
        }
    }
    Ok(None)
}

fn texts(list: &Value) -> Completion<Vec<String>> {
    if list.is_nullish() {
        return Ok(Vec::new());
    }
    let list = js::iterable_to_list(list, "paths")?;
    list.iter().map(text_of).collect()
}

/// `Module._resolveFilename(request, parent, isMain, options)`.
pub(super) fn resolve_filename(call: &Call<'_>) -> Completion {
    let [given, parent] = [call.borrowed(0), call.borrowed(1)];
    if is_known(given) {
        return Ok(given.clone());
    }
    let request = text_of(given)?;
    let paths = member(call.borrowed(3), "paths")?;
    let mut found = None;
    if js::to_boolean(&paths) {
        for path in texts(&paths)? {
            let from = resolve_path(&[&path])?;
            if found.is_none() {
                let filename = format!("{from}/noop.js");
                found = resolve_from(&request, Some(&filename), &paths_from(&from)?)?;
            }
        }
    } else {
        let filename = member(parent, "filename")?;
        let filename = (!filename.is_nullish())
            .then(|| text_of(&filename))
            .transpose()?;
        let paths = texts(&member(parent, "paths")?)?;
        found = resolve_from(&request, filename.as_deref(), &paths)?;
    }
    match found {
        Some(found) => Ok(found.into()),
        None => Err(not_found(&request, parent)?),
    }
}

#[cold]
fn not_found(request: &str, parent: &Value) -> Completion<Throw> {
    let mut stack = Vec::new();
    let mut cursor = parent.clone();
    while js::to_boolean(&cursor) {
        let filename = get!(&cursor, "filename");
        stack.push(if js::to_boolean(&filename) {
            filename
        } else {
            get!(&cursor, "id")
        });
        cursor = parent_of(&cursor);
    }
    let mut message = format!("Cannot find module '{request}'");
    if !stack.is_empty() {
        let shown = stack.iter().map(text_of).collect::<Completion<Vec<_>>>()?;
        message = format!("{message}\nRequire stack:\n- {}", shown.join("\n- "));
    }
    let error = js::error_object(ErrorKind::Error, &message);
    error.define_value("code", "MODULE_NOT_FOUND", Attributes::ALL);
    let stack = js::create_array_from_list(stack);
    error.define_value("requireStack", stack, Attributes::ALL);
    Ok(Throw::new(error.into()))
}

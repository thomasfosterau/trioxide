//! The paths that programs give the functions of `node:fs`.

use std::path::{Component, Path, PathBuf};

use trioxide_ecma::{self as js, Completion, JsString, Value};

use super::{failure::shown, system};
use crate::{errors, file_url};

/// A path as the program gave it, which is a string or bytes, and as the system has it.
#[derive(Debug, Clone)]
pub(crate) struct FilePath {
    pub value: Value,
    pub own: PathBuf,
}

impl FilePath {
    /// Takes a string, bytes or the URL of a file.
    pub fn check(value: &Value, name: &str) -> Completion<Self> {
        let converted;
        let value = match value {
            Value::String(_) => value,
            _ if file_url::is_url(value)? => {
                converted = file_url::path_of(value)?;
                &converted
            }
            _ => value,
        };
        let has_nul = match value {
            Value::String(text) => {
                let own = text.to_string();
                if !own.contains('\0') {
                    return Ok(Self {
                        value: value.clone(),
                        own: own.into(),
                    });
                }
                true
            }
            _ if js::is_uint8_array(value) => {
                let bytes = js::with_bytes(value, <[u8]>::to_vec).unwrap_or_default();
                let has_nul = bytes.contains(&0);
                if !has_nul {
                    return Ok(Self {
                        value: value.clone(),
                        own: system::path(bytes),
                    });
                }
                has_nul
            }
            _ => false,
        };
        Err(if has_nul {
            errors::invalid_value(
                name,
                value,
                "must be a string, Uint8Array, or URL without null bytes",
            )
        } else {
            errors::invalid_type(
                name,
                "of type string or an instance of Buffer or URL",
                value,
            )
        })
    }

    /// One that the library makes.
    pub fn of(text: JsString) -> Self {
        Self {
            own: text.to_string().into(),
            value: text.into(),
        }
    }

    /// As text, for errors and names.
    pub fn shown(&self) -> Value {
        match &self.value {
            Value::String(_) => self.value.clone(),
            _ => shown(&self.own),
        }
    }

    pub fn text(&self) -> JsString {
        match &self.value {
            Value::String(text) => text.clone(),
            _ => self.own.to_string_lossy().into_owned().into(),
        }
    }
}

/// A path without `.`, and without `..` where it follows a name.
pub(super) fn normal(path: &Path) -> PathBuf {
    let mut own = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => match own.components().next_back() {
                Some(Component::Normal(_)) => {
                    own.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => own.push(".."),
            },
            part => own.push(part),
        }
    }
    if own.as_os_str().is_empty() {
        own.push(".");
    }
    own
}

/// The absolute path of one.
pub(super) fn absolute(path: &Path) -> PathBuf {
    match std::env::current_dir() {
        Ok(directory) if !path.is_absolute() => normal(&directory.join(path)),
        _ => normal(path),
    }
}

/// The directory that something is in: `path.dirname`.
pub(super) fn parent(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        Some(_) => Path::new("."),
        None => path,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::normal;

    #[test]
    fn paths_lose_what_means_nothing() {
        for (path, expected) in [
            ("a/./b/../c", "a/c"),
            ("../a/..", ".."),
            ("a/..", "."),
            ("/../a//b/", "/a/b"),
        ] {
            assert_eq!(normal(Path::new(path)), Path::new(expected));
        }
    }
}

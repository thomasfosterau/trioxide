//! What is in directories.

use std::{
    collections::VecDeque,
    ffi::OsString,
    fs::{DirEntry, FileType, ReadDir},
    io,
    path::{Path, PathBuf},
};

use trioxide_ecma::{self as js, Value};

use super::{
    arguments::Text,
    failure::{At, Of, Outcome, shown},
    path::FilePath,
    stats::{DIRECTORY_ENTRY, LINK_ENTRY, dirent},
    system,
};

/// The names of entries, what they are, and the directories below that they're in.
#[derive(Default)]
pub(super) struct Entries {
    pub names: Vec<OsString>,
    pub kinds: Vec<u32>,
    pub parents: Vec<PathBuf>,
}

/// The `UV_DIRENT_…` of what an entry is.
fn kind(file_type: &io::Result<FileType>) -> u32 {
    match file_type {
        Ok(own) if own.is_file() => 1,
        Ok(own) if own.is_dir() => DIRECTORY_ENTRY,
        Ok(own) if own.is_symlink() => LINK_ENTRY,
        Ok(own) => system::special_kind(*own),
        Err(_) => 0,
    }
}

/// In which order something goes through the directories in a directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Order {
    /// It doesn't.
    Only,
    /// A level at a time.
    Levels,
    /// The last directory first, which doesn't follow links if the entries are typed.
    LastFirst,
}

/// The entries of a directory by name, and of those below, whose names then include the
/// directories that they are in unless `is_typed`.
pub(super) fn scan(path: &Path, is_typed: bool, order: Order) -> Outcome<Entries> {
    let mut entries = Entries::default();
    let mut directories = VecDeque::from([PathBuf::new()]);
    while let Some(inner) = if order == Order::LastFirst {
        directories.pop_back()
    } else {
        directories.pop_front()
    } {
        let directory = if inner.as_os_str().is_empty() {
            path.to_owned()
        } else {
            path.join(&inner)
        };
        let mut own = std::fs::read_dir(&directory)
            .and_then(Iterator::collect::<io::Result<Vec<_>>>)
            .at("scandir")
            .of(&directory)?;
        own.sort_by_key(DirEntry::file_name);
        for entry in own {
            let (name, kind) = (entry.file_name(), kind(&entry.file_type()));
            let inside = inner.join(&name);
            let is_entered = match order {
                Order::Only => false,
                Order::LastFirst if is_typed => kind == DIRECTORY_ENTRY,
                _ => kind == DIRECTORY_ENTRY || directory.join(&name).is_dir(),
            };
            if is_typed {
                entries.names.push(name);
                entries.kinds.push(kind);
                if order != Order::Only {
                    entries.parents.push(inner.clone());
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
}

/// Up to `count` more entries of a directory, or nothing at its end.
pub(super) fn next(directory: &mut ReadDir, count: usize) -> io::Result<Option<Entries>> {
    let mut entries = Entries::default();
    for entry in directory.take(count) {
        let entry = entry?;
        entries.names.push(entry.file_name());
        entries.kinds.push(kind(&entry.file_type()));
    }
    Ok((!entries.names.is_empty()).then_some(entries))
}

impl Entries {
    /// What `readdir` returns: names, or a `Dirent` for each if they are typed.
    pub fn into_value(self, path: &FilePath, text: Text, is_typed: bool) -> Value {
        let mut names = self.names.into_iter();
        if !is_typed {
            return js::create_array_from_list(names.by_ref().map(|name| text.give(name))).into();
        }
        let mut parents = self.parents.into_iter();
        let all = names.zip(self.kinds).map(|(name, kind)| {
            let parent = match parents.next() {
                Some(inner) if !inner.as_os_str().is_empty() => {
                    shown(&super::path::normal(&path.own.join(inner)))
                }
                _ => path.value.clone(),
            };
            Value::from(dirent(text.give(name), kind, &parent))
        });
        js::create_array_from_list(all.collect::<Vec<_>>()).into()
    }
}

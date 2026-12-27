//! The files that a program has open, by descriptor.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fs::File,
    io::{self, ErrorKind, Read, Write},
    path::PathBuf,
    sync::Arc,
};

use trioxide_ecma::{self as js, Completion, Value};

use super::{
    arguments::as_descriptor,
    failure::{At, Of, Outcome},
    path::FilePath,
    system,
};

#[derive(Default)]
struct Files {
    open: RefCell<HashMap<i32, Arc<File>>>,
    /// Whether the program closed the standard streams, which are open from the start.
    closed: Cell<[bool; 3]>,
}

thread_local! {
    static FILES: Files = Files::default();
}

/// Gives an open file a descriptor.
pub(super) fn insert(file: File) -> i32 {
    FILES.with(|files| {
        let mut open = files.open.borrow_mut();
        let descriptor = system::descriptor(&file, &open);
        open.insert(descriptor, Arc::new(file));
        descriptor
    })
}

/// The open file of a descriptor.
pub(super) fn get(descriptor: i32) -> io::Result<Arc<File>> {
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

/// Takes the file of a descriptor, which closes once nothing uses it.
pub(super) fn remove(descriptor: i32) -> io::Result<Arc<File>> {
    let file = get(descriptor)?;
    FILES.with(|files| {
        files.open.borrow_mut().remove(&descriptor);
        let mut closed = files.closed.get();
        let index = usize::try_from(descriptor).ok();
        if let Some(is_closed) = index.and_then(|index| closed.get_mut(index)) {
            *is_closed = true;
        }
        files.closed.set(closed);
    });
    Ok(file)
}

/// A file by path or by descriptor.
pub(super) enum Target {
    Path(FilePath),
    File(i32),
}

/// The same for the thread that does the work.
pub(super) enum Opening {
    Path(PathBuf),
    File(io::Result<Arc<File>>),
}

impl Target {
    pub fn check(value: &Value) -> Completion<Self> {
        Ok(match as_descriptor(value) {
            Some(descriptor) => Self::File(descriptor),
            None => Self::Path(FilePath::check(value, "path")?),
        })
    }

    pub fn path(&self) -> Option<FilePath> {
        match self {
            Self::Path(path) => Some(path.clone()),
            Self::File(_) => None,
        }
    }

    pub fn opening(self) -> Opening {
        match self {
            Self::Path(path) => Opening::Path(path.own),
            Self::File(descriptor) => Opening::File(get(descriptor)),
        }
    }
}

impl Opening {
    /// `call` is what fails on a descriptor that isn't open.
    pub fn open(self, flags: u32, mode: u32, call: &'static str) -> Outcome<Arc<File>> {
        match self {
            Self::File(file) => file.at(call),
            Self::Path(path) => {
                let file = system::open(&path, flags, mode).at("open");
                Ok(Arc::new(file.of(&path)?))
            }
        }
    }
}

pub(super) fn retry<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match attempt() {
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            outcome => return outcome,
        }
    }
}

/// Reads at a position, or on from the last one.
pub(super) fn read(mut file: &File, bytes: &mut [u8], position: Option<u64>) -> Outcome<usize> {
    retry(|| match position {
        Some(position) => system::read_at(file, bytes, position),
        None => file.read(bytes),
    })
    .at("read")
}

/// Reads bytes of its own.
pub(super) fn read_new(file: &File, length: usize, position: Option<u64>) -> Outcome<Vec<u8>> {
    let mut bytes = vec![0; length];
    let count = read(file, &mut bytes, position)?;
    bytes.truncate(count);
    Ok(bytes)
}

/// Writes at a position, or on from the last one.
pub(super) fn write(mut file: &File, bytes: &[u8], position: Option<u64>) -> Outcome<usize> {
    retry(|| match position {
        Some(position) => system::write_at(file, bytes, position),
        None => file.write(bytes),
    })
    .at("write")
}

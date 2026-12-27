//! What goes wrong with files, which may be on another thread than the program's.

use std::{io, path::PathBuf};

use trioxide_ecma::{self as js, Throw, Value};

use super::{path::FilePath, system};
use crate::errors;

/// The error of a system call.
#[derive(Debug)]
pub(crate) struct Failure {
    pub error: io::Error,
    pub call: &'static str,
    /// The path, if it isn't the one of the whole operation.
    pub path: Option<PathBuf>,
    pub dest: Option<PathBuf>,
}

pub(crate) type Outcome<T> = Result<T, Failure>;

pub(super) trait At<T> {
    /// Says which system call failed.
    fn at(self, call: &'static str) -> Outcome<T>;
}

impl<T> At<T> for io::Result<T> {
    fn at(self, call: &'static str) -> Outcome<T> {
        self.map_err(|error| Failure {
            error,
            call,
            path: None,
            dest: None,
        })
    }
}

pub(super) trait Of<T> {
    /// Says which file it was.
    fn of(self, path: &std::path::Path) -> Outcome<T>;
}

impl<T> Of<T> for Outcome<T> {
    fn of(self, path: &std::path::Path) -> Self {
        self.map_err(|failure| Failure {
            path: Some(failure.path.unwrap_or_else(|| path.to_owned())),
            ..failure
        })
    }
}

/// The paths that an operation is about, for its errors.
#[derive(Default)]
pub(crate) struct Names {
    pub path: Option<FilePath>,
    pub dest: Option<FilePath>,
}

impl Names {
    pub fn of(path: &FilePath) -> Self {
        Self {
            path: Some(path.clone()),
            dest: None,
        }
    }

    pub fn both(path: &FilePath, dest: &FilePath) -> Self {
        Self {
            path: Some(path.clone()),
            dest: Some(dest.clone()),
        }
    }
}

/// The calls of descriptors, or the several behind reading and writing a whole file.
const WITHOUT_PATH: [&str; 10] = [
    "close",
    "fchmod",
    "fchown",
    "fdatasync",
    "fstat",
    "fsync",
    "ftruncate",
    "futime",
    "read",
    "write",
];

pub(super) fn shown(path: &std::path::Path) -> Value {
    path.to_string_lossy().into_owned().into()
}

/// What a program can be told of an error.
pub(crate) trait Explain {
    fn explain(self, names: &Names) -> Throw;
}

impl Explain for Failure {
    #[cold]
    fn explain(self, names: &Names) -> Throw {
        let (code, number) = system::code(&self.error);
        let (path, dest) = if WITHOUT_PATH.contains(&self.call) {
            (None, None)
        } else {
            let own = |path: Option<PathBuf>, name: &Option<FilePath>| {
                path.map(|path| shown(&path))
                    .or_else(|| name.as_ref().map(FilePath::shown))
            };
            (own(self.path, &names.path), own(self.dest, &names.dest))
        };
        errors::of_file(code, number, self.call, path, dest)
    }
}

/// What Node itself finds to be wrong, which it describes like the error of a system call.
#[derive(Debug)]
pub(crate) struct Refusal {
    /// The `code` of the error, and what it says first. If that is empty, there is only the
    /// message.
    pub code: &'static str,
    pub prefix: &'static str,
    /// The code of the system's that is the most like it.
    pub reason: &'static str,
    pub message: String,
    pub path: PathBuf,
    pub call: &'static str,
}

#[derive(Debug)]
pub(crate) enum Problem {
    System(Failure),
    Refused(Box<Refusal>),
}

impl From<Failure> for Problem {
    fn from(failure: Failure) -> Self {
        Self::System(failure)
    }
}

impl From<Refusal> for Problem {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(Box::new(refusal))
    }
}

impl Explain for Problem {
    #[cold]
    fn explain(self, names: &Names) -> Throw {
        let own = match self {
            Self::System(failure) => return failure.explain(names),
            Self::Refused(own) => own,
        };
        if own.prefix.is_empty() {
            return js::coded_error(js::ErrorKind::Error, own.code, &own.message);
        }
        let number = match own.reason {
            "EEXIST" => 17,
            "ENOTDIR" => 20,
            "EISDIR" => 21,
            _ => 22,
        };
        let info = crate::common::object([
            ("code", own.reason.into()),
            ("message", own.message.into()),
            ("path", shown(&own.path)),
            ("syscall", own.call.into()),
            ("errno", number.into()),
        ]);
        match errors::described(own.code, own.prefix, &info.into()) {
            Ok(error) => Throw::new(error),
            Err(throw) => throw,
        }
    }
}

/// The array `[code, number, call]` that modules in JavaScript get for an error.
#[cfg(all(feature = "watch", any(target_os = "linux", target_os = "android")))]
pub(crate) fn listed(error: &io::Error, call: &'static str) -> Value {
    let (code, number) = system::code(error);
    js::create_array_from_list([code.into(), number.into(), call.into()]).into()
}

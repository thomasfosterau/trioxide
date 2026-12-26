//! Finds tests, runs them and judges how they ended.

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
    fs, io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

use trioxide::{
    CustomEnvironment, Diagnostic, Environment, EnvironmentPreset, NativeProgram, Options, Project,
};

use crate::{
    metadata::{Metadata, Negative, Phase},
    program::{self, Harness, Variant},
    runtime::{Ended, Runtime},
};

/// Why a test doesn't pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub kind: Kind,
    /// One line about it.
    pub detail: String,
}

/// What went wrong, in the order a program goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// It is about a feature that is known to be missing, so it isn't tried.
    Unimplemented,
    /// trioxide accepts what isn't a program.
    Accepted,
    /// trioxide says that it can't compile the program.
    Unsupported,
    /// trioxide says that the program is wrong.
    Rejected,
    /// trioxide panics.
    Panic,
    /// `rustc` rejects what trioxide wrote.
    Rust,
    /// The program does something else than it should.
    Wrong,
    /// The program crashes.
    Crash,
    /// The program doesn't end.
    Timeout,
}

impl Kind {
    pub const ALL: [Self; 9] = [
        Self::Unimplemented,
        Self::Accepted,
        Self::Unsupported,
        Self::Rejected,
        Self::Panic,
        Self::Rust,
        Self::Wrong,
        Self::Crash,
        Self::Timeout,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Unimplemented => "unimplemented",
            Self::Accepted => "accepted",
            Self::Unsupported => "unsupported",
            Self::Rejected => "rejected",
            Self::Panic => "panic",
            Self::Rust => "rust",
            Self::Wrong => "wrong",
            Self::Crash => "crash",
            Self::Timeout => "timeout",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    fn because(self, detail: impl AsRef<str>) -> Failure {
        let detail = detail.as_ref();
        let line = detail.lines().find(|line| !line.trim().is_empty());
        let line = line.unwrap_or_default().trim().replace('\t', " ");
        Failure {
            kind: self,
            detail: line.chars().take(200).collect(),
        }
    }
}

/// A test, run in one way.
pub type Run = (String, Variant);
/// How runs ended: nothing if the test passed.
pub type Results = BTreeMap<Run, Option<Failure>>;

/// Every test whose path has one of `filters` in it, relative to the checkout's `test`.
pub fn discover(checkout: &Path, filters: &[String]) -> io::Result<Vec<String>> {
    fn visit(root: &Path, directory: &Path, found: &mut Vec<String>) -> io::Result<()> {
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path.is_dir() {
                visit(root, &path, found)?;
                continue;
            }
            let path = path.strip_prefix(root).unwrap_or(&path).to_string_lossy();
            if path.ends_with(".js") && !path.contains("_FIXTURE") {
                found.push(path.replace('\\', "/"));
            }
        }
        Ok(())
    }
    let root = checkout.join("test");
    let mut found = Vec::new();
    visit(&root, &root, &mut found)?;
    found.retain(|path| filters.is_empty() || filters.iter().any(|it| path.contains(it.as_str())));
    found.sort_unstable();
    Ok(found)
}

/// Runs tests of a checkout.
#[derive(Debug)]
pub struct Suite {
    pub checkout: PathBuf,
    pub runtime: Runtime,
    pub harness: Harness,
    /// The features that aren't tried.
    pub unimplemented: BTreeSet<String>,
    /// Where threads have a directory each.
    pub scratch: PathBuf,
}

/// Parsers go as deep as the code they read.
const STACK: usize = 256 << 20;

impl Suite {
    /// Runs tests on this many threads.
    pub fn run(&self, tests: &[String], threads: usize) -> io::Result<Results> {
        let next = AtomicUsize::new(0);
        let results = Mutex::new(Results::new());
        std::thread::scope(|scope| {
            let mut running = Vec::new();
            for thread in 0..threads.max(1) {
                let directory = self.scratch.join(thread.to_string());
                let (next, results) = (&next, &results);
                let work = move || -> io::Result<()> {
                    fs::create_dir_all(&directory)?;
                    while let Some(test) = tests.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let own = self.test(test, &directory)?;
                        let mut results = results.lock().unwrap_or_else(PoisonError::into_inner);
                        let before = results.len();
                        results.extend(own);
                        if before / 1000 != results.len() / 1000 {
                            crate::say(&format!("{} runs done", results.len()));
                        }
                    }
                    Ok(())
                };
                let builder = std::thread::Builder::new().stack_size(STACK);
                running.push(builder.spawn_scoped(scope, work)?);
            }
            for thread in running {
                thread
                    .join()
                    .map_err(|_| io::Error::other("a thread of the runner panicked"))??;
            }
            Ok::<(), io::Error>(())
        })?;
        Ok(results.into_inner().unwrap_or_else(PoisonError::into_inner))
    }

    /// Runs one test in every way that it asks for.
    fn test(&self, test: &str, directory: &Path) -> io::Result<Vec<(Run, Option<Failure>)>> {
        let path = self.checkout.join("test").join(test);
        let source = fs::read_to_string(&path)?;
        let metadata = Metadata::of(&source);
        let missing = metadata
            .features
            .iter()
            .find(|feature| self.unimplemented.contains(*feature));
        Variant::of(&metadata)
            .iter()
            .map(|variant| {
                let result = match missing {
                    Some(feature) => Err(Kind::Unimplemented.because(feature)),
                    None => self.judge(&path, &source, &metadata, *variant, directory)?,
                };
                Ok(((test.to_owned(), *variant), result.err()))
            })
            .collect()
    }

    fn judge(
        &self,
        path: &Path,
        source: &str,
        metadata: &Metadata,
        variant: Variant,
        directory: &Path,
    ) -> io::Result<Result<(), Failure>> {
        let early = metadata
            .negative
            .as_ref()
            .filter(|it| it.phase != Phase::Runtime);
        let is_syntax = early.is_some_and(|it| it.phase == Phase::Parse);
        if is_syntax && program::is_rejected(source, variant) {
            return Ok(Ok(()));
        }
        let program = program::program(source, metadata, variant, &self.harness)?;
        // A script that imports itself runs again, as a module.
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let own = (variant != Variant::Module && source.contains(&format!("/{name}'")))
            .then(|| path.with_extension("script.js"));
        let translated = match self.translate(own.as_deref().unwrap_or(path), &program) {
            Translated::Program(program) => program,
            Translated::Errors(errors) => {
                let is_wrong = errors.iter().find(|it| !is_unsupported(it));
                return Ok(match (early, is_wrong) {
                    (Some(_), Some(_)) => Ok(()),
                    (_, Some(error)) => Err(Kind::Rejected.because(&error.message)),
                    (_, None) => Err(Kind::Unsupported
                        .because(errors.first().map_or("", |error| &error.message))),
                });
            }
            Translated::Panic(message) => return Ok(Err(Kind::Panic.because(message))),
        };
        if is_syntax {
            return Ok(Err(Kind::Accepted.because("SyntaxError")));
        }
        if !translated.host.is_empty() || !translated.islands.is_empty() {
            return Ok(Err(
                Kind::Unsupported.because("this runner has no trioxide_host")
            ));
        }
        let binary = match self.runtime.compile(&translated, directory)? {
            Ok(binary) => binary,
            Err(message) => {
                let mut lines = message.lines();
                let error = lines.find_map(|line| line.split_once("error"));
                return Ok(Err(Kind::Rust.because(
                    error.map_or(&*message, |(_, error)| error.trim_start_matches(": ")),
                )));
            }
        };
        let ended = self.runtime.run(&binary, directory)?;
        Ok(ending(&ended, metadata))
    }

    /// What `trioxide native` makes of a program.
    fn translate(&self, path: &Path, program: &str) -> Translated {
        let environment = Environment::Custom(CustomEnvironment {
            extends: EnvironmentPreset::Ecmascript,
            globals: ["console", "setTimeout"]
                .map(|name| (name.to_owned(), true))
                .into(),
            ..CustomEnvironment::default()
        });
        let compile = || -> trioxide::Result<_> {
            let mut project = Project::new(
                self.checkout.clone(),
                Options {
                    environment,
                    ..Options::default()
                },
            )?;
            project.update(path, Some(program.to_owned()))?;
            project.native_program(path)
        };
        match catch_unwind(AssertUnwindSafe(compile)) {
            Ok(Ok(Ok(program))) => Translated::Program(Box::new(program)),
            Ok(Ok(Err(errors))) => {
                Translated::Errors(errors.into_iter().filter(Diagnostic::is_error).collect())
            }
            Ok(Err(error)) => Translated::Panic(error.to_string()),
            Err(panic) => Translated::Panic(message(&*panic)),
        }
    }
}

enum Translated {
    Program(Box<NativeProgram>),
    Errors(Vec<Diagnostic>),
    Panic(String),
}

fn message(panic: &(dyn Any + Send)) -> String {
    let text = panic.downcast_ref::<String>().cloned();
    text.or_else(|| panic.downcast_ref::<&str>().map(|it| (*it).to_owned()))
        .unwrap_or_default()
}

/// Whether an error is about what trioxide can't do, and not about the program.
fn is_unsupported(error: &Diagnostic) -> bool {
    error.code.as_deref() == Some("trioxide(native)")
}

/// Judges a program that ran.
fn ending(ended: &Ended, metadata: &Metadata) -> Result<(), Failure> {
    let Some(status) = ended.status else {
        return Err(Kind::Timeout.because(""));
    };
    // What isn't caught ends a program with 1; Rust's panics have another code.
    if !matches!(status.code(), Some(0 | 1)) {
        let mut lines = ended.stderr.lines();
        let is_panic = lines.any(|line| line.contains("panicked at"));
        let line = if is_panic { lines.next() } else { None };
        return Err(Kind::Crash.because(line.unwrap_or(&status.to_string())));
    }
    let uncaught = ended.stderr.split_once("Uncaught").map(|(_, error)| {
        let error = error.strip_prefix(':').unwrap_or(error);
        error.trim_start()
    });
    if let Some(Negative { error, .. }) = &metadata.negative {
        return match uncaught {
            Some(found) if found.starts_with(error.as_str()) => Ok(()),
            Some(found) => Err(Kind::Wrong.because(found)),
            None => Err(Kind::Wrong.because(format!("no {error}"))),
        };
    }
    let has_told = |what: &str| ended.stdout.lines().any(|line| line == what);
    // What is left is a promise that was rejected, which only some hosts end a program for.
    let is_complete = has_told(program::FINISHED) || has_told("Test262:AsyncTestComplete");
    if !status.success() && !is_complete {
        let error = uncaught.unwrap_or(&ended.stderr);
        // The suite's own error isn't an `Error`, so it is shown as an object.
        let message = error.split_once("Test262Error {").map(|(_, it)| it.trim());
        let message = message.map(|it| it.trim_start_matches("message: "));
        return Err(Kind::Wrong.because(message.unwrap_or(error)));
    }
    if metadata.has_flag("async") {
        let mut lines = ended.stdout.lines();
        let told = lines.find_map(|line| line.strip_prefix("Test262:"));
        return match told {
            Some("AsyncTestComplete") => Ok(()),
            Some(failure) => {
                Err(Kind::Wrong
                    .because(failure.strip_prefix("AsyncTestFailure:").unwrap_or(failure)))
            }
            None => Err(Kind::Wrong.because("$DONE wasn't called")),
        };
    }
    Ok(())
}

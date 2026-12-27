//! `cp`: copies files, links and whole directories.

use std::{
    fs::Metadata,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    pin::Pin,
};

use trioxide_ecma::{self as js, Completion, ErrorKind as Kind, Value};

use super::{
    failure::{At, Explain, Failure, Names, Of, Outcome, Problem, Refusal, shown},
    operation::{Operation, Way, at, at_once, call},
    path::{FilePath, absolute, normal, parent},
    prepare::make_directories,
    stats::{self, Stats},
    system,
};
use crate::errors::{check_boolean, check_function, check_integer, check_object, invalid_return};

#[derive(Debug, Clone, Copy, Default)]
#[expect(clippy::struct_excessive_bools, reason = "they are the program's")]
struct Options {
    dereferences: bool,
    fails_on_existing: bool,
    is_forced: bool,
    keeps_times: bool,
    is_recursive: bool,
    keeps_links: bool,
    mode: u32,
    /// Whether it is `cpSync`, which says less when it refuses.
    is_waiting: bool,
}

/// What fails: what this does itself, or a function of the program's.
enum Error {
    Problem(Problem),
    Thrown(js::Throw),
}

impl From<Problem> for Error {
    fn from(problem: Problem) -> Self {
        Self::Problem(problem)
    }
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        Self::Problem(failure.into())
    }
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        Self::Problem(refusal.into())
    }
}

/// The options, and the function that says what is copied.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it is checked"
)]
fn check_options(options: &Value) -> Completion<(Options, Option<Value>)> {
    let default = Options {
        is_forced: true,
        ..Options::default()
    };
    if options.is_undefined() {
        return Ok((default, None));
    }
    check_object(options, "options")?;
    let flag = |name: &str, otherwise: bool| {
        if !js::object_has_own(options, &Value::from(name))? {
            return Ok(otherwise);
        }
        check_boolean(
            &crate::common::get(options, name)?,
            &format!("options.{name}"),
        )
    };
    let mut own = Options {
        dereferences: flag("dereference", false)?,
        fails_on_existing: flag("errorOnExist", false)?,
        is_forced: flag("force", true)?,
        keeps_times: flag("preserveTimestamps", false)?,
        is_recursive: flag("recursive", false)?,
        keeps_links: flag("verbatimSymlinks", false)?,
        mode: 0,
        is_waiting: false,
    };
    let mode = crate::common::own(options, "mode")?;
    if !mode.is_nullish() {
        own.mode = check_integer(&mode, "mode", 0.0, 7.0)? as u32;
    }
    if own.dereferences && own.keeps_links {
        return Err(js::coded_error(
            Kind::Type,
            "ERR_INCOMPATIBLE_OPTION_PAIR",
            "Option \"dereference\" cannot be used in combination with option \"verbatimSymlinks\"",
        ));
    }
    let filter = crate::common::own(options, "filter")?;
    if filter.is_undefined() {
        return Ok((own, None));
    }
    check_function(&filter, "options.filter")?;
    Ok((own, Some(filter)))
}

pub(super) fn cp(given: &[Value]) -> Completion<Operation> {
    copying(given, false)
}

pub(super) fn cp_sync(given: &[Value]) -> Completion<Operation> {
    copying(given, true)
}

fn copying(given: &[Value], is_waiting: bool) -> Completion<Operation> {
    let (mut options, filter) = check_options(at(given, 2))?;
    options.is_waiting = is_waiting;
    let from = FilePath::check(at(given, 0), "src")?;
    let to = FilePath::check(at(given, 1), "dest")?;
    let from = PathBuf::from(from.text().to_string());
    let to = PathBuf::from(to.text().to_string());
    let Some(filter) = filter else {
        // Nothing in it needs the program.
        let work = move || {
            let copier = Copier {
                way: Way::Now,
                options,
                filter: None,
            };
            at_once(copier.start(from, to)).map_err(|error| match error {
                Error::Problem(problem) => problem,
                Error::Thrown(_) => unreachable!("it calls nothing of the program's"),
            })
        };
        return Ok(Operation::act(Names::default(), work));
    };
    Ok(Operation::steps(move |way| async move {
        let copier = Copier {
            way,
            options,
            filter: Some(filter),
        };
        match copier.start(from, to).await {
            Ok(()) => Ok(Value::Undefined),
            Err(Error::Problem(problem)) => Err(problem.explain(&Names::default())),
            Err(Error::Thrown(thrown)) => Err(thrown),
        }
    }))
}

fn refusal(
    code: &'static str,
    prefix: &'static str,
    reason: &'static str,
    message: String,
    path: &Path,
) -> Refusal {
    Refusal {
        code,
        prefix,
        reason,
        message,
        path: path.to_owned(),
        call: "cp",
    }
}

/// What `cpSync` says instead.
fn short(code: &'static str, message: String, path: &Path) -> Refusal {
    refusal(code, "", "EINVAL", message, path)
}

fn invalid(message: String, path: &Path) -> Refusal {
    let prefix = "Invalid src or dest";
    refusal("ERR_FS_CP_EINVAL", prefix, "EINVAL", message, path)
}

fn existing(path: &Path) -> Refusal {
    refusal(
        "ERR_FS_CP_EEXIST",
        "Target already exists",
        "EEXIST",
        format!("{} already exists", path.display()),
        path,
    )
}

fn into_itself(src: &Path, dest: &Path, options: Options) -> Refusal {
    let (src, own) = (src.display(), dest.display());
    if options.is_waiting {
        let message = format!("Cannot copy {src}/ to a subdirectory of self {own}");
        return short("ERR_FS_CP_EINVAL", message, dest);
    }
    invalid(
        format!("cannot copy {src} to a subdirectory of self {own}"),
        dest,
    )
}

/// What there is, unless that is nothing.
fn optional(
    found: io::Result<Metadata>,
    call: &'static str,
    path: &Path,
) -> Outcome<Option<Stats>> {
    match found {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        found => Ok(Some(Stats::of(&found.at(call).of(path)?))),
    }
}

/// What is at both places, if it can be copied from one to the other.
fn check_pair(
    src: &Path,
    dest: &Path,
    options: Options,
) -> Result<(Stats, Option<Stats>), Problem> {
    let (look, call): (fn(&Path) -> io::Result<Metadata>, _) = if options.dereferences {
        (|path| std::fs::metadata(path), "stat")
    } else {
        (|path| std::fs::symlink_metadata(path), "lstat")
    };
    let source = Stats::of(&look(src).at(call).of(src)?);
    let target = optional(look(dest), call, dest)?;
    let is_directory = source.kind() == stats::DIRECTORY;
    if let Some(target) = &target {
        if source.is_same(target) {
            let message = "src and dest cannot be the same".to_owned();
            if options.is_waiting {
                let message = format!("{message} {}", dest.display());
                return Err(short("ERR_FS_CP_EINVAL", message, dest).into());
            }
            return Err(invalid(message, dest).into());
        }
        let was_directory = target.kind() == stats::DIRECTORY;
        let (own, from) = (dest.display(), src.display());
        if is_directory && !was_directory {
            let code = "ERR_FS_CP_DIR_TO_NON_DIR";
            if options.is_waiting {
                let message = format!("Cannot overwrite non-directory {own} with directory {from}");
                return Err(short(code, message, dest).into());
            }
            return Err(refusal(
                code,
                "Cannot overwrite non-directory with directory",
                "EISDIR",
                format!("cannot overwrite non-directory {own} with directory {from}"),
                dest,
            )
            .into());
        }
        if !is_directory && was_directory {
            let code = "ERR_FS_CP_NON_DIR_TO_DIR";
            if options.is_waiting {
                let message = format!("Cannot overwrite directory {own} with non-directory {from}");
                return Err(short(code, message, dest).into());
            }
            return Err(refusal(
                code,
                "Cannot overwrite directory with non-directory",
                "ENOTDIR",
                format!("cannot overwrite directory {own} with non-directory {from}"),
                dest,
            )
            .into());
        }
    }
    if is_directory && absolute(dest).starts_with(absolute(src)) {
        return Err(into_itself(src, dest, options).into());
    }
    Ok((source, target))
}

/// Whether it would copy a directory into itself, by way of a link.
fn check_parents(src: &Path, source: &Stats, dest: &Path, options: Options) -> Result<(), Problem> {
    let own = absolute(parent(src));
    let mut above = absolute(parent(dest));
    while above != own && above.parent().is_some() {
        let Some(found) = optional(std::fs::metadata(&above), "stat", &above)? else {
            return Ok(());
        };
        if source.is_same(&found) {
            return Err(into_itself(src, dest, options).into());
        }
        above.pop();
    }
    Ok(())
}

fn copy_file(
    source: &Stats,
    is_new: bool,
    src: &Path,
    dest: &Path,
    options: Options,
) -> Result<(), Problem> {
    if !is_new && !options.is_forced {
        if options.fails_on_existing {
            return Err(existing(dest).into());
        }
        return Ok(());
    }
    if !is_new {
        std::fs::remove_file(dest).at("unlink").of(dest)?;
    }
    system::copy_file(src, dest, options.mode)
        .at("copyfile")
        .map_err(|failure| Failure {
            path: Some(src.to_owned()),
            dest: Some(dest.to_owned()),
            ..failure
        })?;
    let mode = source.mode();
    if options.keeps_times {
        if mode & 0o200 == 0 {
            let writable = system::chmod(dest, mode | 0o200);
            writable.at("chmod").of(dest)?;
        }
        let found = Stats::of(&std::fs::metadata(src).at("stat").of(src)?);
        // `Date`s have whole milliseconds.
        let [accessed, modified, ..] = found.times.map(|(seconds, rest)| {
            let milliseconds = (rest + 500_000) / 1_000_000;
            (
                seconds + i64::from(milliseconds / 1000),
                milliseconds % 1000 * 1_000_000,
            )
        });
        let changed = system::utimes(dest, accessed, modified, true);
        changed.at("utime").of(dest)?;
    }
    system::chmod(dest, mode).at("chmod").of(dest)?;
    Ok(())
}

fn copy_link(
    target: Option<&Stats>,
    src: &Path,
    dest: &Path,
    options: Options,
) -> Result<(), Problem> {
    let read = |path: &Path| std::fs::read_link(path).at("readlink").of(path);
    let beside = |path: &Path, to: PathBuf| {
        if to.is_absolute() {
            to
        } else {
            absolute(&parent(path).join(to))
        }
    };
    let mut from = read(src)?;
    if !options.keeps_links {
        from = beside(src, from);
    }
    if target.is_some_and(|target| target.kind() == stats::LINK) {
        let to = beside(dest, read(dest)?);
        let (own, other) = (absolute(&from), absolute(&to));
        if other.starts_with(&own) {
            let message = format!(
                "cannot copy {} to a subdirectory of self {}",
                from.display(),
                to.display()
            );
            return Err(invalid(message, dest).into());
        }
        let is_directory = std::fs::metadata(src).at("stat").of(src)?.is_dir();
        if is_directory && own.starts_with(&other) {
            return Err(refusal(
                "ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY",
                "Cannot overwrite symlink in subdirectory of self",
                "EINVAL",
                format!("cannot overwrite {} with {}", to.display(), from.display()),
                dest,
            )
            .into());
        }
        std::fs::remove_file(dest).at("unlink").of(dest)?;
    }
    let is_directory = !cfg!(windows) || parent(dest).join(&from).is_dir();
    system::symlink(&from, dest, is_directory)
        .at("symlink")
        .map_err(|failure| Failure {
            path: Some(from),
            dest: Some(dest.to_owned()),
            ..failure
        })?;
    Ok(())
}

/// Why something that is no file, link or directory isn't copied.
fn refuse(source: &Stats, dest: &Path, options: Options) -> Refusal {
    let own = dest.display();
    let (code, prefix, message) = match source.kind() {
        stats::SOCKET => (
            "ERR_FS_CP_SOCKET",
            "Cannot copy a socket file",
            format!("cannot copy a socket file: {own}"),
        ),
        stats::PIPE => (
            "ERR_FS_CP_FIFO_PIPE",
            "Cannot copy a FIFO pipe",
            format!("cannot copy a FIFO pipe: {own}"),
        ),
        _ => (
            "ERR_FS_CP_UNKNOWN",
            "Cannot copy an unknown file type",
            format!("cannot copy an unknown file type: {own}"),
        ),
    };
    if options.is_waiting {
        return short(code, format!("{prefix}: {own}"), dest);
    }
    refusal(code, prefix, "EINVAL", message, dest)
}

struct Copier {
    way: Way,
    options: Options,
    filter: Option<Value>,
}

impl Copier {
    async fn work<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, Error> {
        Ok(self.way.work(work).await?)
    }

    async fn is_wanted(&self, src: &Path, dest: &Path) -> Result<bool, Error> {
        let Some(filter) = &self.filter else {
            return Ok(true);
        };
        let answer = call(filter, &[shown(src), shown(dest)]).map_err(Error::Thrown)?;
        if matches!(self.way, Way::Now) && js::object_kind(&answer) == Some("Promise") {
            let error = invalid_return("boolean", "filter", &answer);
            return Err(Error::Thrown(error.unwrap_or_else(|thrown| thrown)));
        }
        let answer = self.way.settle(answer).await.map_err(Error::Thrown)?;
        Ok(js::to_boolean(&answer))
    }

    async fn start(&self, src: PathBuf, dest: PathBuf) -> Result<(), Error> {
        if !self.is_wanted(&src, &dest).await? {
            return Ok(());
        }
        let (from, to) = (src.clone(), dest.clone());
        let options = self.options;
        let (source, target) = self
            .work(move || {
                let found = check_pair(&from, &to, options)?;
                check_parents(&from, &found.0, &to, options)?;
                let above = parent(&to);
                if optional(std::fs::metadata(above), "stat", above)?.is_none() {
                    make_directories(above, 0o777).at("mkdir").of(above)?;
                }
                Ok(found)
            })
            .await?;
        self.copy(source, target, src, dest).await
    }

    async fn copy(
        &self,
        source: Stats,
        target: Option<Stats>,
        src: PathBuf,
        dest: PathBuf,
    ) -> Result<(), Error> {
        let options = self.options;
        match source.kind() {
            stats::DIRECTORY => {}
            stats::FILE | stats::CHARACTER_DEVICE | stats::BLOCK_DEVICE => {
                let is_new = target.is_none();
                let work = move || copy_file(&source, is_new, &src, &dest, options);
                return self.work(work).await;
            }
            stats::LINK => {
                let work = move || copy_link(target.as_ref(), &src, &dest, options);
                return self.work(work).await;
            }
            _ => return Err(refuse(&source, &dest, options).into()),
        }
        if !options.is_recursive {
            let code = "ERR_FS_EISDIR";
            if options.is_waiting {
                let from = src.display();
                let message =
                    format!("Recursive option not enabled, cannot copy a directory: {from}/");
                return Err(short(code, message, &src).into());
            }
            return Err(refusal(
                code,
                "Path is a directory",
                "EISDIR",
                format!("{} is a directory (not copied)", src.display()),
                &src,
            )
            .into());
        }
        let is_new = target.is_none();
        if !is_new && options.fails_on_existing && !options.is_forced {
            return Err(existing(&dest).into());
        }
        let (from, to) = (src.clone(), dest.clone());
        let names = self
            .work(move || {
                if is_new {
                    system::make_directory(&to, 0o777).at("mkdir").of(&to)?;
                }
                let found = std::fs::read_dir(&from).and_then(|entries| {
                    let names = entries.map(|entry| Ok(entry?.file_name()));
                    names.collect::<io::Result<Vec<_>>>()
                });
                let mut names = found.at("scandir").of(&from)?;
                names.sort();
                Ok(names)
            })
            .await?;
        for name in names {
            let entry = (normal(&src.join(&name)), normal(&dest.join(&name)));
            self.copy_entry(entry.0, entry.1).await?;
        }
        if is_new {
            let mode = source.mode();
            self.work(move || Ok(system::chmod(&dest, mode).at("chmod").of(&dest)?))
                .await?;
        }
        Ok(())
    }

    fn copy_entry(
        &self,
        src: PathBuf,
        dest: PathBuf,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + '_>> {
        Box::pin(async move {
            if !self.is_wanted(&src, &dest).await? {
                return Ok(());
            }
            let (from, to) = (src.clone(), dest.clone());
            let options = self.options;
            let (source, target) = self.work(move || check_pair(&from, &to, options)).await?;
            self.copy(source, target, src, dest).await
        })
    }
}

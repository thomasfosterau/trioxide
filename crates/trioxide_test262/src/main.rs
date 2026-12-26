//! Runs [Test262](https://github.com/tc39/test262), ECMA-262's own test suite, against programs
//! that `trioxide native` compiles.
//!
//! Each test becomes a program of its own, since what one does to the built-ins changes how others
//! are compiled. `tests/test262` has the revision of the suite, the features that aren't tried
//! and the tests that are known to fail. A failure that isn't there is an error.

mod metadata;
mod program;
mod records;
mod runtime;
mod suite;

use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use clap::{Parser, Subcommand};

use crate::{
    metadata::Metadata,
    program::{Harness, Variant},
    records::Expectations,
    runtime::Runtime,
    suite::{Results, Suite},
};

/// Runs Test262 against programs that trioxide compiles to native binaries.
#[derive(Debug, Parser)]
struct Arguments {
    #[command(subcommand)]
    command: Task,
    /// Records the failures as expected, and forgets those that were fixed.
    #[arg(long, global = true)]
    update: bool,
}

#[derive(Debug, Subcommand)]
enum Task {
    /// Runs tests and compares them with what is expected.
    Run {
        /// Only tests with one of these in their paths, such as `built-ins/Array/`.
        filters: Vec<String>,
        /// Every n-th test only.
        #[arg(long, value_name = "N", default_value_t = 1)]
        every: usize,
        /// One of several equal parts of the tests, such as `1/8`.
        #[arg(long, value_name = "PART/PARTS", value_parser = shard)]
        shard: Option<(usize, usize)>,
        /// How many tests to run at once. Default: the processor's threads.
        #[arg(long)]
        jobs: Option<usize>,
        /// Where to write how each test ended.
        #[arg(long, default_value = "target/test262/results.tsv")]
        results: PathBuf,
    },
    /// Compares results that were written before, from all parts, with what is expected.
    Report {
        /// The files that `run` wrote.
        #[arg(required = true)]
        results: Vec<PathBuf>,
    },
}

fn shard(text: &str) -> Result<(usize, usize), String> {
    let parse = || -> Option<(usize, usize)> {
        let (part, parts) = text.split_once('/')?;
        Some((part.parse().ok()?, parts.parse().ok()?))
    };
    parse()
        .filter(|(part, parts)| (1..=*parts).contains(part))
        .ok_or_else(|| "expected a part and how many there are, such as 1/8".to_owned())
}

#[expect(clippy::print_stderr, reason = "this is a command-line tool")]
fn say(text: &str) {
    eprintln!("{text}");
}

#[expect(clippy::print_stdout, reason = "this is a command-line tool")]
fn show(text: &str) {
    println!("{text}");
}

fn main() -> ExitCode {
    match run(&Arguments::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            say(&format!("error: {error}"));
            ExitCode::from(2)
        }
    }
}

/// Returns whether every test ended as expected.
fn run(arguments: &Arguments) -> io::Result<bool> {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let repository = fs::canonicalize(repository)?;
    let own = repository.join("tests/test262");
    let target = repository.join("target/test262");
    let checkout = checkout(&own, &target)?;
    let mut found = Results::new();
    match &arguments.command {
        Task::Run {
            filters,
            every,
            shard,
            jobs,
            results,
        } => {
            let mut tests = suite::discover(&checkout, filters)?;
            let (part, parts) = shard.unwrap_or((1, 1));
            tests = tests
                .into_iter()
                .step_by((*every).max(1))
                .skip(part - 1)
                .step_by(parts)
                .collect();
            let suite = Suite {
                runtime: Runtime::build(&repository, &target.join("runtime"))?,
                harness: Harness::of(&checkout)?,
                unimplemented: unimplemented(&own)?,
                scratch: target.join("programs"),
                checkout: checkout.clone(),
            };
            // Panics of the compiler are results.
            std::panic::set_hook(Box::new(|_| {}));
            let threads = std::thread::available_parallelism()?.get();
            say(&format!("running {} tests", tests.len()));
            found = suite.run(&tests, jobs.unwrap_or(threads))?;
            records::write_results(results, &found)?;
        }
        Task::Report { results } => {
            for path in results {
                records::read_results(path, &mut found)?;
            }
        }
    }
    show(&records::summary(&found));
    let directory = own.join("failures");
    let mut expectations = Expectations::read(&directory)?;
    if arguments.update {
        let all = BTreeSet::from_iter(suite::discover(&checkout, &[])?);
        expectations.update(&found, &all);
        expectations.write(&directory, |test| {
            let source = fs::read_to_string(checkout.join("test").join(test))?;
            Ok(Variant::of(&Metadata::of(&source)))
        })?;
        return Ok(true);
    }
    Ok(compare(&found, &expectations))
}

/// Tells of tests that ended otherwise than expected. Returns whether none failed that should pass.
fn compare(results: &Results, expectations: &Expectations) -> bool {
    let mut failed = Vec::new();
    let mut fixed = Vec::new();
    for (run @ (test, variant), failure) in results {
        let name = format!("{test} ({})", variant.name());
        match failure {
            Some(failure) if failure.kind == suite::Kind::Unimplemented => {}
            Some(failure) if !expectations.has(run) => {
                failed.push(format!(
                    "{name}: {}: {}",
                    failure.kind.name(),
                    failure.detail
                ));
            }
            None if expectations.has(run) => fixed.push(name),
            _ => {}
        }
    }
    for (title, list) in [
        ("pass and were expected to fail", &fixed),
        ("fail and were expected to pass", &failed),
    ] {
        if !list.is_empty() {
            show(&format!(
                "\n{} {title}:\n- {}",
                list.len(),
                list.join("\n- ")
            ));
        }
    }
    if !fixed.is_empty() || !failed.is_empty() {
        show("\nRun the same with `--update` to record this.");
    }
    failed.is_empty()
}

/// The features that `unimplemented.txt` lists.
fn unimplemented(own: &Path) -> io::Result<BTreeSet<String>> {
    let text = fs::read_to_string(own.join("unimplemented.txt"))?;
    let lines = text.lines().map(str::trim);
    Ok(lines
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect())
}

/// Fetches the revision of Test262 that `REVISION` names, unless it is already there.
fn checkout(own: &Path, target: &Path) -> io::Result<PathBuf> {
    let revision = fs::read_to_string(own.join("REVISION"))?;
    let revision = revision.trim();
    let directory = target.join("checkout");
    fs::create_dir_all(&directory)?;
    let done = directory.join(".git/trioxide-revision");
    if fs::read_to_string(&done).is_ok_and(|it| it == revision) {
        return Ok(directory);
    }
    say(&format!("fetching Test262 at {revision}"));
    let commands: [&[&str]; 3] = [
        &["init", "--quiet"],
        &[
            "fetch",
            "--quiet",
            "--depth=1",
            "https://github.com/tc39/test262",
            revision,
        ],
        &["checkout", "--quiet", "--force", "FETCH_HEAD"],
    ];
    for arguments in commands {
        let status = Command::new("git")
            // Some tests are about line endings.
            .args(["-c", "core.autocrlf=false"])
            .args(arguments)
            .current_dir(&directory)
            .status()?;
        if !status.success() {
            return Err(io::Error::other("Test262 can't be fetched"));
        }
    }
    // Its tests' modules have the extension that depends on this.
    fs::write(
        directory.join("test/package.json"),
        "{ \"type\": \"module\" }\n",
    )?;
    fs::write(done, revision)?;
    Ok(directory)
}

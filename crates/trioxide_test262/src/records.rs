//! What is known about the tests: files of failures that are expected, and of results.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs, io,
    path::Path,
};

use crate::{
    program::Variant,
    suite::{Failure, Kind, Results, Run},
};

/// The runs that are known to fail.
///
/// They are in a file for each area, such as `built-ins/Array.txt`. Each line has a test's path
/// after that, the ways of running it that fail if others don't, and why.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Expectations {
    failures: BTreeMap<Run, String>,
}

const START: &str = "# Written by `trioxide_test262 --update`: tests that fail, how they are run if \
                     only that way fails, and why.\n";

/// The part of the suite that a test is in: its first two directories.
pub fn area(test: &str) -> &str {
    let mut slashes = test.match_indices('/').map(|(index, _)| index);
    match (slashes.next(), slashes.next()) {
        (_, Some(end)) | (Some(end), None) => &test[..end],
        (None, _) => "",
    }
}

/// Why a run fails, in the words of the files. What a program said about it isn't there, since
/// that changes with the test.
fn reason(failure: &Failure) -> String {
    match failure.kind {
        Kind::Unsupported => format!("unsupported: {}", failure.detail),
        kind => kind.name().to_owned(),
    }
}

impl Expectations {
    pub fn read(directory: &Path) -> io::Result<Self> {
        let mut own = Self::default();
        if directory.exists() {
            own.visit(directory, directory)?;
        }
        Ok(own)
    }

    fn visit(&mut self, root: &Path, directory: &Path) -> io::Result<()> {
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if path.is_dir() {
                self.visit(root, &path)?;
                continue;
            }
            let area = path.with_extension("");
            let area = area.strip_prefix(root).unwrap_or(&area);
            self.parse(&area.to_string_lossy().replace('\\', "/"), &path)?;
        }
        Ok(())
    }

    fn parse(&mut self, area: &str, file: &Path) -> io::Result<()> {
        for line in fs::read_to_string(file)?.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let wrong = || io::Error::other(format!("{}: can't read {line:?}", file.display()));
            let (test, reason) = line.split_once(" | ").ok_or_else(wrong)?;
            let (test, variant) = match test.split_once(' ') {
                Some((test, variant)) => {
                    let variant = Variant::from_name(variant).ok_or_else(wrong)?;
                    (test, Some(variant))
                }
                None => (test, None),
            };
            let variants = match variant {
                Some(variant) => vec![variant],
                None => vec![Variant::Module, Variant::Sloppy, Variant::Strict],
            };
            for variant in variants {
                let run = (format!("{area}/{test}"), variant);
                self.failures.insert(run, reason.to_owned());
            }
        }
        Ok(())
    }

    /// Takes over what a run of the suite found out about the tests it ran, and forgets tests that
    /// are no longer in `tests`.
    pub fn update(&mut self, results: &Results, tests: &BTreeSet<String>) {
        self.failures.retain(|(test, _), _| tests.contains(test));
        // Lines for every way of running a test stand for ways that it doesn't ask for, too.
        let ran: BTreeSet<&String> = results.keys().map(|(test, _)| test).collect();
        self.failures.retain(|(test, _), _| !ran.contains(test));
        for (run, failure) in results {
            if let Some(failure) = failure
                && failure.kind != Kind::Unimplemented
            {
                self.failures.insert(run.clone(), reason(failure));
            }
        }
    }

    /// Writes the files. `variants` are the ways that a test asks to be run.
    pub fn write(
        &self,
        directory: &Path,
        variants: impl Fn(&str) -> io::Result<&'static [Variant]>,
    ) -> io::Result<()> {
        let mut tests: BTreeMap<&str, Vec<(Variant, &str)>> = BTreeMap::new();
        for ((test, variant), reason) in &self.failures {
            tests.entry(test).or_default().push((*variant, reason));
        }
        let mut files: BTreeMap<&str, String> = BTreeMap::new();
        for (test, mut failures) in tests {
            let asked = variants(test)?;
            failures.retain(|(variant, _)| asked.contains(variant));
            if failures.is_empty() {
                continue;
            }
            let area = area(test);
            let name = &test[area.len() + 1..];
            let text = files.entry(area).or_insert_with(|| START.to_owned());
            let is_same = failures.iter().all(|(_, reason)| *reason == failures[0].1);
            if failures.len() == asked.len() && is_same {
                let _ = writeln!(text, "{name} | {}", failures[0].1);
            } else {
                for (variant, reason) in failures {
                    let _ = writeln!(text, "{name} {} | {reason}", variant.name());
                }
            }
        }
        if directory.exists() {
            fs::remove_dir_all(directory)?;
        }
        for (area, text) in files {
            let path = directory.join(format!("{area}.txt"));
            fs::create_dir_all(path.parent().unwrap_or(directory))?;
            fs::write(path, text)?;
        }
        Ok(())
    }

    pub fn has(&self, run: &Run) -> bool {
        self.failures.contains_key(run)
    }
}

/// Writes results so that [`read_results`] can read them: runs of the parts of the suite are put
/// together that way.
pub fn write_results(path: &Path, results: &Results) -> io::Result<()> {
    let mut text = String::new();
    for ((test, variant), failure) in results {
        let _ = match failure {
            None => writeln!(text, "{test}\t{}\tpass", variant.name()),
            Some(failure) => writeln!(
                text,
                "{test}\t{}\t{}\t{}",
                variant.name(),
                failure.kind.name(),
                failure.detail
            ),
        };
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text)
}

/// Adds the results in a file.
pub fn read_results(path: &Path, results: &mut Results) -> io::Result<()> {
    for line in fs::read_to_string(path)?.lines() {
        let wrong = || io::Error::other(format!("{}: can't read {line:?}", path.display()));
        let mut fields = line.splitn(4, '\t');
        let mut field = || fields.next().ok_or_else(wrong);
        let test = field()?.to_owned();
        let variant = Variant::from_name(field()?).ok_or_else(wrong)?;
        let failure = match field()? {
            "pass" => None,
            kind => Some(Failure {
                kind: Kind::from_name(kind).ok_or_else(wrong)?,
                detail: field()?.to_owned(),
            }),
        };
        results.insert((test, variant), failure);
    }
    Ok(())
}

/// A table of how many runs pass, and why the others don't.
pub fn summary(results: &Results) -> String {
    let mut areas: BTreeMap<&str, [usize; Kind::ALL.len() + 1]> = BTreeMap::new();
    for ((test, _), failure) in results {
        // The directories in `built-ins` are too many for a table.
        let area = area(test);
        let area = match area.split_once('/') {
            Some((group @ ("built-ins" | "intl402"), _)) => group,
            _ => area,
        };
        let place = failure.as_ref().map_or(0, |it| {
            1 + Kind::ALL
                .iter()
                .position(|kind| *kind == it.kind)
                .unwrap_or(0)
        });
        for area in [area, "all"] {
            areas.entry(area).or_default()[place] += 1;
        }
    }
    let mut text = String::from("| | runs | pass | |");
    let mut rule = String::from("\n|---|---:|---:|---:|");
    for kind in Kind::ALL {
        let _ = write!(text, " {} |", kind.name());
        rule.push_str("---:|");
    }
    text.push_str(&rule);
    let all = areas.remove_entry("all");
    for (area, counts) in all.into_iter().chain(areas) {
        let total: usize = counts.iter().sum();
        // Rounded down, so that only what passes everywhere has 100%.
        let share = counts[0] * 1000 / total;
        let _ = write!(
            text,
            "\n| {area} | {total} | {} | {}.{}% |",
            counts[0],
            share / 10,
            share % 10
        );
        for count in &counts[1..] {
            let _ = match count {
                0 => write!(text, " |"),
                count => write!(text, " {count} |"),
            };
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_read_as_they_were_written() {
        let failure = |kind| {
            Some(Failure {
                kind,
                detail: "eval".to_owned(),
            })
        };
        let run = |test: &str, variant| (test.to_owned(), variant);
        let results = Results::from([
            (run("harness/a.js", Variant::Sloppy), failure(Kind::Wrong)),
            (run("harness/a.js", Variant::Strict), None),
            (run("a/b/c/d.js", Variant::Sloppy), failure(Kind::Rust)),
            (run("a/b/c/d.js", Variant::Strict), failure(Kind::Rust)),
            (run("a/b/e.js", Variant::Module), failure(Kind::Unsupported)),
        ]);
        let tests = results.keys().map(|(test, _)| test.clone()).collect();
        let mut written = Expectations::default();
        written.update(&results, &tests);
        let directory = std::env::temp_dir().join(format!("test262-{}", std::process::id()));
        written
            .write(&directory, |test| {
                Ok(match test {
                    "a/b/e.js" => &[Variant::Module],
                    _ => &[Variant::Sloppy, Variant::Strict],
                })
            })
            .unwrap();
        let read = Expectations::read(&directory);
        fs::remove_dir_all(&directory).unwrap();
        let read = read.unwrap();
        for (run, failure) in &results {
            assert_eq!(read.has(run), failure.is_some(), "{run:?}");
        }
    }

    #[test]
    fn areas_are_two_directories() {
        assert_eq!(area("built-ins/Array/from/a.js"), "built-ins/Array");
        assert_eq!(area("harness/a.js"), "harness");
    }
}

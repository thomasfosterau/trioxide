//! `fs.glob`: the files whose paths match patterns.

use std::{collections::HashSet, path::PathBuf};

use trioxide_ecma::{self as js, Call, Completion, JsString, Object, Value};

use super::{
    failure::Failure,
    operation::{Way, at, at_once, call},
    stats::{DIRECTORY_ENTRY, LINK_ENTRY, Stats, dirent},
};
use crate::{
    errors::{check_function, check_object, check_string, invalid_type},
    file_url,
    glob::{self, Globs, Part},
    path as paths,
};

/// Something that was found.
#[derive(Debug, Clone)]
struct Entry {
    name: String,
    kind: u32,
    /// The directory it is in.
    parent: String,
}

impl Entry {
    fn value(&self) -> Object {
        dirent(
            self.name.as_str().into(),
            self.kind,
            &self.parent.as_str().into(),
        )
    }

    fn is_directory(&self) -> bool {
        self.kind == DIRECTORY_ENTRY
    }
}

/// A directory to look in, with the places in a pattern that got there.
struct Place {
    path: String,
    entry: Option<Entry>,
    pattern: usize,
    places: Vec<usize>,
}

struct Finder {
    way: Way,
    root: Value,
    excludes: Option<Value>,
    excluded: Vec<Globs>,
    is_typed: bool,
    patterns: Vec<Vec<Part>>,
    /// The paths found already, and what was looked for in each directory already.
    found: HashSet<String>,
    seen: HashSet<(String, usize, usize)>,
    queue: Vec<Place>,
    results: Vec<Value>,
}

fn is_in_place(part: &Part) -> bool {
    matches!(part, Part::Name(name) if matches!(name.as_str(), "" | "." | ".."))
}

fn is_globstar(part: Option<&Part>) -> bool {
    matches!(part, Some(Part::Globstar))
}

fn join(one: &str, other: &str) -> String {
    paths::joined(&[one.into(), other.into()]).to_string()
}

impl Finder {
    fn new(pattern: &Value, options: &Value, way: Way) -> Completion<Self> {
        let get = |name: &str| {
            if options.is_undefined() {
                Ok(Value::Undefined)
            } else {
                crate::common::get(options, name)
            }
        };
        if !options.is_undefined() {
            check_object(options, "options")?;
        }
        let cwd = get("cwd")?;
        let root = if file_url::is_url(&cwd)? {
            file_url::path_of(&cwd)?
        } else if cwd.is_nullish() {
            ".".into()
        } else {
            cwd
        };
        let exclude = get("exclude")?;
        let is_typed = js::to_boolean(&get("withFileTypes")?);
        let mut own = Self {
            way,
            root,
            excludes: None,
            excluded: Vec::new(),
            is_typed,
            patterns: Vec::new(),
            found: HashSet::new(),
            seen: HashSet::new(),
            queue: Vec::new(),
            results: Vec::new(),
        };
        if js::is_array(&exclude)? {
            let all = js::create_list_from_array_like(&exclude)?;
            for (index, one) in all.iter().enumerate() {
                check_string(one, &format!("options.exclude[{index}]"))?;
            }
            for one in all {
                let full = paths::resolved(&[own.root.clone(), one])?.to_string();
                own.excluded.push(glob::parse(&full, cfg!(windows))?);
            }
        } else if crate::common::is_function(&exclude) {
            own.excludes = Some(exclude);
        } else if !exclude.is_nullish() {
            let expected = "of type function or string[]";
            return Err(invalid_type("options.exclude", expected, &exclude));
        }
        let patterns = match pattern {
            Value::Object(object) if !object.is_callable() => {
                if !js::is_array(pattern)? {
                    return Err(invalid_type("patterns", "an instance of Array", pattern));
                }
                let all = js::create_list_from_array_like(pattern)?;
                for (index, one) in all.iter().enumerate() {
                    check_string(one, &format!("patterns[{index}]"))?;
                }
                all
            }
            Value::Null => {
                return Err(invalid_type("patterns", "an instance of Array", pattern));
            }
            _ => {
                check_string(pattern, "patterns")?;
                vec![pattern.clone()]
            }
        };
        for pattern in patterns {
            let text = js::to_string(&pattern)?.to_string();
            own.patterns.extend(glob::parse(&text, cfg!(windows))?.0);
        }
        Ok(own)
    }

    fn full(&self, path: &str) -> Completion<JsString> {
        paths::resolved(&[self.root.clone(), path.into()])
    }

    fn is_excluded(&self, path: &str) -> Completion<bool> {
        if self.excluded.is_empty() {
            return Ok(false);
        }
        let full = self.full(path)?.to_string();
        let inside = format!("{full}/");
        let mut all = self.excluded.iter();
        Ok(all.any(|own| own.matches(&full) || own.matches(&inside)))
    }

    /// Whether the program's function leaves something out.
    fn is_refused(&self, entry: Option<&Entry>, name: &str) -> Completion<bool> {
        let Some(excludes) = &self.excludes else {
            return Ok(false);
        };
        let argument = if self.is_typed {
            entry.map_or(Value::Undefined, |entry| entry.value().into())
        } else {
            name.into()
        };
        Ok(js::to_boolean(&call(excludes, &[argument])?))
    }

    /// What there is at a path.
    async fn look(&self, path: &str) -> Completion<Option<Entry>> {
        let full = self.full(path)?;
        let own = PathBuf::from(full.to_string());
        let kind = self
            .way
            .work(move || {
                let found = std::fs::symlink_metadata(&own).ok()?;
                Some(Stats::of(&found).entry_kind())
            })
            .await;
        Ok(kind.map(|kind| {
            let (parent, name) = paths::split(&full);
            Entry { name, kind, parent }
        }))
    }

    async fn list(&self, path: &str) -> Completion<Vec<Entry>> {
        let full = self.full(path)?.to_string();
        let own = PathBuf::from(&full);
        let found = self
            .way
            .work(move || super::entries::scan(&own, true, super::entries::Order::Only))
            .await;
        let found = found.unwrap_or_else(|_: Failure| super::entries::Entries::default());
        let names = found.names.into_iter().zip(found.kinds);
        Ok(names
            .map(|(name, kind)| Entry {
                name: name.to_string_lossy().into_owned(),
                kind,
                parent: full.clone(),
            })
            .collect())
    }

    async fn add(&mut self, path: String, entry: Option<&Entry>) -> Completion<()> {
        if self.found.contains(&path) || self.is_excluded(&path)? {
            return Ok(());
        }
        if self.is_typed {
            let looked;
            let entry = if entry.is_some() {
                entry
            } else {
                looked = self.look(&path).await?;
                looked.as_ref()
            };
            if let Some(entry) = entry {
                self.results.push(entry.value().into());
            }
        } else {
            self.results.push(path.as_str().into());
        }
        self.found.insert(path);
        Ok(())
    }

    fn enter(&self, directories: &mut Vec<Place>, place: Place) -> Completion<()> {
        if !self.is_excluded(&place.path)? && !self.is_refused(place.entry.as_ref(), &place.path)? {
            directories.push(place);
        }
        Ok(())
    }

    async fn start(&mut self) -> Completion<()> {
        let entry = if self.is_typed {
            self.look(".").await?
        } else {
            None
        };
        self.queue = (0..self.patterns.len())
            .rev()
            .map(|pattern| Place {
                path: ".".to_owned(),
                entry: entry.clone(),
                pattern,
                places: vec![0],
            })
            .collect();
        Ok(())
    }

    /// Looks in the next directory. Returns whether there was one.
    async fn step(&mut self) -> Completion<bool> {
        let Some(place) = self.queue.pop() else {
            return Ok(false);
        };
        // The patterns stay as they are, but the rest changes.
        let patterns = std::mem::take(&mut self.patterns);
        let mut directories = Vec::new();
        let result = self.search(place, &patterns, &mut directories).await;
        self.patterns = patterns;
        result?;
        self.queue.append(&mut directories);
        Ok(true)
    }

    /// Looks in a directory for what each place of the pattern wants next.
    async fn search(
        &mut self,
        place: Place,
        patterns: &[Vec<Part>],
        directories: &mut Vec<Place>,
    ) -> Completion<()> {
        let Place {
            path,
            entry,
            pattern,
            places,
        } = place;
        let parts = &patterns[pattern];
        let last = parts.len() - 1;
        let mut wanted: Vec<usize> = Vec::new();
        let mut waiting = std::collections::VecDeque::from(places);
        while let Some(at) = waiting.pop_front() {
            if !self.seen.insert((path.clone(), pattern, at)) {
                continue;
            }
            let part = &parts[at];
            let name = match part {
                Part::Name(name) => Some(name.as_str()),
                _ => None,
            };
            if is_globstar(Some(part)) {
                wanted.push(at);
                // It also stands for no directory at all.
                if at == last {
                    let is_here = matches!(&parts[0], Part::Name(name) if name == ".");
                    if path != "." || is_here || last == 0 {
                        self.add(path.clone(), entry.as_ref()).await?;
                    }
                } else if is_globstar(parts.get(at + 1)) || is_in_place(&parts[at + 1]) {
                    waiting.push_back(at + 1);
                }
            } else if name == Some("") && at == last && last > 0 {
                let own = if path == "/" {
                    path.clone()
                } else {
                    join(&path, "")
                };
                self.add(own, entry.as_ref()).await?;
            } else if let Some(name) = name.filter(|_| is_in_place(part)) {
                // By themselves they find nothing.
                if last == 0 {
                    continue;
                }
                let own = if name.is_empty() {
                    "/".to_owned()
                } else {
                    join(&path, name)
                };
                if at == last {
                    if let Some(there) = self.look(&own).await? {
                        self.add(own, Some(&there)).await?;
                    }
                } else if name == "." {
                    waiting.push_back(at + 1);
                } else {
                    let there = if self.excludes.is_some() && self.is_typed {
                        self.look(&own).await?
                    } else {
                        None
                    };
                    let place = Place {
                        path: own,
                        entry: there,
                        pattern,
                        places: vec![at + 1],
                    };
                    self.enter(directories, place)?;
                }
            } else {
                wanted.push(at);
            }
        }
        let entries = match (&wanted[..], wanted.first().map(|&at| &parts[at])) {
            ([], _) => return Ok(()),
            ([_], Some(Part::Name(name))) => {
                self.look(&join(&path, name)).await?.into_iter().collect()
            }
            _ => self.list(&path).await?,
        };
        for own in entries {
            let mut next: Vec<usize> = Vec::new();
            let own_path = join(&path, &own.name);
            for &at in &wanted {
                for found in self.advance(parts, at, &own)? {
                    if found > last {
                        self.add(own_path.clone(), Some(&own)).await?;
                    } else if !next.contains(&found) {
                        next.push(found);
                    }
                }
            }
            if !next.is_empty() {
                let place = Place {
                    path: own_path,
                    entry: Some(own),
                    pattern,
                    places: next,
                };
                self.enter(directories, place)?;
            }
        }
        Ok(())
    }

    /// The places that a pattern is at after an entry of a directory.
    fn advance(&self, parts: &[Part], at: usize, entry: &Entry) -> Completion<Vec<usize>> {
        let part = &parts[at];
        let last = parts.len() - 1;
        let is_directory = entry.is_directory();
        if !is_globstar(Some(part)) {
            if !part.matches(&entry.name) {
                return Ok(Vec::new());
            }
            if at == last {
                return Ok(vec![last + 1]);
            }
            // Only what names a link follows it.
            let is_followed = matches!(part, Part::Name(_)) && entry.kind == LINK_ENTRY;
            return Ok(if is_directory || is_followed {
                vec![at + 1]
            } else {
                Vec::new()
            });
        }
        let is_wanted = parts
            .get(at + 1)
            .is_some_and(|next| !is_in_place(next) && next.matches(&entry.name));
        if entry.name.starts_with('.') && !is_wanted {
            return Ok(Vec::new());
        }
        if self.is_refused(Some(entry), &entry.name)? {
            return Ok(Vec::new());
        }
        let mut places = if is_directory { vec![at] } else { Vec::new() };
        if at == last {
            places.push(last + 1);
        } else if is_wanted {
            places.extend(self.advance(parts, at + 1, entry)?);
        }
        Ok(places)
    }

    /// Everything there is to find.
    async fn all(mut self) -> Completion {
        self.start().await?;
        while self.step().await? {}
        Ok(js::create_array_from_list(self.results).into())
    }
}

pub(super) fn glob_sync(call: &Call<'_>) -> Completion {
    at_once(Finder::new(call.borrowed(0), call.borrowed(1), Way::Now)?.all())
}

/// `glob(pattern, options, callback)`.
pub(super) fn glob(call: &Call<'_>) -> Completion {
    let (options, callback) = match call.arguments {
        [_, callback] => (&Value::Undefined, callback),
        given => (at(given, 1), at(given, 2)),
    };
    check_function(callback, "cb")?;
    let (pattern, options, callback) = (call.argument(0), options.clone(), callback.clone());
    js::async_function_start(|own| async move {
        let found = match Finder::new(&pattern, &options, Way::Later(own)) {
            Ok(finder) => finder.all().await,
            Err(error) => Err(error),
        };
        // Out of the promise, so that what the callback throws isn't a rejection.
        js::next_tick(move || match found {
            Ok(found) => self::call(&callback, &[Value::Null, found]),
            Err(error) => self::call(&callback, &[error.into_value()]),
        });
        Ok(Value::Undefined)
    })?;
    Ok(Value::Undefined)
}

/// The one of `node:fs/promises`, an async generator.
pub(super) fn glob_generator(call: &Call<'_>) -> Completion {
    let (pattern, options) = (call.argument(0), call.argument(1));
    js::async_generator(|own| async move {
        let mut finder = Finder::new(&pattern, &options, Way::Later(own.clone()))?;
        finder.start().await?;
        while finder.step().await? {
            for found in std::mem::take(&mut finder.results) {
                own.async_yield_value(found).await?;
            }
        }
        Ok(Value::Undefined)
    })
}

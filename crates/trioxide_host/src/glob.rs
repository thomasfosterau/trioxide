//! `native:glob`: patterns of paths, as `fs.glob` and `path.matchesGlob` have them. They are those
//! of minimatch, with the options that Node gives it.

use std::rc::Rc;

use trioxide_ecma::{self as js, Call, Completion, JsString, RegExp, Value};

/// A part of a pattern, between slashes.
#[derive(Debug)]
enum Part {
    /// `**`.
    Globstar,
    Name(String),
    /// What the names it matches match.
    Names(Rc<RegExp>),
}

/// The patterns that one with braces stands for.
#[derive(Debug)]
pub(crate) struct Globs(Vec<Vec<Part>>);

/// What a class such as `[:alpha:]` has, in a regular expression.
fn class_named(name: &str) -> Option<&'static str> {
    Some(match name {
        "alnum" => r"\p{L}\p{Nl}\p{Nd}",
        "alpha" => r"\p{L}\p{Nl}",
        "ascii" => r"\x00-\x7f",
        "blank" => r"\p{Zs}\t",
        "cntrl" => r"\p{Cc}",
        "digit" => r"\p{Nd}",
        "graph" => r"\x21-\x7e",
        "lower" => r"\p{Ll}",
        "print" => r"\x20-\x7e",
        "punct" => r"\p{P}",
        "space" => r"\p{Z}\t\r\n\v\f",
        "upper" => r"\p{Lu}",
        "word" => r"\p{L}\p{Nl}\p{Nd}\p{Pc}",
        "xdigit" => "A-Fa-f0-9",
        _ => return None,
    })
}

/// Where the bracket that opens at `start` closes.
fn closing(text: &[char], start: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0;
    for (index, &c) in text.iter().enumerate().skip(start) {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

/// The parts of a text between separators that aren't in brackets.
fn split_outside(text: &[char], separator: char, open: char, close: char) -> Vec<&[char]> {
    let mut depth = 0;
    text.split(|&c| {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
        }
        c == separator && depth == 0
    })
    .collect()
}

/// What `1..3`, `a..e` or `01..10..3` stands for.
fn range(text: &[char]) -> Option<Vec<Vec<char>>> {
    let text: String = text.iter().collect();
    let mut parts = text.split("..");
    let (first, last, by) = (parts.next()?, parts.next()?, parts.next());
    let integer = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        let is_integer = !digits.is_empty() && digits.bytes().all(|it| it.is_ascii_digit());
        is_integer.then(|| text.parse::<i64>().ok()).flatten()
    };
    let letter = |text: &str| match text.as_bytes() {
        [byte] if byte.is_ascii_alphabetic() => Some(i64::from(*byte)),
        _ => None,
    };
    if parts.next().is_some() {
        return None;
    }
    let step = by.map_or(Some(1), integer)?.abs().max(1);
    let (is_numeric, from, to) = match (integer(first), integer(last)) {
        (Some(from), Some(to)) => (true, from, to),
        _ => (false, letter(first)?, letter(last)?),
    };
    let is_padded = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        digits.len() > 1 && digits.starts_with('0')
    };
    let width = if is_padded(first) || is_padded(last) {
        first.len().max(last.len())
    } else {
        0
    };
    let mut items = Vec::new();
    let mut passed = 0;
    while passed <= (to - from).abs() {
        let value = if from <= to {
            from + passed
        } else {
            from - passed
        };
        items.push(if is_numeric {
            // The width counts the sign.
            format!("{value:0width$}").chars().collect()
        } else {
            vec![u8::try_from(value).map_or('?', char::from)]
        });
        passed += step;
    }
    Some(items)
}

/// The patterns without the braces of `{a,b}` and `{1..3}`.
fn expand(pattern: &[char]) -> Vec<Vec<char>> {
    for start in 0..pattern.len() {
        if pattern[start] != '{' || start > 0 && pattern[start - 1] == '$' {
            continue;
        }
        let Some(end) = closing(pattern, start, '{', '}') else {
            continue;
        };
        let (before, inner) = (&pattern[..start], &pattern[start + 1..end]);
        let items = split_outside(inner, ',', '{', '}');
        let all = if items.len() > 1 {
            Some(items.into_iter().flat_map(expand).collect())
        } else {
            range(inner)
        };
        let has_braces = all.is_none();
        // Only what is in them may have more.
        let all: Vec<Vec<char>> = all.unwrap_or_else(|| expand(inner));
        let rest = expand(&pattern[end + 1..]);
        let (open, close): (&[char], &[char]) = if has_braces {
            (&['{'], &['}'])
        } else {
            (&[], &[])
        };
        return all
            .iter()
            .flat_map(|own| {
                rest.iter()
                    .map(move |after| [before, open, own, close, after].concat())
            })
            .collect();
    }
    vec![pattern.to_vec()]
}

fn escape(c: char, out: &mut String) {
    if r"\^$.*+?()[]{}|/".contains(c) {
        out.push('\\');
    }
    out.push(c);
}

fn escape_in_class(c: char, out: &mut String) {
    if c == '-' {
        out.push('\\');
    }
    escape(c, out);
}

/// The source for `[…]` at `start`, and where that ends.
fn bracket(text: &[char], start: usize) -> Option<(String, usize)> {
    let mut at = start + 1;
    let is_negated = matches!(text.get(at), Some('!' | '^'));
    if is_negated {
        at += 1;
    }
    let mut source = String::new();
    let mut is_first = true;
    while at < text.len() {
        if text[at] == ']' && !is_first {
            // One that can't match anything matches nothing.
            if source.is_empty() {
                return Some(("(?!)".to_owned(), at + 1));
            }
            let sign = if is_negated { "^" } else { "" };
            return Some((format!("[{sign}{source}]"), at + 1));
        }
        is_first = false;
        if text[at..].starts_with(&['[', ':']) {
            let name = text[at + 2..].iter();
            let name: String = name
                .take_while(|it| it.is_ascii_alphanumeric() || **it == '_')
                .collect();
            let end = at + 2 + name.len();
            if text[end..].starts_with(&[':', ']'])
                && let Some(class) = class_named(&name)
            {
                source += class;
                at = end + 2;
                continue;
            }
        }
        let from = text[at];
        at += 1;
        if text.get(at) == Some(&'-') && text.get(at + 1).is_some_and(|to| *to != ']') {
            let to = text[at + 1];
            at += 2;
            if from <= to {
                escape_in_class(from, &mut source);
                source.push('-');
                escape_in_class(to, &mut source);
            }
        } else {
            escape_in_class(from, &mut source);
        }
    }
    None
}

/// The source of a regular expression. What starts a name doesn't match a dot unless it is one.
fn source_of(text: &[char], is_start: bool, after: &str) -> String {
    let mut source = String::new();
    let guard = |source: &str| {
        if is_start && source.is_empty() {
            r"(?!\.)"
        } else {
            ""
        }
    };
    let mut at = 0;
    while at < text.len() {
        let c = text[at];
        let is_group = "?*+@!".contains(c)
            && text.get(at + 1) == Some(&'(')
            && text.get(at + 2).is_some_and(|it| *it != ')');
        if let Some(end) = is_group.then(|| closing(text, at + 1, '(', ')')).flatten() {
            let is_first = is_start && source.is_empty();
            let rest = source_of(&text[end + 1..], false, after);
            let following = format!("{rest}{after}");
            let any: Vec<String> = split_outside(&text[at + 2..end], '|', '(', ')')
                .into_iter()
                .map(|item| source_of(item, is_first && c != '!', &following))
                .collect();
            let any = any.join("|");
            if c == '!' {
                let guard = guard(&source);
                return format!("{source}{guard}(?:(?!(?:{any}){following})[^/]*?){rest}");
            }
            let count = if c == '@' {
                String::new()
            } else {
                c.to_string()
            };
            return format!("{source}(?:{any}){count}{rest}");
        }
        match c {
            '*' => {
                while text.get(at) == Some(&'*') {
                    at += 1;
                }
                // A name has at least one letter.
                let any = if is_start && source.is_empty() && at == text.len() {
                    "[^/]+?"
                } else {
                    "[^/]*?"
                };
                source = format!("{source}{}{any}", guard(&source));
                continue;
            }
            '?' => source = format!("{source}{}[^/]", guard(&source)),
            '[' if let Some((class, end)) = bracket(text, at) => {
                // A dot in brackets is one that a pattern asks for.
                let guard = if class == r"[\.]" { "" } else { guard(&source) };
                source = format!("{source}{guard}{class}");
                at = end;
                continue;
            }
            c => escape(c, &mut source),
        }
        at += 1;
    }
    source
}

/// Whether a part matches more than itself.
fn has_magic(text: &str) -> bool {
    let has_pair = |start: usize, close: char| text[start..].contains(close);
    text.char_indices().any(|(at, c)| match c {
        '*' | '?' => true,
        '+' | '@' | '!' => text[at + 1..].starts_with('(') && has_pair(at + 2, ')'),
        '[' => has_pair(at + 1, ']'),
        _ => false,
    })
}

/// Leaves out what doesn't matter in a path or a pattern: `a/./b`, `a//b` and `a/../b`.
fn simplify<'t>(parts: &[&'t str]) -> Vec<&'t str> {
    let mut own: Vec<&str> = Vec::with_capacity(parts.len());
    for (index, &part) in parts.iter().enumerate() {
        let is_inner = index > 0 && index + 1 < parts.len();
        let is_root = index == 1 && own.first() == Some(&"");
        if is_inner && (part == "." || part.is_empty() && !is_root) {
            continue;
        }
        let is_undone = own
            .last()
            .is_some_and(|last| !matches!(*last, "" | "." | ".." | "**"));
        if part == ".." && is_undone {
            own.pop();
            // `a/../**` finds nothing outside of where it starts.
            if own.is_empty() && parts.get(index + 1) == Some(&"**") {
                own.push(".");
            }
        } else {
            own.push(part);
        }
    }
    if own[..] == [".", "."] || own[..] == [".", ""] {
        own.pop();
    }
    if own.is_empty() {
        own.push("");
    }
    own
}

/// The parts of each of the patterns that one stands for.
pub(crate) fn parse(pattern: &str, is_windows: bool) -> Completion<Globs> {
    if pattern.is_empty() {
        return Ok(Globs(vec![vec![Part::Name(String::new())]]));
    }
    let flags = if is_windows || cfg!(target_os = "macos") {
        "isu"
    } else {
        "su"
    };
    // As Node has it, no character escapes another.
    let units: Vec<char> = pattern.replace('\\', "/").chars().collect();
    let mut all: Vec<String> = Vec::new();
    for own in expand(&units) {
        let own = String::from_iter(own);
        if !all.contains(&own) {
            all.push(own);
        }
    }
    let globs = all.iter().map(|own| {
        let mut parts: Vec<&str> = own.split('/').collect();
        parts.dedup_by(|part, before| *part == "**" && *before == "**");
        let parts = simplify(&parts).into_iter().map(|part| {
            if part == "**" {
                return Ok(Part::Globstar);
            }
            if !has_magic(part) {
                return Ok(Part::Name(part.to_owned()));
            }
            let units: Vec<char> = part.chars().collect();
            let source = format!("^{}$", source_of(&units, true, "$"));
            js::regexp_literal(&source, flags, None).map(Part::Names)
        });
        parts.collect::<Completion<Vec<_>>>()
    });
    Ok(Globs(globs.collect::<Completion<_>>()?))
}

impl Part {
    fn matches(&self, name: &str) -> bool {
        match self {
            Self::Globstar => false,
            Self::Name(own) => own == name,
            Self::Names(regexp) => {
                name != "." && name != ".." && regexp.test(&JsString::from(name), false)
            }
        }
    }
}

fn matches_parts(names: &[&str], parts: &[Part]) -> bool {
    for (index, part) in parts.iter().enumerate() {
        if matches!(part, Part::Globstar) {
            let rest = &parts[index + 1..];
            let left = names.get(index..).unwrap_or(&[]);
            // It passes over no name that starts with a dot.
            let dot = left.iter().position(|name| name.starts_with('.'));
            if rest.is_empty() {
                return !left.is_empty() && dot.is_none();
            }
            let most = dot.unwrap_or(left.len());
            return (0..=most).any(|skipped| matches_parts(&left[skipped..], rest));
        }
        if !names.get(index).is_some_and(|name| part.matches(name)) {
            return false;
        }
    }
    // The path of a directory may end with a slash.
    matches!(&names[parts.len()..], [] | [""])
}

impl Globs {
    /// Whether a whole path matches one of these.
    pub(crate) fn matches(&self, path: &str) -> bool {
        let parts: Vec<&str> = path.split('/').collect();
        let names = simplify(&parts);
        self.0.iter().any(|parts| matches_parts(&names, parts))
    }
}

fn parse_arguments(call: &Call<'_>) -> Completion<Globs> {
    let pattern = crate::text(call, 0)?.to_string();
    parse(&pattern, cfg!(windows))
}

/// `parse_glob(pattern)`: the parts of each of the patterns that one stands for: strings, regular
/// expressions, and `null` for `**`.
pub fn parse_glob(call: &Call<'_>) -> Completion {
    let globs = parse_arguments(call)?;
    let globs = globs.0.into_iter().map(|parts| {
        let parts = parts.into_iter().map(|part| match part {
            Part::Globstar => Value::Null,
            Part::Name(name) => name.into(),
            Part::Names(regexp) => js::regexp_create(&regexp),
        });
        Value::from(js::create_array_from_list(parts))
    });
    Ok(js::create_array_from_list(globs).into())
}

/// `compile_glob(pattern)`: what `matches_glob` takes.
pub fn compile_glob(call: &Call<'_>) -> Completion {
    let globs = parse_arguments(call)?;
    Ok(js::host_object(&Value::Null, Box::new(globs)).into())
}

/// `matches_glob(path, compiled)`.
pub fn matches_glob(call: &Call<'_>) -> Completion {
    let path = crate::text(call, 0)?.to_string();
    let globs = js::host_data::<Globs>(call.borrowed(1));
    Ok(globs.is_some_and(|globs| globs.matches(&path)).into())
}

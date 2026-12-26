//! Writes patterns that `regress` reads differently from ECMA-262, or not at all, so that it reads
//! what they mean.

use regress::{Flags, Regex};

/// A pattern's code points.
type Points = Vec<u32>;

const BACKSLASH: u32 = b'\\' as u32;

/// What `\w` matches under `iu`, in a class.
const WORD: &str = r"0-9A-Z_a-z\u017f\u212a";
/// What `\W` matches under `iu`, in a class.
const NOT_WORD: &str = r"\0-\/:-@\[-\^`\{-\u017e\u0180-\u2129\u212b-\u{10ffff}";

/// The pattern for `regress`, if it has to be another. The points are code units without the flags
/// `u` and `v`. The error is what is wrong with the pattern.
pub(super) fn rewrite(points: &[u32], flags: &str) -> Result<Option<Points>, &'static str> {
    let is_unicode = flags.contains(['u', 'v']);
    let plain = plain_escapes(points, is_unicode);
    let points = plain.as_deref().unwrap_or(points);
    let has_sets = flags.contains('v');
    let folds = has_sets && flags.contains('i');
    let has = |text: &str| {
        let text: Points = text.chars().map(u32::from).collect();
        points.windows(text.len()).any(|it| it == text)
    };
    let has_names = has("(?<");
    let has_ends = is_unicode && (has("\\A") || has("\\z") || has("\\Z"));
    let has_words = is_unicode && !has_sets && flags.contains('i') && (has("\\w") || has("\\W"));
    if !has_names && !has_ends && !has_words && !(folds && (has("\\P") || has("["))) {
        return Ok(plain);
    }
    let mut reader = Reader {
        points,
        at: 0,
        is_unicode,
        has_sets,
        folds,
        has_words,
        names: Vec::new(),
        out: Vec::new(),
    };
    if has_names {
        reader.names = reader.groups();
        reader.at = 0;
    }
    reader.pattern()?;
    Ok(Some(reader.out))
}

/// The pattern with the escapes `\u` as `regress` reads them right, if it has others.
///
/// Without the flags `u` and `v`, `\u{2}` is two times `u`. With them, `regress` takes any escape
/// after that of a pair's first half for its second.
fn plain_escapes(points: &[u32], is_unicode: bool) -> Option<Points> {
    let escape = |at: usize| {
        let digits = points.get(at..at + 6)?;
        let digits = digits.strip_prefix(&[BACKSLASH, u32::from(b'u')])?;
        let mut digits = digits.iter().map(|it| char::from_u32(*it)?.to_digit(16));
        digits.try_fold(0, |all, digit| Some(all * 16 + digit?))
    };
    let mut out = Points::new();
    let mut is_changed = false;
    let mut at = 0;
    while let Some(point) = points.get(at) {
        let rest = &points[at..];
        let mut width = 1;
        if rest.starts_with(&b"(?<".map(u32::from)) || rest.starts_with(&b"\\k<".map(u32::from)) {
            // What is in a name has the same meaning everywhere.
            let end = rest.iter().position(|it| *it == u32::from(b'>'));
            let is_name = !matches!(rest.get(3), Some(it) if b"=!".map(u32::from).contains(it));
            width = end.filter(|_| is_name).unwrap_or(2) + 1;
        } else if *point == BACKSLASH {
            width = 2;
            if !is_unicode && rest.starts_with(&b"\\u{".map(u32::from)) {
                is_changed = true;
                at += 1;
                width = 1;
            } else if is_unicode && let Some(first @ 0xd800..0xdc00) = escape(at) {
                if matches!(escape(at + 6), Some(0xdc00..0xe000)) {
                    width = 12;
                } else {
                    is_changed = true;
                    out.extend(format!("\\u{{{first:x}}}").chars().map(u32::from));
                    at += 6;
                    continue;
                }
            }
        }
        let end = (at + width).min(points.len());
        out.extend(&points[at..end]);
        at = end;
    }
    is_changed.then_some(out)
}

/// Whether a pattern has a character outside ASCII, or an escape that may be one, not in a class.
/// `regress` doesn't match those zero times in text that it reads as ASCII.
pub(super) fn has_wide(points: &[u32]) -> bool {
    let mut is_in_class = false;
    let mut at = 0;
    while let Some(point) = points.get(at) {
        match u8::try_from(*point) {
            Ok(b'\\') => {
                at += 1;
                let escaped = points.get(at).copied();
                if !is_in_class
                    && (escaped == Some(u32::from(b'u')) || escaped == Some(u32::from(b'x')))
                {
                    return true;
                }
            }
            Ok(b'[') => is_in_class = true,
            Ok(b']') => is_in_class = false,
            Ok(point) if point.is_ascii() => {}
            _ if !is_in_class => return true,
            _ => {}
        }
        at += 1;
    }
    false
}

struct Reader<'p> {
    points: &'p [u32],
    at: usize,
    is_unicode: bool,
    has_sets: bool,
    folds: bool,
    /// Whether `\w` has two characters more, which are the same as `s` and `k` without case.
    has_words: bool,
    /// The names of groups, with their numbers.
    names: Vec<(Points, usize)>,
    out: Points,
}

impl Reader<'_> {
    fn is_at(&self, text: &str) -> bool {
        let rest = &self.points[self.at.min(self.points.len())..];
        text.len() <= rest.len()
            && text
                .chars()
                .zip(rest)
                .all(|(it, point)| u32::from(it) == *point)
    }

    fn write(&mut self, text: &str) {
        self.out.extend(text.chars().map(u32::from));
    }

    /// Copies up to `count` points.
    fn copy(&mut self, count: usize) {
        let end = (self.at + count).min(self.points.len());
        self.out.extend(&self.points[self.at..end]);
        self.at = end;
    }

    /// The names of the pattern's groups.
    fn groups(&mut self) -> Vec<(Points, usize)> {
        let mut found = Vec::new();
        let mut count = 0;
        while self.at < self.points.len() {
            if self.is_at("\\") {
                self.at += 2;
            } else if self.is_at("[") {
                self.at = self.class_end();
            } else if self.is_at("(?<") && !self.is_at("(?<=") && !self.is_at("(?<!") {
                count += 1;
                self.at += 3;
                let Some((name, end)) = self.name() else {
                    continue;
                };
                self.at = end;
                found.push((name, count));
            } else {
                count += usize::from(self.is_at("(") && !self.is_at("(?"));
                self.at += 1;
            }
        }
        found
    }

    /// Where the class that starts here ends.
    fn class_end(&self) -> usize {
        let mut depth = 0;
        let mut at = self.at;
        while let Some(point) = self.points.get(at) {
            at += 1;
            match u8::try_from(*point) {
                Ok(b'\\') => at += 1,
                Ok(b'[') if depth == 0 || self.has_sets => depth += 1,
                Ok(b']') => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        at.min(self.points.len())
    }

    /// The name of a group up to the `>`, without escapes, and where what follows it starts.
    fn name(&self) -> Option<(Points, usize)> {
        let mut name = Points::new();
        let mut at = self.at;
        loop {
            let (mut point, mut end) = self.name_point(at)?;
            if point == u32::from(b'>') && end == at + 1 {
                return Some((name, end));
            }
            if (0xd800..0xdc00).contains(&point)
                && let Some((low @ 0xdc00..0xe000, after)) = self.name_point(end)
            {
                point = 0x10000 + ((point - 0xd800) << 10) + (low - 0xdc00);
                end = after;
            }
            // These can't be in a name, escaped or not.
            if point == u32::from(b'>') || point == BACKSLASH {
                return None;
            }
            name.push(point);
            at = end;
        }
    }

    fn name_point(&self, at: usize) -> Option<(u32, usize)> {
        let point = *self.points.get(at)?;
        if point != BACKSLASH {
            return Some((point, at + 1));
        }
        let rest = self
            .points
            .get(at + 1..)?
            .strip_prefix(&[u32::from(b'u')])?;
        let (digits, end) = match rest.strip_prefix(&[u32::from(b'{')]) {
            Some(rest) => {
                let count = rest.iter().position(|it| *it == u32::from(b'}'))?;
                (&rest[..count], at + 4 + count)
            }
            None => (rest.get(..4)?, at + 6),
        };
        let digits: Option<String> = digits.iter().map(|it| char::from_u32(*it)).collect();
        let point = u32::from_str_radix(&digits?, 16).ok()?;
        (point <= 0x0010_ffff).then_some((point, end))
    }

    /// Whether case doesn't count in the group that starts here, if it says so.
    fn group_folds(&self) -> Option<bool> {
        let rest = self.points.get(self.at..)?;
        let flags = rest.strip_prefix(&b"(?".map(u32::from))?;
        let end = flags.iter().position(|it| *it == u32::from(b':'))?;
        let flags = &flags[..end];
        let is_flag = |it: &u32| b"ims-".map(u32::from).contains(it);
        let fold = flags.iter().position(|it| *it == u32::from(b'i'))?;
        let minus = flags.iter().position(|it| *it == u32::from(b'-'));
        flags
            .iter()
            .all(is_flag)
            .then(|| minus.is_none_or(|minus| fold < minus))
    }

    fn pattern(&mut self) -> Result<(), &'static str> {
        let mut outside = Vec::new();
        while self.at < self.points.len() {
            if self.is_at("(") {
                outside.push(self.has_words);
                self.has_words = self.has_words && self.group_folds().unwrap_or(true);
            } else if self.is_at(")") {
                self.has_words = outside.pop().unwrap_or(self.has_words);
            }
            if self.is_at("\\") {
                self.escape()?;
            } else if self.is_at("[") {
                if self.folds {
                    self.set();
                } else if self.has_words {
                    self.class();
                } else {
                    self.copy(self.class_end() - self.at);
                }
            } else if self.is_at("(?<") && !self.is_at("(?<=") && !self.is_at("(?<!") {
                self.copy(3);
                self.copy_name();
            } else {
                self.copy(1);
            }
        }
        Ok(())
    }

    fn copy_name(&mut self) {
        if let Some((name, end)) = self.name() {
            self.out.extend(name);
            self.write(">");
            self.at = end;
        }
    }

    fn escape(&mut self) -> Result<(), &'static str> {
        const ENDS: [(&str, &str); 3] = [
            ("\\A", "(?-m:^)"),
            ("\\z", "(?-m:$)"),
            ("\\Z", "(?=(?:\\r\\n|[\\n\\r\\u2028\\u2029])?(?-m:$))"),
        ];
        if self.is_unicode
            && let Some((_, meaning)) = ENDS.iter().find(|(escape, _)| self.is_at(escape))
        {
            self.at += 2;
            if ["*", "+", "?", "{"].iter().any(|it| self.is_at(it)) {
                return Err("Nothing to repeat");
            }
            self.write(meaning);
            return Ok(());
        }
        if self.has_words && (self.is_at("\\w") || self.is_at("\\W")) {
            self.write(if self.is_at("\\w") { "[" } else { "[^" });
            self.write(WORD);
            self.write("]");
            self.at += 2;
            return Ok(());
        }
        if self.folds && self.is_at("\\P{") {
            self.write("[^\\p");
            self.at += 2;
            self.copy_braces();
            self.write("]");
            return Ok(());
        }
        if !self.names.is_empty() && self.is_at("\\k<") {
            self.at += 3;
            let Some((name, end)) = self.name() else {
                self.write("\\k<");
                return Ok(());
            };
            let same = self.names.iter().filter(|(it, _)| *it == name);
            let groups: Vec<usize> = same.map(|(_, group)| *group).collect();
            if groups.len() < 2 {
                self.write("\\k<");
                self.copy_name();
                return Ok(());
            }
            // One of them at most has matched something, and the others match nothing here.
            self.write("(?:");
            for group in groups {
                self.write(&format!("\\{group}"));
            }
            self.write(")");
            self.at = end;
            return Ok(());
        }
        self.copy(2);
        Ok(())
    }

    /// Copies what is in braces, with them.
    fn copy_braces(&mut self) {
        let rest = self.points[self.at..].iter();
        let count = rest.take_while(|it| **it != u32::from(b'}')).count();
        self.copy(count + 1);
    }

    /// Copies a class of the flags `iu`.
    fn class(&mut self) {
        let end = self.class_end();
        while self.at < end {
            if self.is_at("\\w") {
                self.write(WORD);
                self.at += 2;
            } else if self.is_at("\\W") {
                self.write(NOT_WORD);
                self.at += 2;
            } else {
                self.copy(if self.is_at("\\") { 2 } else { 1 });
            }
        }
    }

    /// Copies a class of the `v` flag with every operand closed under case folding. Then the
    /// operations of sets give what they would for folded sets.
    fn set(&mut self) {
        self.copy(1);
        if self.is_at("^") {
            self.copy(1);
        }
        while self.at < self.points.len() && !self.is_at("]") {
            if self.is_at("[") {
                self.set();
            } else if self.is_at("--") || self.is_at("&&") {
                self.copy(2);
            } else if self.is_at("\\q{") {
                self.strings();
            } else {
                self.operand();
            }
        }
        self.copy(1);
    }

    /// A character, a range or an escape in such a class.
    fn operand(&mut self) {
        let start = self.at;
        let before = self.out.len();
        self.character();
        if self.is_at("-") && !self.is_at("--") {
            self.copy(1);
            self.character();
        }
        let operand = self.out.split_off(before);
        let is_complement = self.points[start..].starts_with(&[BACKSLASH, u32::from(b'P')]);
        self.write("[");
        if is_complement {
            self.write("^");
        }
        let positive = if is_complement {
            let mut positive = operand;
            positive[1] = u32::from(b'p');
            positive
        } else {
            operand
        };
        let others = folded(&positive);
        self.out.extend(positive);
        for point in others {
            self.write(&format!("\\u{{{point:x}}}"));
        }
        self.write("]");
    }

    fn character(&mut self) {
        if !self.is_at("\\") {
            self.copy(1);
        } else if ["\\p{", "\\P{", "\\u{"].iter().any(|it| self.is_at(it)) {
            self.copy(2);
            self.copy_braces();
        } else if self.is_at("\\u") {
            self.copy(6);
            // The other half of a pair.
            if self.is_at("\\ud") || self.is_at("\\uD") {
                self.copy(6);
            }
        } else if self.is_at("\\x") {
            self.copy(4);
        } else if self.is_at("\\c") {
            self.copy(3);
        } else {
            self.copy(2);
        }
    }

    /// `\q{…}`, whose strings of several characters are folded.
    fn strings(&mut self) {
        self.write("[");
        self.at += 3;
        while self.at < self.points.len() && !self.is_at("}") {
            let mut characters = Vec::new();
            while self.at < self.points.len() && !self.is_at("}") && !self.is_at("|") {
                let before = self.out.len();
                self.character();
                characters.push(self.out.split_off(before));
            }
            if let [character] = &characters[..] {
                self.out.extend(character);
                for point in folded(character) {
                    self.write(&format!("\\u{{{point:x}}}"));
                }
            } else {
                self.write("\\q{");
                for character in characters {
                    match folded(&character).first() {
                        Some(first) => self.write(&format!("\\u{{{first:x}}}")),
                        None => self.out.extend(character),
                    }
                }
                self.write("}");
            }
            if self.is_at("|") {
                self.at += 1;
                if self.is_at("}") {
                    self.write("\\q{}");
                }
            }
        }
        self.at += 1;
        self.write("]");
    }
}

/// The characters with cases that match one of `operand` if case doesn't count, in order.
fn folded(operand: &[u32]) -> Points {
    let pattern = b"^[".map(u32::from).into_iter();
    let pattern = pattern
        .chain(operand.iter().copied())
        .chain(b"]$".map(u32::from));
    let flags = Flags::from("iv");
    let Ok(regex) = Regex::from_unicode(pattern, flags) else {
        return Points::new();
    };
    let has_case = |it: &char| !it.to_lowercase().eq([*it]) || !it.to_uppercase().eq([*it]);
    let characters = ('\0'..=char::MAX).filter(has_case);
    let matched = characters.filter(|it| regex.find(it.encode_utf8(&mut [0; 4])).is_some());
    matched.map(u32::from).collect()
}

#[cfg(test)]
mod tests {
    use super::rewrite;

    fn rewritten(pattern: &str, flags: &str) -> Result<Option<String>, &'static str> {
        let points: Vec<u32> = if flags.contains(['u', 'v']) {
            pattern.chars().map(u32::from).collect()
        } else {
            pattern.encode_utf16().map(u32::from).collect()
        };
        let points = rewrite(&points, flags)?;
        Ok(points.map(|it| it.into_iter().filter_map(char::from_u32).collect()))
    }

    #[test]
    fn references_to_groups_that_share_a_name_try_each() {
        assert_eq!(
            rewritten(r"(a)(?:(?<x>b)|(?<x>[(?<x>)])|(?<y>c))\k<x>\k<y>", ""),
            Ok(Some(
                r"(a)(?:(?<x>b)|(?<x>[(?<x>)])|(?<y>c))(?:\2\3)\k<y>".into()
            ))
        );
    }

    #[test]
    fn names_are_written_without_escapes_and_halves() {
        assert_eq!(
            rewritten(r"(?<\u{1d4d1}>a)", "u"),
            Ok(Some("(?<𝓑>a)".into()))
        );
        assert_eq!(
            rewritten(r"(?<𝓑\ud835\udcfb>a)", ""),
            Ok(Some("(?<𝓑𝓻>a)".into()))
        );
        assert_eq!(
            rewritten(r"(?<a\u003e>b)", ""),
            Ok(Some(r"(?<a\u003e>b)".into()))
        );
    }

    #[test]
    fn words_have_the_characters_that_are_like_theirs_without_case() {
        assert_eq!(
            rewritten(r"\\w\w[^\w]", "iu"),
            Ok(Some(
                r"\\w[0-9A-Z_a-z\u017f\u212a][^0-9A-Z_a-z\u017f\u212a]".into()
            ))
        );
        assert_eq!(rewritten(r"\w", "u"), Ok(None));
        assert_eq!(
            rewritten(r"(?-i:\w(?:\W))[\w]", "iu"),
            Ok(Some(r"(?-i:\w(?:\W))[0-9A-Z_a-z\u017f\u212a]".into()))
        );
    }

    #[test]
    fn escapes_of_code_units_are_read_one_by_one() {
        assert_eq!(
            rewritten(r"\\u{2}\u{3}[\u{2}]", ""),
            Ok(Some(r"\\u{2}u{3}[u{2}]".into()))
        );
        assert_eq!(
            rewritten(r"\ud83d\u3042*\ud83d\udc38", "u"),
            Ok(Some(r"\u{d83d}\u3042*\ud83d\udc38".into()))
        );
        assert_eq!(rewritten(r"\u{2}\ud83d\udc38", "u"), Ok(None));
    }

    #[test]
    fn edges_of_the_text_cannot_be_repeated() {
        assert_eq!(rewritten(r"\Aa\\A", "u"), Ok(Some(r"(?-m:^)a\\A".into())));
        assert_eq!(rewritten(r"\A*", "v"), Err("Nothing to repeat"));
        assert_eq!(rewritten(r"\A*", ""), Ok(None));
    }
}

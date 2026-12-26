//! Regular expressions that match without going back: sets of characters in turn, each of them
//! optional or repeated, as in `/[&<]/`, `/\s+/` and `/^[a-z][a-z0-9]*$/`.

use std::ops::Range;

use super::pattern::{Parser, Set};
use crate::JsString;

/// A pattern, from which each item takes as many characters as it can. That is right where none
/// of those could be what a later item needs.
pub(super) struct Simple {
    is_at_start: bool,
    items: Vec<Item>,
    is_at_end: bool,
}

struct Item {
    set: Set,
    is_optional: bool,
    is_repeated: bool,
}

impl Simple {
    /// The pattern `source` if it is simple. It is known to be valid.
    pub(super) fn new(source: &JsString, flags: &str) -> Option<Self> {
        if flags.contains(['i', 'm', 'u', 'v']) {
            return None;
        }
        let units = source.to_units();
        let mut parser = Parser {
            units: &units,
            is_dot_all: flags.contains('s'),
            fold: Some,
        };
        let is_at_start = parser.take(b'^');
        let mut items = Vec::new();
        let mut is_at_end = false;
        while !parser.units.is_empty() {
            if parser.units == [u16::from(b'$')] {
                is_at_end = true;
                break;
            }
            items.push(parser.item()?);
        }
        let it = Self {
            is_at_start,
            items,
            is_at_end,
        };
        it.never_goes_back().then_some(it)
    }

    /// Whether what an item can take is nothing that one after it could need.
    fn never_goes_back(&self) -> bool {
        self.items.iter().enumerate().all(|(index, item)| {
            if !item.is_optional && !item.is_repeated {
                return true;
            }
            for next in &self.items[index + 1..] {
                if item.set.overlaps(&next.set) {
                    return false;
                }
                if !next.is_optional {
                    break;
                }
            }
            true
        })
    }

    /// The first match at or after `start`, which is in `text` or at its end.
    pub(super) fn find<U: Copy + Into<u16>>(
        &self,
        text: &[U],
        start: usize,
    ) -> Option<Range<usize>> {
        if self.is_at_start {
            let end = if start == 0 { self.end(text, 0) } else { None };
            return Some(0..end?);
        }
        let first = self.items.first().filter(|it| !it.is_optional);
        let mut start = start;
        loop {
            if let Some(first) = first {
                let rest = text[start..].iter();
                start += rest.copied().position(|it| first.set.contains(it.into()))?;
            }
            if let Some(end) = self.end(text, start) {
                return Some(start..end);
            }
            if start == text.len() {
                return None;
            }
            start += 1;
        }
    }

    /// Where a match that starts at `start` ends.
    #[inline]
    fn end<U: Copy + Into<u16>>(&self, text: &[U], start: usize) -> Option<usize> {
        let mut at = start;
        for item in &self.items {
            let from = at;
            while let Some(unit) = text.get(at)
                && item.set.contains((*unit).into())
            {
                at += 1;
                if !item.is_repeated {
                    break;
                }
            }
            if at == from && !item.is_optional {
                return None;
            }
        }
        (!self.is_at_end || at == text.len()).then_some(at)
    }
}

/// The characters that a text can start with to match a pattern such as `/^(-)?0\./`, which only
/// matches at the start.
pub(super) struct First(Vec<Set>);

impl First {
    pub(super) fn new(source: &JsString, flags: &str) -> Option<Self> {
        let units = source.to_units();
        if flags.contains(['i', 'm', 'u', 'v']) || units.contains(&u16::from(b'|')) {
            return None;
        }
        let mut parser = Parser {
            units: &units,
            is_dot_all: flags.contains('s'),
            fold: Some,
        };
        let mut sets = Vec::new();
        if !parser.take(b'^') {
            return None;
        }
        loop {
            let is_group = parser.take(b'(');
            let item = parser.item()?;
            sets.push(item.set);
            let mut is_optional = item.is_optional;
            if is_group {
                if !parser.take(b')') {
                    return None;
                }
                is_optional |= parser.take(b'?') || parser.take(b'*');
            }
            if parser.peek() == Some(b'{') {
                return None;
            }
            if !is_optional {
                return Some(Self(sets));
            }
        }
    }

    /// Whether `text` starts with one of them.
    pub(super) fn is_in(&self, text: &JsString) -> bool {
        text.unit(0.0)
            .is_some_and(|unit| self.0.iter().any(|it| it.contains(unit)))
    }
}

impl Parser<'_> {
    fn item(&mut self) -> Option<Item> {
        let set = self.set()?;
        let (is_optional, is_repeated) = match self.peek() {
            Some(b'?') => (true, false),
            Some(b'*') => (true, true),
            Some(b'+') => (false, true),
            _ => (false, false),
        };
        if is_optional || is_repeated {
            self.next();
            if self.peek() == Some(b'?') {
                return None;
            }
        }
        Some(Item {
            set,
            is_optional,
            is_repeated,
        })
    }
}

#[cfg(test)]
mod tests {
    use regress::Regex;

    use super::Simple;

    const UNITS: [&str; 12] = [
        "a", "b", "c", "A", "1", "_", " ", "\n", "-", "/", "\u{2028}", "\u{e9}",
    ];

    /// Every text of up to three of the characters.
    fn texts() -> Vec<String> {
        let mut texts = vec![String::new()];
        let mut from = 0;
        for _ in 0..3 {
            let to = texts.len();
            for index in from..to {
                texts.extend(UNITS.map(|unit| format!("{}{unit}", texts[index])));
            }
            from = to;
        }
        texts
    }

    #[test]
    fn finds_what_the_engine_finds() {
        let texts = texts();
        for pattern in [
            "",
            "^",
            "$",
            "^$",
            "a",
            "ab",
            "[&a]",
            "[^a-c]",
            "[]",
            "[^]",
            ".",
            "a?",
            "a*",
            "a+b",
            "^a*$",
            "a+$",
            "b?c?a",
            r"^[a-z_$][^\W]*$",
            r"\s+",
            r"\S*\s",
            r"[\d\s-]+",
            r"[a\-c]",
            r"\x61b",
            r"\u2028?a",
            r"[\0-\x1f]",
            r"\/",
            r"[\b\n]a*",
            r"\D\W",
            "[a-c-]",
            "\u{e9}+",
        ] {
            let simple = Simple::new(&pattern.into(), "g").expect(pattern);
            let regex = Regex::with_flags(pattern, "g").expect(pattern);
            for text in &texts {
                let units: Vec<u16> = text.encode_utf16().collect();
                for start in 0..=units.len() {
                    let expected = regex.find_from_ucs2(&units, start).next();
                    let expected = expected.map(|it| it.range());
                    let found = simple.find(&units, start);
                    assert_eq!(found, expected, "/{pattern}/ in {text:?} from {start}");
                }
            }
        }
    }

    #[test]
    fn leaves_the_rest_to_the_engine() {
        for pattern in [
            "a|b", "(a)", "a{2}", "a+?", "a*a", "a?b*a", r"\ba", r"(?:a)", r"\1", r"[\w-a]", "a$b",
            r"\cA", r"\p", "a^",
        ] {
            assert!(Simple::new(&pattern.into(), "").is_none(), "/{pattern}/");
        }
        for flags in ["i", "m", "u", "v"] {
            assert!(Simple::new(&"a".into(), flags).is_none(), "{flags}");
        }
    }
}

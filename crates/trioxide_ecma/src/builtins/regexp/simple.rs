//! Regular expressions that match without going back: sets of characters in turn, each of them
//! optional or repeated, as in `/[&<]/`, `/\s+/` and `/^[a-z][a-z0-9]*$/`.

use std::ops::Range;

use crate::JsString;

/// The last code unit.
pub(super) const LAST: u16 = u16::MAX;
/// What `\s` matches.
pub(super) const SPACES: [(u16, u16); 10] = [
    (0x9, 0xd),
    (0x20, 0x20),
    (0xa0, 0xa0),
    (0x1680, 0x1680),
    (0x2000, 0x200a),
    (0x2028, 0x2029),
    (0x202f, 0x202f),
    (0x205f, 0x205f),
    (0x3000, 0x3000),
    (0xfeff, 0xfeff),
];
pub(super) const LINE_ENDS: [(u16, u16); 3] = [(0xa, 0xa), (0xd, 0xd), (0x2028, 0x2029)];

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

/// A set of code units.
pub(super) struct Set {
    /// In order, and apart.
    pub(super) ranges: Vec<(u16, u16)>,
    /// Whether it has each of the first 256.
    has: Box<[bool; 256]>,
}

impl Set {
    pub(super) fn new(mut ranges: Vec<(u16, u16)>, is_negated: bool) -> Self {
        ranges.sort_unstable();
        let mut merged: Vec<(u16, u16)> = Vec::new();
        for (from, to) in ranges {
            match merged.last_mut() {
                Some(last) if from <= last.1.saturating_add(1) => last.1 = last.1.max(to),
                _ => merged.push((from, to)),
            }
        }
        let ranges = if is_negated {
            complement(&merged)
        } else {
            merged
        };
        let mut has = Box::new([false; 256]);
        for (unit, has) in (0..).zip(has.iter_mut()) {
            *has = ranges.iter().any(|&(from, to)| (from..=to).contains(&unit));
        }
        Self { ranges, has }
    }

    #[inline]
    pub(super) fn contains(&self, unit: u16) -> bool {
        match self.has.get(usize::from(unit)) {
            Some(has) => *has,
            None => self
                .ranges
                .iter()
                .any(|&(from, to)| (from..=to).contains(&unit)),
        }
    }

    pub(super) fn overlaps(&self, other: &Self) -> bool {
        self.ranges.iter().any(|&(from, to)| {
            let mut others = other.ranges.iter();
            others.any(|&(start, end)| start <= to && from <= end)
        })
    }
}

pub(super) fn complement(ranges: &[(u16, u16)]) -> Vec<(u16, u16)> {
    let mut out = Vec::new();
    let mut next = Some(0);
    for &(from, to) in ranges {
        if let Some(start) = next
            && start < from
        {
            out.push((start, from - 1));
        }
        next = to.checked_add(1);
    }
    out.extend(next.map(|start| (start, LAST)));
    out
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

/// Reads a pattern. What isn't simple is `None`.
pub(super) struct Parser<'s> {
    pub(super) units: &'s [u16],
    pub(super) is_dot_all: bool,
    /// What characters stand for when their case doesn't count.
    pub(super) fold: Fold,
}

/// Which other units the units of a set match, before the set is negated.
pub(super) type Fold = fn(Vec<(u16, u16)>) -> Option<Vec<(u16, u16)>>;

impl Parser<'_> {
    pub(super) fn peek(&self) -> Option<u8> {
        self.units.first().and_then(|unit| u8::try_from(*unit).ok())
    }

    pub(super) fn take(&mut self, character: u8) -> bool {
        let is_next = self.peek() == Some(character);
        if is_next {
            self.units = &self.units[1..];
        }
        is_next
    }

    pub(super) fn next(&mut self) -> Option<u16> {
        let (first, rest) = self.units.split_first()?;
        self.units = rest;
        Some(*first)
    }

    /// The set that a character, an escape or a class stands for.
    pub(super) fn set(&mut self) -> Option<Set> {
        let unit = self.next()?;
        let ranges = match u8::try_from(unit) {
            Ok(b'[') => return self.class(),
            Ok(b'.') if self.is_dot_all => return Some(Set::new(Vec::new(), true)),
            Ok(b'.') => return Some(Set::new(LINE_ENDS.to_vec(), true)),
            Ok(b'\\') => match self.escape(false)? {
                Escape::Unit(unit) => vec![(unit, unit)],
                Escape::Set(ranges) => ranges,
            },
            Ok(b'(' | b')' | b'*' | b'+' | b'?' | b'{' | b'}' | b'|' | b']' | b'^' | b'$') => {
                return None;
            }
            _ => vec![(unit, unit)],
        };
        Some(Set::new((self.fold)(ranges)?, false))
    }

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

    /// The rest of a class in brackets.
    fn class(&mut self) -> Option<Set> {
        let is_negated = self.take(b'^');
        let mut ranges = Vec::new();
        while !self.take(b']') {
            let from = match self.class_atom()? {
                Escape::Unit(unit) => unit,
                Escape::Set(set) => {
                    if self.is_at_range() {
                        return None;
                    }
                    ranges.extend(set);
                    continue;
                }
            };
            if !self.is_at_range() {
                ranges.push((from, from));
                continue;
            }
            self.next();
            match self.class_atom()? {
                Escape::Unit(to) if from <= to => ranges.push((from, to)),
                _ => return None,
            }
        }
        Some(Set::new((self.fold)(ranges)?, is_negated))
    }

    /// Whether a `-` follows that isn't the last in its class.
    fn is_at_range(&self) -> bool {
        matches!(self.units, [dash, end, ..]
            if *dash == u16::from(b'-') && *end != u16::from(b']'))
    }

    fn class_atom(&mut self) -> Option<Escape> {
        if self.take(b'\\') {
            return self.escape(true);
        }
        self.next().map(Escape::Unit)
    }

    /// What follows a backslash.
    fn escape(&mut self, is_in_class: bool) -> Option<Escape> {
        let digits = [(0x30, 0x39)];
        let words = [(0x30, 0x39), (0x41, 0x5a), (0x5f, 0x5f), (0x61, 0x7a)];
        let unit = match u8::try_from(self.next()?).ok()? {
            b'd' => return Some(Escape::Set(digits.to_vec())),
            b'D' => return Some(Escape::Set(complement(&digits))),
            b'w' => return Some(Escape::Set(words.to_vec())),
            b'W' => return Some(Escape::Set(complement(&words))),
            b's' => return Some(Escape::Set(SPACES.to_vec())),
            b'S' => return Some(Escape::Set(complement(&SPACES))),
            b't' => 0x9,
            b'n' => 0xa,
            b'v' => 0xb,
            b'f' => 0xc,
            b'r' => 0xd,
            b'b' if is_in_class => 0x8,
            b'0' if !self.peek().is_some_and(|next| next.is_ascii_digit()) => 0,
            b'x' => self.digits(2)?,
            b'u' => self.digits(4)?,
            other if other.is_ascii_punctuation() && other != b'_' => u16::from(other),
            _ => return None,
        };
        Some(Escape::Unit(unit))
    }

    /// The unit that `count` hexadecimal digits give.
    fn digits(&mut self, count: usize) -> Option<u16> {
        let (digits, rest) = self.units.split_at_checked(count)?;
        self.units = rest;
        digits.iter().try_fold(0, |unit, digit| {
            let digit = char::from(u8::try_from(*digit).ok()?).to_digit(16)?;
            Some(unit << 4 | u16::try_from(digit).ok()?)
        })
    }
}

/// What an escape or a character in a class stands for.
enum Escape {
    Unit(u16),
    Set(Vec<(u16, u16)>),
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

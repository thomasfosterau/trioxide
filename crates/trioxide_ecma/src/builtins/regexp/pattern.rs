//! Reads the patterns of regular expressions, for the matchers here and for the compiler, which writes
//! one in Rust for each pattern that is in a program. `trioxide_translate` includes this file.

use std::{ops::Range, sync::OnceLock};

/// How deep groups may be inside each other.
const DEEPEST: usize = 40;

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
        for &(from, to) in &ranges {
            let end = usize::from(to).min(has.len() - 1);
            if let Some(units) = has.get_mut(usize::from(from)..=end) {
                units.fill(true);
            }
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

/// The number of a set.
pub(super) type SetId = usize;

/// A part of a pattern.
pub(super) enum Node {
    Set(SetId),
    Sequence(Vec<Node>),
    Either(Vec<Node>),
    Group(usize, Box<Node>),
    Repeat {
        node: Box<Node>,
        least: usize,
        most: usize,
        is_greedy: bool,
        /// The slots of the groups in it.
        slots: Range<usize>,
    },
    Start,
    End,
    Edge(bool),
    Again(usize),
    Look(bool, Box<Node>),
}

impl Node {
    pub(super) fn can_be_empty(&self) -> bool {
        match self {
            Self::Set(_) => false,
            Self::Sequence(nodes) => nodes.iter().all(Self::can_be_empty),
            Self::Either(nodes) => nodes.iter().any(Self::can_be_empty),
            Self::Group(_, node) => node.can_be_empty(),
            Self::Repeat { node, least, .. } => *least == 0 || node.can_be_empty(),
            Self::Start | Self::End | Self::Edge(_) | Self::Again(_) | Self::Look(..) => true,
        }
    }
}

/// The scripts that have no upper case. Together they are most code units.
const UNCASED: [(u16, u16); 5] = [
    (0x590, 0x109f),
    (0x1100, 0x139f),
    (0x1400, 0x1c7f),
    (0x2e00, 0xa63f),
    (0xabc0, 0xfaff),
];

/// `Canonicalize` without the `u` flag.
pub(super) fn upper_case(unit: u16) -> u16 {
    let upper = || {
        let mut upper = char::from_u32(unit.into())?.to_uppercase();
        let one = u16::try_from(u32::from(upper.next()?)).ok()?;
        (upper.next().is_none() && (unit < 0x80 || one >= 0x80)).then_some(one)
    };
    upper().unwrap_or(unit)
}

/// The code units that `upper_case` changes, in order, with what they become.
fn lower_case() -> &'static [(u16, u16)] {
    static UNITS: OnceLock<Vec<(u16, u16)>> = OnceLock::new();
    UNITS.get_or_init(|| {
        let mut units = Vec::new();
        let mut next = 0;
        for (from, to) in UNCASED.into_iter().chain([(LAST, LAST)]) {
            let pairs = (next..from).map(|unit| (unit, upper_case(unit)));
            units.extend(pairs.filter(|(unit, upper)| unit != upper));
            next = to.saturating_add(1);
        }
        units
    })
}

/// Adds the ASCII letters of the other case. No other character matches one of those.
fn fold_ascii(ranges: &mut Vec<(u16, u16)>) {
    for index in 0..ranges.len() {
        let (from, to) = ranges[index];
        for (first, last, other) in [(0x41, 0x5a, 0x61), (0x61, 0x7a, 0x41)] {
            let (from, to) = (from.max(first), to.min(last));
            if from <= to {
                ranges.push((from - first + other, to - first + other));
            }
        }
    }
}

/// Whether the characters outside ASCII are none, all, `\s` or `\S`, which case changes nothing in.
fn has_no_case(ranges: &[(u16, u16)]) -> bool {
    let outside = |ranges: Vec<(u16, u16)>| -> Vec<(u16, u16)> {
        let ranges = Set::new(ranges, false).ranges.into_iter();
        let ranges = ranges.filter(|(_, to)| *to >= 0x80);
        ranges.map(|(from, to)| (from.max(0x80), to)).collect()
    };
    let it = outside(ranges.to_vec());
    it.is_empty()
        || it == [(0x80, LAST)]
        || it == outside(SPACES.to_vec())
        || it == outside(complement(&SPACES))
}

#[expect(clippy::unnecessary_wraps, reason = "a `Fold`")]
fn fold(mut ranges: Vec<(u16, u16)>) -> Option<Vec<(u16, u16)>> {
    fold_ascii(&mut ranges);
    if !has_no_case(&ranges) {
        let known = Set::new(ranges.clone(), false).ranges;
        let is_in = |unit: u16| {
            let after = known.partition_point(|(from, _)| *from <= unit);
            after > 0 && unit <= known[after - 1].1
        };
        let mut upper: Vec<u16> = Vec::new();
        for (unit, one) in lower_case() {
            if is_in(*unit) || is_in(*one) {
                upper.push(*one);
            }
        }
        upper.sort_unstable();
        upper.dedup();
        for (unit, one) in lower_case() {
            if upper.binary_search(one).is_ok() {
                ranges.extend([(*unit, *unit), (*one, *one)]);
            }
        }
    }
    Some(ranges)
}

/// The same with the `u` flag, for texts of one byte for each code unit.
fn fold_unicode(mut ranges: Vec<(u16, u16)>) -> Option<Vec<(u16, u16)>> {
    fold_ascii(&mut ranges);
    has_no_case(&ranges).then_some(ranges)
}

/// A pattern that was read.
pub(super) struct Pattern {
    pub(super) node: Node,
    pub(super) sets: Vec<Set>,
    pub(super) groups: usize,
    pub(super) names: Vec<(Box<str>, usize)>,
}

impl Pattern {
    /// Reads a pattern that is known to be valid. What the matchers don't do is `None`.
    pub(super) fn read(units: &[u16], flags: &str) -> Option<Self> {
        let is_unicode = flags.contains('u');
        let ignores_case = flags.contains('i');
        let has_surrogates = || units.iter().any(|unit| (0xd800..0xe000).contains(unit));
        let has_escape = |names: [u8; 5]| {
            let mut pairs = units.windows(2);
            pairs.any(|pair| {
                pair[0] == u16::from(b'\\') && names.iter().any(|it| pair[1] == u16::from(*it))
            })
        };
        // Code points above U+FFFF aren't units, and these escapes have more meanings then.
        if flags.contains('v')
            || is_unicode && (has_surrogates() || has_escape(*b"uuppP"))
            || is_unicode && ignores_case && has_escape(*b"wWbBb")
        {
            return None;
        }
        let mut reader = Reader {
            parser: Parser {
                units,
                is_dot_all: flags.contains('s'),
                fold: match (ignores_case, is_unicode) {
                    (false, _) => Some,
                    (true, false) => fold,
                    (true, true) => fold_unicode,
                },
            },
            sets: Vec::new(),
            groups: 0,
            names: Vec::new(),
            last_again: 0,
            depth: 0,
        };
        let node = reader.either()?;
        // `\8` without such a group is a digit.
        let is_read = reader.parser.units.is_empty() && reader.last_again <= reader.groups;
        is_read.then_some(Self {
            node,
            sets: reader.sets,
            groups: reader.groups,
            names: reader.names,
        })
    }
}

/// Reads the groups, alternatives and loops of a pattern.
struct Reader<'s> {
    parser: Parser<'s>,
    sets: Vec<Set>,
    groups: usize,
    names: Vec<(Box<str>, usize)>,
    /// The last group that is matched again.
    last_again: usize,
    depth: usize,
}

impl Reader<'_> {
    fn either(&mut self) -> Option<Node> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return None;
        }
        let mut nodes = vec![self.sequence()?];
        while self.parser.take(b'|') {
            nodes.push(self.sequence()?);
        }
        self.depth -= 1;
        if nodes.len() == 1 {
            nodes.pop()
        } else {
            Some(Node::Either(nodes))
        }
    }

    fn sequence(&mut self) -> Option<Node> {
        let mut nodes = Vec::new();
        while !self.parser.units.is_empty() && !matches!(self.parser.peek(), Some(b'|' | b')')) {
            nodes.push(self.term()?);
        }
        Some(Node::Sequence(nodes))
    }

    fn term(&mut self) -> Option<Node> {
        if self.parser.take(b'^') {
            return Some(Node::Start);
        }
        if self.parser.take(b'$') {
            return Some(Node::End);
        }
        if let [backslash, edge, ..] = self.parser.units
            && *backslash == u16::from(b'\\')
            && (*edge == u16::from(b'b') || *edge == u16::from(b'B'))
        {
            self.parser.units = &self.parser.units[2..];
            return Some(Node::Edge(*edge == u16::from(b'b')));
        }
        let before = self.groups;
        let node = if self.is_at_again() {
            Node::Again(self.again()?)
        } else if self.parser.take(b'(') {
            let node = self.group()?;
            if !self.parser.take(b')') {
                return None;
            }
            if matches!(node, Node::Look(..)) {
                let is_repeated = matches!(self.parser.peek(), Some(b'*' | b'+' | b'?' | b'{'));
                return (!is_repeated).then_some(node);
            }
            node
        } else {
            let set = self.parser.set()?;
            Node::Set(self.set(set))
        };
        self.repeat(node, 2 * before..2 * self.groups)
    }

    /// Whether a `\1` or `\k<name>` follows.
    fn is_at_again(&self) -> bool {
        matches!(self.parser.units, [backslash, unit, ..]
            if *backslash == u16::from(b'\\')
                && (*unit == u16::from(b'k')
                    || (u16::from(b'1')..=u16::from(b'9')).contains(unit)))
    }

    /// The group that it stands for.
    fn again(&mut self) -> Option<usize> {
        self.parser.next();
        if self.parser.take(b'k') {
            if !self.parser.take(b'<') {
                return None;
            }
            let name = self.name()?;
            // One that comes later has matched nothing, but its number isn't known yet.
            let known = self.names.iter().find(|(known, _)| **known == *name);
            return known.map(|(_, group)| *group);
        }
        let group = self.number()?;
        self.last_again = self.last_again.max(group);
        Some(group)
    }

    fn set(&mut self, set: Set) -> SetId {
        let known = self.sets.iter().position(|it| it.ranges == set.ranges);
        known.unwrap_or_else(|| {
            self.sets.push(set);
            self.sets.len() - 1
        })
    }

    /// What follows `(`, up to its `)`.
    fn group(&mut self) -> Option<Node> {
        if !self.parser.take(b'?') {
            self.groups += 1;
            let group = self.groups;
            return Some(Node::Group(group, Box::new(self.either()?)));
        }
        if self.parser.take(b':') {
            return self.either();
        }
        for (character, is_negated) in [(b'=', false), (b'!', true)] {
            if self.parser.take(character) {
                return Some(Node::Look(is_negated, Box::new(self.either()?)));
            }
        }
        if !self.parser.take(b'<') || matches!(self.parser.peek(), Some(b'=' | b'!')) {
            return None;
        }
        let name = self.name()?;
        if self.names.iter().any(|(known, _)| **known == *name) {
            return None;
        }
        self.groups += 1;
        let group = self.groups;
        self.names.push((name.into(), group));
        Some(Node::Group(group, Box::new(self.either()?)))
    }

    /// The rest of a group's name.
    fn name(&mut self) -> Option<String> {
        let mut name = String::new();
        while !self.parser.take(b'>') {
            let unit = u8::try_from(self.parser.next()?).ok()?;
            if !unit.is_ascii_alphanumeric() && unit != b'_' && unit != b'$' {
                return None;
            }
            name.push(char::from(unit));
        }
        Some(name)
    }

    /// `node` with the quantifier that follows, if one does.
    fn repeat(&mut self, node: Node, slots: Range<usize>) -> Option<Node> {
        let (least, most) = match self.parser.peek() {
            Some(b'*') => (0, usize::MAX),
            Some(b'+') => (1, usize::MAX),
            Some(b'?') => (0, 1),
            Some(b'{') => {
                self.parser.next();
                let least = self.number()?;
                let most = if !self.parser.take(b',') {
                    least
                } else if self.parser.peek() == Some(b'}') {
                    usize::MAX
                } else {
                    self.number()?
                };
                if self.parser.peek() != Some(b'}') || most < least {
                    return None;
                }
                (least, most)
            }
            _ => return Some(node),
        };
        self.parser.next();
        let is_greedy = !self.parser.take(b'?');
        Some(Node::Repeat {
            node: Box::new(node),
            least,
            most,
            is_greedy,
            slots,
        })
    }

    fn number(&mut self) -> Option<usize> {
        let mut number = None;
        while let Some(digit) = self.parser.peek().filter(u8::is_ascii_digit) {
            self.parser.next();
            let digit = usize::from(digit - b'0');
            number = Some(number.unwrap_or(0) * 10 + digit).filter(|it| *it < 1_000_000);
            number?;
        }
        number
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{LAST, Set, fold, lower_case, upper_case};

    #[test]
    fn folds_every_unit_as_upper_case_says() {
        let upper: Vec<u16> = (0..=LAST).map(upper_case).collect();
        let changed = (0..=LAST).filter(|unit| upper[usize::from(*unit)] != *unit);
        assert!(changed.eq(lower_case().iter().map(|(unit, _)| *unit)));
        // An upper case is its own, so that a letter has the same one as each of the others.
        assert!(
            lower_case()
                .iter()
                .all(|(_, one)| upper[usize::from(*one)] == *one)
        );
        for (from, to) in [
            (0xe0, 0xe0),
            (0xb5, 0xff),
            (0x3b1, 0x3c9),
            (0x1c4, 0x1c6),
            (0x100, LAST),
        ] {
            let set = Set::new(fold(vec![(from, to)]).unwrap(), false);
            let ones: HashSet<u16> = upper[from.into()..=to.into()].iter().copied().collect();
            for unit in 0..=LAST {
                let one = upper[usize::from(unit)];
                let expected = ones.contains(&one);
                assert_eq!(
                    set.contains(unit),
                    expected,
                    "{unit:x} in {from:x} to {to:x}"
                );
            }
        }
    }
}

//! Finds a locale's pattern for the fields of a date that a program asks for: ICU's
//! `DateTimePatternGenerator`, which ECMA-402's `BestFitFormatMatcher` leaves to the engine.

use super::super::data::FIELD;

/// The kinds of fields, in the order of ICU's `UDateTimePatternField`.
const FIELDS: usize = 16;
const WEEKDAY: usize = 6;
const MONTH: usize = 3;
const YEAR: usize = 1;
const PERIOD: usize = 10;
const HOUR: usize = 11;
const MINUTE: usize = 12;
const SECOND: usize = 13;
const FRACTION: usize = 14;

const DATE_MASK: u32 = (1 << PERIOD) - 1;
const TIME_MASK: u32 = (1 << FIELDS) - 1 - DATE_MASK;

const NUMERIC: i32 = 0x100;
const NARROW: i32 = -0x101;
const SHORTER: i32 = -0x102;
const SHORT: i32 = -0x103;
const LONG: i32 = -0x104;
/// How far apart different letters for the same field are.
const DELTA: i32 = 0x10;

/// A letter's meaning from some length on: the letter, the field, the kind and the length.
type Row = (char, usize, i32, usize);

const ROWS: [Row; 65] = [
    ('G', 0, SHORT, 1),
    ('G', 0, LONG, 4),
    ('G', 0, NARROW, 5),
    ('y', YEAR, NUMERIC, 1),
    ('Y', YEAR, NUMERIC + DELTA, 1),
    ('u', YEAR, NUMERIC + 2 * DELTA, 1),
    ('r', YEAR, NUMERIC + 3 * DELTA, 1),
    ('U', YEAR, SHORT, 1),
    ('U', YEAR, LONG, 4),
    ('U', YEAR, NARROW, 5),
    ('M', MONTH, NUMERIC, 1),
    ('M', MONTH, SHORT, 3),
    ('M', MONTH, LONG, 4),
    ('M', MONTH, NARROW, 5),
    ('L', MONTH, NUMERIC + DELTA, 1),
    ('L', MONTH, SHORT - DELTA, 3),
    ('L', MONTH, LONG - DELTA, 4),
    ('L', MONTH, NARROW - DELTA, 5),
    ('l', MONTH, NUMERIC + DELTA, 1),
    ('E', WEEKDAY, SHORT, 1),
    ('E', WEEKDAY, LONG, 4),
    ('E', WEEKDAY, NARROW, 5),
    ('E', WEEKDAY, SHORTER, 6),
    ('c', WEEKDAY, NUMERIC + 2 * DELTA, 1),
    ('c', WEEKDAY, SHORT - 2 * DELTA, 3),
    ('c', WEEKDAY, LONG - 2 * DELTA, 4),
    ('c', WEEKDAY, NARROW - 2 * DELTA, 5),
    ('c', WEEKDAY, SHORTER - 2 * DELTA, 6),
    ('e', WEEKDAY, NUMERIC + DELTA, 1),
    ('e', WEEKDAY, SHORT - DELTA, 3),
    ('e', WEEKDAY, LONG - DELTA, 4),
    ('e', WEEKDAY, NARROW - DELTA, 5),
    ('e', WEEKDAY, SHORTER - DELTA, 6),
    ('d', 9, NUMERIC, 1),
    ('g', 9, NUMERIC + DELTA, 1),
    ('a', PERIOD, SHORT, 1),
    ('a', PERIOD, LONG, 4),
    ('a', PERIOD, NARROW, 5),
    ('b', PERIOD, SHORT - DELTA, 1),
    ('b', PERIOD, LONG - DELTA, 4),
    ('b', PERIOD, NARROW - DELTA, 5),
    ('B', PERIOD, SHORT - 3 * DELTA, 1),
    ('B', PERIOD, LONG - 3 * DELTA, 4),
    ('B', PERIOD, NARROW - 3 * DELTA, 5),
    ('H', HOUR, NUMERIC + 10 * DELTA, 1),
    ('k', HOUR, NUMERIC + 11 * DELTA, 1),
    ('h', HOUR, NUMERIC, 1),
    ('K', HOUR, NUMERIC + DELTA, 1),
    ('m', MINUTE, NUMERIC, 1),
    ('s', SECOND, NUMERIC, 1),
    ('A', SECOND, NUMERIC + DELTA, 1),
    ('S', FRACTION, NUMERIC, 1),
    ('v', 15, SHORT - 2 * DELTA, 1),
    ('v', 15, LONG - 2 * DELTA, 4),
    ('z', 15, SHORT, 1),
    ('z', 15, LONG, 4),
    ('Z', 15, NARROW - DELTA, 1),
    ('Z', 15, LONG - DELTA, 4),
    ('Z', 15, SHORT - DELTA, 5),
    ('O', 15, SHORT - DELTA, 1),
    ('O', 15, LONG - DELTA, 4),
    ('V', 15, SHORT - DELTA, 1),
    ('V', 15, LONG - DELTA, 2),
    ('V', 15, LONG - 1 - DELTA, 3),
    ('V', 15, LONG - 2 - DELTA, 4),
];

fn row(letter: char, length: usize) -> Option<&'static Row> {
    ROWS.iter().rfind(|row| row.0 == letter && row.3 <= length)
}

/// A piece of a pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Literal(String),
    Field(char, usize),
}

/// Splits a pattern into its fields and the texts between them.
pub fn items(pattern: &str) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    let mut is_quoted = false;
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            if chars.next_if_eq(&'\'').is_some() {
                push_literal(&mut items, '\'');
            } else {
                is_quoted = !is_quoted;
            }
        } else if !is_quoted && c.is_ascii_alphabetic() {
            let mut length = 1;
            while chars.next_if_eq(&c).is_some() {
                length += 1;
            }
            items.push(Item::Field(c, length));
        } else {
            push_literal(&mut items, c);
        }
    }
    items
}

fn push_literal(items: &mut Vec<Item>, c: char) {
    if let Some(Item::Literal(text)) = items.last_mut() {
        text.push(c);
    } else {
        items.push(Item::Literal(c.into()));
    }
}

fn append(items: &mut Vec<Item>, more: Vec<Item>) {
    for item in more {
        match (items.last_mut(), item) {
            (Some(Item::Literal(text)), Item::Literal(more)) => text.push_str(&more),
            (_, item) => items.push(item),
        }
    }
}

/// Puts pieces in place of `{0}`, `{1}` and `{2}`.
pub fn fill(pattern: &str, values: &[&[Item]]) -> Vec<Item> {
    let mut result = Vec::new();
    let mut rest = pattern;
    // ICU reads the pattern around the values as a date pattern again, so its quotes count.
    while let Some(start) = rest.find('{') {
        append(&mut result, items(&rest[..start]));
        let index = rest[start + 1..]
            .chars()
            .next()
            .and_then(|c| c.to_digit(10));
        if let Some(value) = index.and_then(|index| values.get(index as usize)) {
            append(&mut result, value.to_vec());
        }
        rest = rest.get(start + 3..).unwrap_or_default();
    }
    append(&mut result, items(rest));
    result
}

/// The fields that a pattern has or a program asks for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Skeleton {
    kinds: [i32; FIELDS],
    /// The letter of each field and how often it is written.
    letters: [(char, usize); FIELDS],
    has_default_period: bool,
    /// Whether the length of the hour matters.
    matches_hour: bool,
}

impl Skeleton {
    fn new<'i>(items: impl IntoIterator<Item = &'i Item>) -> Self {
        let mut own = Self::default();
        for item in items {
            let &Item::Field(letter, length) = item else {
                continue;
            };
            if letter == 'a' {
                continue;
            }
            if let Some(&(_, field, kind, _)) = row(letter, length) {
                own.letters[field] = (letter, length);
                own.kinds[field] = if kind > 0 {
                    kind + i32::try_from(length).unwrap_or(0)
                } else {
                    kind
                };
            }
        }
        if own.has(MINUTE) && own.has(FRACTION) && !own.has(SECOND) {
            own.letters[SECOND] = ('s', 1);
            own.kinds[SECOND] = NUMERIC;
        }
        if own.has(HOUR) {
            if matches!(own.letters[HOUR].0, 'h' | 'K') {
                if !own.has(PERIOD) {
                    own.letters[PERIOD] = ('a', 1);
                    own.kinds[PERIOD] = SHORT;
                    own.has_default_period = true;
                }
            } else {
                own.letters[PERIOD] = ('\0', 0);
                own.kinds[PERIOD] = 0;
            }
        }
        own
    }

    fn has(&self, field: usize) -> bool {
        self.letters[field].1 != 0
    }

    fn mask(&self) -> u32 {
        (0..FIELDS)
            .filter(|field| self.kinds[*field] != 0)
            .map(|field| 1 << field)
            .sum()
    }

    /// The same for skeletons that only differ in the length of numbers.
    fn base(&self) -> [(char, usize); FIELDS] {
        let mut base = self.letters;
        for (letter, length) in &mut base {
            if let Some(row) = row(*letter, *length) {
                *length = row.3;
            }
        }
        if self.has_default_period {
            base[PERIOD] = ('\0', 0);
        }
        base
    }

    /// How different another skeleton is, with what it lacks.
    fn distance(&self, other: &Self, mask: u32) -> (i32, u32) {
        let mut distance = 0;
        let mut missing = 0;
        for field in 0..FIELDS {
            let own = if mask & (1 << field) == 0 {
                0
            } else {
                self.kinds[field]
            };
            let other = other.kinds[field];
            distance += if own == other {
                0
            } else if own == 0 {
                0x10000
            } else if other == 0 {
                missing |= 1 << field;
                0x1000
            } else {
                (own - other).abs()
            };
        }
        (distance, missing)
    }
}

/// The fields of a pattern in ICU's order, without an `a` that the hour implies.
pub fn skeleton(pattern: &[Item]) -> String {
    let own = Skeleton::new(pattern);
    let letters = own.letters.iter().enumerate();
    letters
        .filter(|(field, _)| !(*field == PERIOD && own.has_default_period))
        .map(|(_, (letter, length))| letter.to_string().repeat(*length))
        .collect()
}

/// A pattern and the fields it is for.
#[derive(Debug)]
struct Entry {
    skeleton: Skeleton,
    base: [(char, usize); FIELDS],
    pattern: Vec<Item>,
    /// Whether the locale's data has the skeleton, rather than it being that of the pattern.
    is_specified: bool,
}

/// The patterns of a locale and calendar.
#[derive(Debug)]
pub struct Generator {
    entries: Vec<Entry>,
    /// How a date and a time are put together, from the longest to the shortest.
    glue: Vec<&'static str>,
    /// How each field is added that no pattern has together with the others.
    append: Vec<&'static str>,
    names: Vec<&'static str>,
    decimal: &'static str,
}

/// The data of a [`Generator`], with fields as `cldr.mjs` joins them.
pub struct Patterns {
    pub date: &'static str,
    pub time: &'static str,
    pub available: &'static str,
    pub glue: &'static str,
    pub append: &'static str,
    pub names: &'static str,
    pub decimal: &'static str,
}

impl Generator {
    pub fn new(patterns: &Patterns) -> Self {
        let mut own = Self {
            entries: Vec::new(),
            glue: patterns.glue.split(FIELD).collect(),
            append: patterns.append.split(FIELD).collect(),
            names: patterns.names.split(FIELD).collect(),
            decimal: patterns.decimal,
        };
        for letter in "GyMEdHmsSv".chars() {
            own.add(vec![Item::Field(letter, 1)], None, false);
        }
        // The only pattern whose skeleton has an `a`.
        let mut period = Skeleton::default();
        period.letters[PERIOD] = ('a', 1);
        period.kinds[PERIOD] = SHORT;
        own.entries.push(Entry {
            base: period.base(),
            skeleton: period,
            pattern: vec![Item::Field('a', 1)],
            is_specified: false,
        });
        let dates = patterns.date.split(FIELD);
        for (date, time) in dates.zip(patterns.time.split(FIELD)) {
            own.add(items(date), None, false);
            own.add(items(time), None, false);
        }
        for field in patterns.available.split(FIELD) {
            if let Some((skeleton, pattern)) = field.split_once(':') {
                own.add(items(pattern), Some(Skeleton::new(&items(skeleton))), true);
            }
        }
        own.order();
        own
    }

    fn add(&mut self, pattern: Vec<Item>, specified: Option<Skeleton>, overrides: bool) {
        let is_specified = specified.is_some();
        let skeleton = specified.unwrap_or_else(|| Skeleton::new(&pattern));
        let base = skeleton.base();
        let same_base = self.entries.iter().find(|entry| entry.base == base);
        if let Some(entry) = same_base
            && !overrides
            && (!entry.is_specified || is_specified)
        {
            return;
        }
        let same = self
            .entries
            .iter()
            .find(|entry| entry.skeleton.letters == skeleton.letters);
        if let Some(entry) = same
            && (!overrides || (is_specified && entry.is_specified))
        {
            return;
        }
        let entry = Entry {
            skeleton,
            base,
            pattern,
            is_specified,
        };
        let twin = self
            .entries
            .iter_mut()
            .find(|own| own.base == base && own.skeleton.kinds == entry.skeleton.kinds);
        match twin {
            Some(twin) => {
                twin.pattern = entry.pattern;
                twin.is_specified = is_specified;
            }
            None => self.entries.push(entry),
        }
    }

    /// Puts the patterns in the order that ICU looks through them: by the first letter.
    fn order(&mut self) {
        self.entries.sort_by_key(|entry| {
            let first = entry.base.iter().find(|(_, length)| *length != 0);
            first.map_or('\0', |(letter, _)| *letter)
        });
    }

    /// The pattern that is most like a skeleton, and the fields it lacks.
    fn best(&self, skeleton: &Skeleton, mask: u32) -> Option<(&Entry, u32)> {
        let mut best: Option<(&Entry, i32, u32)> = None;
        for entry in &self.entries {
            let (distance, missing) = skeleton.distance(&entry.skeleton, mask);
            let is_better = best.is_none_or(|(_, least, others)| {
                distance < least || (distance == least && others < missing)
            });
            if is_better {
                best = Some((entry, distance, missing));
                if distance == 0 {
                    break;
                }
            }
        }
        best.map(|(entry, _, missing)| (entry, missing))
    }

    /// Gives a pattern's fields the lengths that the skeleton asks for.
    fn adjust(
        &self,
        pattern: &[Item],
        specified: Option<&Skeleton>,
        skeleton: &Skeleton,
        adds_fraction: bool,
    ) -> Vec<Item> {
        let mut result = Vec::new();
        for item in pattern {
            let &Item::Field(letter, length) = item else {
                append(&mut result, vec![item.clone()]);
                continue;
            };
            let Some(&(_, field, kind, _)) = row(letter, length) else {
                result.push(item.clone());
                continue;
            };
            if adds_fraction && field == SECOND {
                result.push(item.clone());
                append(&mut result, vec![Item::Literal(self.decimal.into())]);
                let (letter, length) = skeleton.letters[FRACTION];
                result.push(Item::Field(letter, length));
                continue;
            }
            if skeleton.kinds[field] == 0 {
                result.push(item.clone());
                continue;
            }
            let (wanted, mut wanted_length) = skeleton.letters[field];
            if wanted == 'E' && wanted_length < 3 {
                wanted_length = 3;
            }
            let mut own_length = wanted_length;
            if matches!(field, MINUTE | SECOND) || (field == HOUR && !skeleton.matches_hour) {
                own_length = length;
            } else if let Some(specified) = specified
                && !matches!(wanted, 'c' | 'e')
            {
                let is_numeric = kind > 0;
                let wants_numeric = skeleton.kinds[field] > 0;
                if specified.letters[field].1 == wanted_length || is_numeric != wants_numeric {
                    own_length = length;
                }
            }
            let keeps_letter =
                matches!(field, HOUR | MONTH | WEEKDAY) || (field == YEAR && wanted != 'Y');
            let mut own = if keeps_letter { letter } else { wanted };
            if own == 'E' && own_length < 3 {
                own = 'e';
            }
            result.push(Item::Field(own, own_length));
        }
        result
    }

    /// The best pattern for some fields, with those added that no single pattern has.
    fn appended(&self, skeleton: &Skeleton, fields: u32) -> Vec<Item> {
        if fields == 0 {
            return Vec::new();
        }
        let Some((entry, mut missing)) = self.best(skeleton, fields) else {
            return Vec::new();
        };
        let specified = |entry: &'_ Entry| entry.is_specified.then(|| entry.skeleton.clone());
        let mut own = specified(entry);
        let mut result = self.adjust(&entry.pattern, own.as_ref(), skeleton, false);
        let (second, fraction) = (1 << SECOND, 1 << FRACTION);
        while missing != 0 {
            if missing & (second | fraction) == fraction
                && fields & (second | fraction) == second | fraction
            {
                result = self.adjust(&result, own.as_ref(), skeleton, true);
                missing &= !fraction;
                continue;
            }
            let start = missing;
            let Some((entry, still_missing)) = self.best(skeleton, missing) else {
                break;
            };
            own = specified(entry);
            let next = self.adjust(&entry.pattern, own.as_ref(), skeleton, false);
            missing = still_missing;
            let found = start & !missing;
            let top = found.checked_ilog2().unwrap_or(0) as usize;
            let pattern = self.append.get(top).copied().unwrap_or_default();
            if !pattern.is_empty() {
                let name = self.names.get(top).copied().unwrap_or_default();
                let name = [Item::Literal(name.into())];
                result = fill(pattern, &[&result, &next, &name]);
            }
            // ICU stops here, whatever is still missing.
            break;
        }
        result
    }

    /// The pattern for a skeleton, such as `yMMMd` for a short month's name between numbers.
    /// The hour can have the length of the skeleton's or of the locale's pattern.
    pub fn best_pattern(&self, skeleton: &str, matches_hour: bool) -> Vec<Item> {
        let mut skeleton = Skeleton::new(&items(skeleton));
        skeleton.matches_hour = matches_hour;
        let mask = skeleton.mask();
        if let Some((entry, 0)) = self.best(&skeleton, u32::MAX)
            && entry.skeleton.mask() & !mask == 0
        {
            let own = entry.is_specified.then_some(&entry.skeleton);
            return self.adjust(&entry.pattern, own, &skeleton, false);
        }
        let date = self.appended(&skeleton, mask & DATE_MASK);
        let time = self.appended(&skeleton, mask & TIME_MASK);
        if date.is_empty() || time.is_empty() {
            return if date.is_empty() { time } else { date };
        }
        let length = match row_length(&skeleton) {
            4 if skeleton.has(WEEKDAY) => 0,
            4 => 1,
            3 => 2,
            _ => 3,
        };
        fill(
            self.glue.get(length).copied().unwrap_or("{1} {0}"),
            &[&time, &date],
        )
    }
}

/// The least length of a month that is written the same.
fn row_length(skeleton: &Skeleton) -> usize {
    skeleton.base()[MONTH].1
}

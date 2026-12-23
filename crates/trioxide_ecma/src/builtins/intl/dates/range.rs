//! Writes two dates as a range, as ICU's `DateIntervalFormat` does.

use super::{
    super::data::FIELD,
    format::{Formatter, Moment, Part, Piece, calendar_value, kind},
    pattern::{Generator, Item, fill, items, skeleton},
};

/// The fields in which two dates can differ, from the largest one.
const ERA: usize = 0;
const YEAR: usize = 1;
const MONTH: usize = 2;
const DAY: usize = 3;
const PERIOD: usize = 4;
const HOUR: usize = 5;
const MINUTE: usize = 6;
const COUNT: usize = 9;

/// Their letters in patterns.
const LETTERS: [char; COUNT] = ['G', 'y', 'M', 'd', 'a', 'h', 'm', 's', 'S'];

/// Where a part of a formatted range comes from.
pub type Source = &'static str;

/// How to write two dates whose largest difference is in some field.
#[derive(Debug, Clone, Default)]
enum Interval {
    /// Both dates in full, or only one if the difference doesn't show.
    #[default]
    None,
    /// Both dates in full, with more fields than for a single one.
    Full(Formatter),
    /// What to write of the first and of the second date.
    Split(Formatter, Formatter),
}

/// The patterns of a format for ranges.
#[derive(Debug)]
pub struct Range {
    /// For a single date.
    single: Formatter,
    intervals: [Interval; COUNT],
    /// The text around both dates.
    fallback: &'static str,
    /// If the format has a date and a time, how to put them together and each on its own.
    halves: Option<Halves>,
}

#[derive(Debug)]
struct Halves {
    glue: &'static str,
    date: Formatter,
    time: Formatter,
}

/// The locale's patterns for ranges, by skeleton and field.
struct Known {
    intervals: Vec<(&'static str, char, &'static str)>,
}

/// How a skeleton differs from the one that is most like it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Difference {
    None,
    /// In the length of fields.
    Length,
    /// In the letters for the same field.
    Letter,
    /// In the fields.
    Field,
}

fn count(skeleton: &str, letter: char) -> usize {
    skeleton.matches(letter).count()
}

/// The skeleton with letters that the data's skeletons have.
fn usual_letters(skeleton: &str) -> String {
    let letters = skeleton
        .chars()
        .filter(|letter| !matches!(letter, 'a' | 'b'));
    let usual = letters.map(|letter| match letter {
        'z' => 'v',
        'k' => 'H',
        'K' => 'h',
        letter => letter,
    });
    usual.collect()
}

impl Known {
    fn new(locale: &str, calendar: &str) -> Self {
        let own = calendar_value(locale, calendar, "intervals").unwrap_or_default();
        let intervals = own.split(FIELD).filter_map(|entry| {
            let (key, pattern) = entry.split_once(':')?;
            let (skeleton, field) = key.split_once('/')?;
            Some((skeleton, field.chars().next()?, pattern))
        });
        Self {
            intervals: intervals.collect(),
        }
    }

    fn find(&self, skeleton: &str, field: usize) -> Option<&'static str> {
        self.intervals
            .iter()
            .find(|(own, letter, _)| {
                let letter = match letter {
                    'H' => 'h',
                    'B' => 'a',
                    letter => *letter,
                };
                *own == skeleton && letter == LETTERS[field]
            })
            .map(|(_, _, pattern)| *pattern)
    }

    /// The skeleton that is most like another one.
    fn best(&self, skeleton: &str) -> Option<(&'static str, Difference)> {
        let usual = usual_letters(skeleton);
        let mut best: Option<(i32, &'static str, Difference)> = None;
        for (own, _, _) in &self.intervals {
            if best.is_some_and(|(_, best, _)| best == *own) {
                continue;
            }
            let mut difference = Difference::Length;
            let mut distance = 0;
            for letter in ('A'..='Z').chain('a'..='z') {
                let (wanted, has) = (count(&usual, letter), count(own, letter));
                distance += if wanted == has {
                    0
                } else if wanted == 0 || has == 0 {
                    difference = Difference::Field;
                    0x1000
                } else if letter == 'M' && (wanted <= 2) != (has <= 2) {
                    0x100
                } else {
                    i32::try_from(wanted.abs_diff(has)).unwrap_or(0)
                };
            }
            if distance == 0 {
                difference = Difference::None;
            }
            if best.is_none_or(|(least, _, _)| distance < least) {
                best = Some((distance, own, difference));
            }
        }
        best.map(|(_, own, difference)| {
            let has_others = usual != skeleton && difference != Difference::Field;
            (
                own,
                if has_others {
                    Difference::Letter
                } else {
                    difference
                },
            )
        })
    }
}

/// Gives the fields of a range's pattern the lengths and letters of a skeleton.
fn adjust(pattern: &mut [Item], wanted: &str, best: &str) {
    for item in pattern {
        let Item::Field(letter, length) = item else {
            continue;
        };
        let in_skeleton = if *letter == 'L' { 'M' } else { *letter };
        let own = count(best, in_skeleton).max(usize::from(in_skeleton == 'a'));
        let (from, to) = (own, count(wanted, in_skeleton));
        if from == *length && to > from {
            *length = to;
        }
        let other = match letter {
            'v' => 'z',
            'H' => 'k',
            'h' => 'K',
            'a' => 'b',
            _ => continue,
        };
        if wanted.contains(other) {
            *letter = other;
        }
    }
}

/// The skeletons of the date and of the time in one, each as it is and in the form that is
/// looked up.
#[derive(Default)]
struct Skeletons {
    date: String,
    time: String,
    usual_date: String,
    usual_time: String,
}

impl Skeletons {
    fn new(skeleton: &str) -> Self {
        let mut own = Self::default();
        let mut hour = None;
        for letter in skeleton.chars() {
            let is_date = matches!(
                letter,
                'E' | 'd' | 'M' | 'y' | 'G' | 'Y' | 'u' | 'L' | 'e' | 'c' | 'U' | 'r'
            );
            // As ICU, has no use for offsets here.
            if letter == 'O' {
                continue;
            }
            if is_date {
                own.date.push(letter);
            } else {
                own.time.push(letter);
            }
            match letter {
                'E' | 'd' | 'M' | 'y' | 'm' | 'z' | 'v' => {}
                'h' | 'H' | 'k' | 'K' => hour = Some(letter),
                _ if is_date => own.usual_date.push(letter),
                'a' => {}
                _ => own.usual_time.push(letter),
            }
        }
        let mut add = |letter: char, least: usize, most: usize| {
            let length = count(skeleton, letter);
            if length > 0 {
                let length = if length < least { 1 } else { length.min(most) };
                own.usual_date.extend(std::iter::repeat_n(letter, length));
            }
        };
        add('y', 1, 4);
        add('M', 3, 5);
        add('E', 4, 5);
        add('d', 2, 1);
        own.usual_time.extend(hour);
        let others = ['m', 'z', 'v'].into_iter();
        own.usual_time
            .extend(others.filter(|letter| skeleton.contains(*letter)));
        own
    }
}

/// Writes the hour of a skeleton with one letter, and the period of the day after it.
fn normalize_hours(skeleton: &str, generator: &Generator) -> String {
    let hour_letter = |letter: &char| matches!(letter, 'h' | 'H' | 'k' | 'K');
    let Some(hour) = skeleton.chars().find(hour_letter) else {
        return skeleton.into();
    };
    let is_period = |letter: &char| matches!(letter, 'a' | 'b' | 'B');
    let usual = generator.best_pattern(&hour.to_string(), false);
    let period = letters(&usual)
        .find(|letter| matches!(letter, 'b' | 'B'))
        .or_else(|| skeleton.chars().find(is_period))
        .unwrap_or('a');
    let length = match skeleton.chars().filter(is_period).count() {
        5.. => 5,
        3.. => 3,
        _ => 1,
    };
    let mut own = String::new();
    for letter in skeleton.chars().filter(|letter| !is_period(letter)) {
        if !hour_letter(&letter) {
            own.push(letter);
        } else if !own.contains(letter) {
            own.push(letter);
            if matches!(letter, 'h' | 'K') {
                own.extend(std::iter::repeat_n(period, length));
            }
        }
    }
    own
}

/// Whether a pattern has no field as small as this one.
fn is_ignored(letters: impl IntoIterator<Item = char>, field: usize) -> bool {
    let level = |letter: char| match letter {
        'y' | 'Y' | 'u' | 'U' | 'r' => 10,
        'M' | 'L' => 20,
        'd' | 'E' | 'c' | 'e' => 30,
        'a' => 40,
        'h' | 'H' | 'k' | 'K' => 50,
        'm' => 60,
        's' => 70,
        'S' => 80,
        _ => 0,
    };
    letters
        .into_iter()
        .all(|letter| level(letter) < level(LETTERS[field]))
}

fn letters(pattern: &[Item]) -> impl Iterator<Item = char> {
    pattern.iter().filter_map(|item| match item {
        Item::Field(letter, _) => Some(*letter),
        Item::Literal(_) => None,
    })
}

/// Splits a range's pattern before the first field that it already has.
fn split(mut pattern: Vec<Item>) -> (Vec<Item>, Vec<Item>) {
    let own: Vec<char> = letters(&pattern).collect();
    let at = pattern.iter().scan(0, |seen, item| {
        let Item::Field(letter, _) = item else {
            return Some(false);
        };
        *seen += 1;
        Some(own[..*seen - 1].contains(letter))
    });
    let at = at.collect::<Vec<_>>().iter().position(|is_again| *is_again);
    let second = pattern.split_off(at.unwrap_or(pattern.len()));
    (pattern, second)
}

/// Builds the patterns of a [`Range`].
struct Builder<'b> {
    single: &'b Formatter,
    generator: &'b Generator,
    hour: Option<char>,
    known: Known,
    intervals: [Interval; COUNT],
}

impl Builder<'_> {
    fn best_pattern(&self, skeleton: &str) -> Vec<Item> {
        let mut pattern = self.generator.best_pattern(skeleton, false);
        for item in &mut pattern {
            if let (Item::Field(letter @ ('h' | 'H' | 'k' | 'K'), _), Some(hour)) =
                (item, self.hour)
            {
                *letter = hour;
            }
        }
        pattern
    }

    fn set(&mut self, field: usize, pattern: Vec<Item>) {
        let (first, second) = split(pattern);
        let single = self.single;
        self.intervals[field] =
            Interval::Split(single.with_pattern(first), single.with_pattern(second));
    }

    fn set_full(&mut self, field: usize, skeleton: &str) {
        let pattern = self.best_pattern(skeleton);
        self.intervals[field] = Interval::Full(self.single.with_pattern(pattern));
    }

    /// Finds the pattern for a field. The result has the skeletons for larger fields, if this
    /// one had to be added.
    fn find(
        &mut self,
        field: usize,
        wanted: &str,
        best: &'static str,
        difference: Difference,
        can_extend: bool,
    ) -> Option<(String, String)> {
        let (mut best, mut difference) = (best.to_owned(), difference);
        let mut found = self.known.find(&best, field);
        let mut extended = None;
        if found.is_none() {
            if is_ignored(best.chars(), field) {
                return None;
            }
            if field == PERIOD {
                found = self.known.find(&best, HOUR);
            } else if can_extend {
                let letter = LETTERS[field];
                let (own_wanted, own_best) =
                    (format!("{letter}{wanted}"), format!("{letter}{best}"));
                found = self.known.find(&own_best, field);
                if found.is_none()
                    && difference == Difference::None
                    && let Some((other, own)) = self.known.best(&own_best)
                    && own != Difference::Field
                {
                    found = self.known.find(other, field);
                    best = other.into();
                    difference = own;
                }
                extended = Some((own_wanted, own_best));
            }
        }
        let mut pattern = items(found?);
        if difference != Difference::None {
            adjust(&mut pattern, wanted, &best);
        }
        self.set(field, pattern);
        extended
    }

    /// Finds the patterns that the locale has. The result is whether it has any.
    fn find_all(&mut self, skeletons: &Skeletons) -> bool {
        let is_time = !skeletons.usual_time.is_empty();
        let wanted = if is_time {
            &skeletons.usual_time
        } else {
            &skeletons.usual_date
        };
        let Some((best, difference)) = self
            .known
            .best(wanted)
            .filter(|(_, difference)| *difference != Difference::Field)
        else {
            return false;
        };
        if is_time {
            for field in [MINUTE, HOUR, PERIOD] {
                self.find(field, wanted, best, difference, false);
            }
            return true;
        }
        self.find(DAY, wanted, best, difference, true);
        let extended = self.find(MONTH, wanted, best, difference, true);
        let (wanted, best) = match extended {
            Some((wanted, own_best)) => {
                let known = self.known.intervals.iter();
                let mut names = known.map(|(skeleton, _, _)| *skeleton);
                (wanted, names.find(|own| *own == own_best).unwrap_or(best))
            }
            None => (wanted.clone(), best),
        };
        self.find(YEAR, &wanted, best, difference, true);
        self.find(ERA, &wanted, best, difference, true);
        true
    }
}

/// The first two moments' largest difference.
fn largest_difference(first: &Moment, second: &Moment) -> Option<usize> {
    let fields = |moment: &Moment| {
        let day = &moment.day;
        [
            day.era.unwrap_or(0),
            day.year,
            i64::try_from(day.month).unwrap_or(0),
            day.number,
            moment.hour / 12,
            moment.hour % 12,
            moment.minute,
            moment.second,
            moment.millisecond,
        ]
    };
    let second = fields(second);
    fields(first).iter().zip(second).position(|(a, b)| *a != b)
}

impl Range {
    /// The ranges of a format with the patterns of a locale.
    pub fn new(
        locale: &str,
        single: &Formatter,
        generator: &Generator,
        glue: &'static str,
    ) -> Self {
        let whole = skeleton(&single.pattern);
        let own = normalize_hours(&whole, generator);
        let hour = letters(&single.pattern).find(|letter| matches!(letter, 'h' | 'H' | 'k' | 'K'));
        let mut builder = Builder {
            single,
            generator,
            hour,
            known: Known::new(locale, &single.calendar),
            intervals: Default::default(),
        };
        let skeletons = Skeletons::new(&own);
        let Skeletons { date, time, .. } = &skeletons;
        let (has_date, has_time) = (!date.is_empty(), !time.is_empty());
        let is_found = builder.find_all(&skeletons);
        if has_time && !has_date {
            let full = format!("yMd{time}");
            for field in [DAY, MONTH, YEAR] {
                builder.set_full(field, &full);
            }
            builder.set_full(ERA, &format!("G{full}"));
        } else if has_time && is_found {
            let mut full = own.clone();
            for field in [DAY, MONTH, YEAR, ERA] {
                if !date.contains(LETTERS[field]) {
                    full.insert(0, LETTERS[field]);
                    builder.set_full(field, &full);
                }
            }
            let day = builder.best_pattern(date);
            for field in [PERIOD, HOUR, MINUTE] {
                if let Interval::Split(first, second) = &builder.intervals[field] {
                    let time = [&first.pattern[..], &second.pattern[..]].concat();
                    let pattern = fill(glue, &[&time, &day]);
                    builder.set(field, pattern);
                }
            }
        }
        let halves = (has_date && has_time).then(|| Halves {
            glue,
            date: single.with_pattern(builder.best_pattern(&skeletons.usual_date)),
            time: single.with_pattern(builder.best_pattern(&skeletons.usual_time)),
        });
        Self {
            single: single.with_pattern(builder.best_pattern(&whole)),
            fallback: calendar_value(locale, &single.calendar, "interval").unwrap_or("{0} – {1}"),
            halves,
            intervals: builder.intervals,
        }
    }

    /// The parts of a range with where they are from, or nothing if both dates are written the
    /// same.
    pub fn parts(&self, first: f64, second: f64) -> Option<Vec<(Part, Source)>> {
        let moments = [self.single.moment(first), self.single.moment(second)];
        let field = largest_difference(&moments[0], &moments[1])?;
        let pieces = match &self.intervals[field] {
            Interval::None if is_ignored(letters(&self.single.pattern), field) => return None,
            Interval::None => match &self.halves {
                Some(halves) if field >= PERIOD => {
                    let time = self.both(&halves.time, &moments);
                    let date = halves.date.pieces(&moments[0]);
                    fill_text(halves.glue, [time, date])
                }
                _ => self.both(&self.single, &moments),
            },
            Interval::Full(formatter) => self.both(formatter, &moments),
            Interval::Split(start, end) => {
                let mut pieces = start.pieces(&moments[0]);
                pieces.extend(end.pieces(&moments[1]));
                pieces
            }
        };
        sources(&pieces)
    }

    fn both(&self, formatter: &Formatter, moments: &[Moment; 2]) -> Vec<Piece> {
        fill_text(
            self.fallback,
            moments.each_ref().map(|own| formatter.pieces(own)),
        )
    }
}

/// Puts formatted dates in place of `{0}` and `{1}`.
fn fill_text(pattern: &str, values: [Vec<Piece>; 2]) -> Vec<Piece> {
    let mut values = values.map(Some);
    let mut pieces = Vec::new();
    let mut rest = pattern;
    while let Some((before, after)) = rest.split_once('{') {
        pieces.push((None, before.to_owned()));
        let index = usize::from(after.starts_with('1'));
        pieces.extend(values[index].take().into_iter().flatten());
        rest = after.get(2..).unwrap_or_default();
    }
    pieces.push((None, rest.to_owned()));
    pieces
}

/// Tells which parts are of only one of the dates: those from the first field that is there
/// twice to the last one.
fn sources(pieces: &[Piece]) -> Option<Vec<(Part, Source)>> {
    let mut spans: Option<[(usize, usize); 2]> = None;
    for (at, (letter, _)) in pieces.iter().enumerate() {
        let Some(letter) = letter else {
            continue;
        };
        let again = pieces[at + 1..]
            .iter()
            .position(|(own, _)| own.as_ref() == Some(letter));
        if let Some(again) = again {
            let own = [at, at + 1 + again];
            let spans = spans.get_or_insert(own.map(|at| (at, at)));
            for (span, at) in spans.iter_mut().zip(own) {
                *span = (span.0.min(at), span.1.max(at));
            }
        }
    }
    let spans = spans?;
    let source = |from: usize, to: usize| {
        let is_in = |(start, end): (usize, usize)| start <= from && to <= end;
        if is_in(spans[0]) {
            "startRange"
        } else if is_in(spans[1]) {
            "endRange"
        } else {
            "shared"
        }
    };
    let mut parts = Vec::new();
    let mut literal: Option<(usize, String)> = None;
    for (at, (letter, text)) in pieces.iter().enumerate() {
        if text.is_empty() {
            continue;
        }
        let Some(letter) = letter else {
            literal
                .get_or_insert_with(|| (at, String::new()))
                .1
                .push_str(text);
            continue;
        };
        if let Some((from, text)) = literal.take() {
            parts.push((("literal", text), source(from, at - 1)));
        }
        parts.push(((kind(*letter), text.clone()), source(at, at)));
    }
    if let Some((from, text)) = literal {
        parts.push((("literal", text), source(from, pieces.len())));
    }
    Some(parts)
}

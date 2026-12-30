//! `RegExp` (ECMA-262 §22.2). Most patterns run in matchers of its own, the others
//! in the `regress` crate, which also checks their syntax.

mod backtracking;
pub(crate) mod held;
mod pattern;
mod rewrite;
mod simple;

use std::{
    cell::{OnceCell, RefCell},
    fmt,
    rc::Rc,
};

use regress::{Flags, Match, Range, Regex};
use rustc_hash::FxHashMap;

use self::{
    backtracking::{Names, Program, Slots as Groups, UNSET},
    rewrite::{has_wide, rewrite},
    simple::{First, Simple},
};

use crate::{
    Attributes, Call, Completion, JsString, Method, Object, Property, PropertyKey, StringBuilder,
    Symbol, Value,
    builtins::{
        Slots,
        iterator::{self, Brand},
        string::{Substitution, get_substitution},
    },
    create_array_from_list, error,
    function::{self, get_prototype_from_constructor},
    get_v, get_v_at, is_regexp, key,
    list::OptionalString,
    literal,
    operations::{check_length, set, species_constructor, to_length},
    realm::{Intrinsics, intrinsics, is_original},
    same_value, site,
    site::Site,
    string::Units,
    to_boolean, to_integer_or_infinity, to_object, to_string, to_uint32,
};

/// `[[OriginalSource]]`, `[[OriginalFlags]]` and `[[RegExpMatcher]]`.
pub struct RegExp {
    pub(crate) source: JsString,
    pub(crate) flags: JsString,
    /// What the compiler wrote for texts of one byte for each code unit. It runs instead of
    /// `engines`, which are made for the first other text then.
    matcher: Option<Matcher>,
    engines: OnceCell<Engines>,
    names: Option<Names>,
    /// The flags `g` and `y`.
    is_global: bool,
    is_sticky: bool,
    /// Whether it has one of the flags `u` and `v`.
    is_unicode: bool,
}

/// What can match a pattern at run time.
struct Engines {
    /// Made when a text needs it. What runs instead matches most.
    regex: OnceCell<Regex>,
    /// What runs instead of `regex`, if the pattern is that simple.
    simple: Option<Simple>,
    /// What runs instead of `regex` otherwise, if it can.
    program: Option<Program>,
    /// What the text has to start with, if a match is only possible there.
    first: Option<First>,
    is_ascii_safe: bool,
}

/// What the compiler writes for a pattern in a program.
#[derive(Clone, Copy)]
pub struct Matcher {
    find: Find,
    groups: usize,
    names: &'static [(&'static str, usize)],
}

/// Finds the first match at or after an index, or only one there if the third argument is true, and
/// sets where each group starts and ends if there is room for that.
pub type Find = fn(&[u8], usize, bool, &mut [usize]) -> Option<(usize, usize)>;

impl Matcher {
    /// One for a pattern with this many groups, some of which have names.
    pub const fn new(find: Find, groups: usize, names: &'static [(&'static str, usize)]) -> Self {
        Self {
            find,
            groups,
            names,
        }
    }
}

impl fmt::Debug for RegExp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "/{}/{}", self.source, self.flags)
    }
}

/// Each flag with its property.
const FLAGS: [(char, &str); 8] = [
    ('d', "hasIndices"),
    ('g', "global"),
    ('i', "ignoreCase"),
    ('m', "multiline"),
    ('s', "dotAll"),
    ('u', "unicode"),
    ('v', "unicodeSets"),
    ('y', "sticky"),
];

/// A match.
enum Found {
    /// Without groups.
    Simple(Range),
    /// With where each group starts and ends.
    Own(Range, Groups, Option<Names>),
    Grouped(Match),
}

/// A match that a function replaces.
#[expect(missing_debug_implementations, reason = "programs only get its parts")]
pub struct Replaced<'t> {
    found: Found,
    text: &'t JsString,
}

impl Replaced<'_> {
    /// The whole match for 0, or what a group matched that every match has.
    pub fn text(&self, index: usize) -> JsString {
        self.found
            .group(index)
            .map_or_else(JsString::empty, |it| self.text.substring(it.start, it.end))
    }

    /// What a group matched, if anything.
    pub fn part(&self, index: usize) -> OptionalString {
        match self.found.group(index) {
            Some(range) => self.text.substring(range.start, range.end).into(),
            None => OptionalString::UNDEFINED,
        }
    }

    /// Where the match starts.
    #[expect(clippy::cast_precision_loss, reason = "texts are shorter than 2 ** 53")]
    pub fn position(&self) -> f64 {
        self.found.start() as f64
    }

    /// The text that is searched.
    pub fn whole(&self) -> JsString {
        self.text.clone()
    }
}

impl Found {
    fn start(&self) -> usize {
        match self {
            Self::Simple(range) | Self::Own(range, ..) => range.start,
            Self::Grouped(found) => found.start(),
        }
    }

    fn end(&self) -> usize {
        match self {
            Self::Simple(range) | Self::Own(range, ..) => range.end,
            Self::Grouped(found) => found.end(),
        }
    }

    /// How many groups there are, without the whole match.
    fn count(&self) -> usize {
        match self {
            Self::Simple(_) => 0,
            Self::Own(_, slots, _) => slots.len() / 2,
            Self::Grouped(found) => found.captures.len(),
        }
    }

    /// What a group matched. The whole match is 0.
    fn group(&self, index: usize) -> Option<Range> {
        let Some(group) = index.checked_sub(1) else {
            return Some(self.start()..self.end());
        };
        match self {
            Self::Simple(_) => None,
            Self::Own(_, slots, _) => backtracking::group(slots.get(2 * group..2 * group + 2)?),
            Self::Grouped(found) => found.captures.get(group)?.clone(),
        }
    }

    /// The whole match, and those of the groups.
    fn groups(&self) -> impl Iterator<Item = Option<Range>> {
        (0..=self.count()).map(|index| self.group(index))
    }

    fn last_group(&self) -> Option<Range> {
        match self.count() {
            0 => None,
            last => self.group(last),
        }
    }
}

/// How `regress` reads a pattern, and whether that has a wide character as `has_wide` says. Without
/// `is_fast`, only its syntax is checked: making it fast takes most of the time.
fn read(source: &JsString, flags: &str, is_fast: bool) -> Completion<(Regex, bool)> {
    let points: Vec<u32> = if flags.contains(['u', 'v']) {
        let mut index = 0;
        std::iter::from_fn(|| {
            let (point, width) = source.code_point_at(index)?;
            index += width;
            Some(point)
        })
        .collect()
    } else {
        source.to_units().into_iter().map(u32::from).collect()
    };
    let invalid = |problem: &str| {
        error::syntax_error(&format!(
            "Invalid regular expression: /{source}/{flags}: {problem}"
        ))
    };
    let points = rewrite(&points, flags).map_err(invalid)?.unwrap_or(points);
    let has_wide = has_wide(&points);
    let mut flags = Flags::from(flags);
    flags.no_opt = !is_fast;
    let regex =
        Regex::from_unicode(points.into_iter(), flags).map_err(|problem| invalid(&problem.text))?;
    Ok((regex, has_wide))
}

impl Engines {
    fn new(source: &JsString, flags: &str) -> Completion<Self> {
        let (_, has_wide) = read(source, flags, false)?;
        let simple = Simple::new(source, flags);
        Ok(Self {
            // Under these flags some characters outside ASCII match ones in it, see `has_wide` too.
            is_ascii_safe: !(has_wide || flags.contains(['u', 'v']) && flags.contains('i')),
            program: match simple {
                Some(_) => None,
                None => Program::new(source, flags),
            },
            simple,
            first: First::new(source, flags),
            regex: OnceCell::new(),
        })
    }

    /// The program that can match `text`.
    fn program(&self, text: &JsString) -> Option<&Program> {
        let is_wide = matches!(text.units(), Units::Utf16(_));
        self.program
            .as_ref()
            .filter(|it| !is_wide || it.matches_wide())
    }
}

impl RegExp {
    /// The part of `RegExpInitialize` that only depends on the pattern. Programs often make the same
    /// one again.
    pub(crate) fn compile(source: &JsString, flags: &JsString) -> Completion<Rc<Self>> {
        const MOST: usize = 64;
        let key = (source.clone(), flags.clone());
        if let Some(known) = COMPILED.with_borrow(|known| known.get(&key).cloned()) {
            return Ok(known);
        }
        let regexp = Self::compile_new(source, flags)?;
        COMPILED.with_borrow_mut(|known| {
            if known.len() == MOST {
                known.clear();
            }
            known.insert(key, regexp.clone());
        });
        Ok(regexp)
    }

    fn compile_new(source: &JsString, flags: &JsString) -> Completion<Rc<Self>> {
        let text = flags.to_string();
        let is_valid = text.chars().enumerate().all(|(index, flag)| {
            FLAGS.iter().any(|(known, _)| *known == flag)
                && !text.chars().take(index).any(|other| other == flag)
        }) && !(text.contains('u') && text.contains('v'));
        if !is_valid {
            return Err(error::syntax_error(&format!(
                "Invalid flags supplied to RegExp constructor '{text}'"
            )));
        }
        let engines = Engines::new(source, &text)?;
        let names = engines.program.as_ref().and_then(|it| it.names.clone());
        Ok(Self::with_flags(
            source.clone(),
            &text,
            None,
            engines.into(),
            names,
        ))
    }

    fn with_flags(
        source: JsString,
        flags: &str,
        matcher: Option<Matcher>,
        engines: OnceCell<Engines>,
        names: Option<Names>,
    ) -> Rc<Self> {
        // As they are shown, whatever order they came in.
        let mut shown: Vec<char> = flags.chars().collect();
        shown.sort_unstable();
        Rc::new(Self {
            source,
            is_global: flags.contains('g'),
            is_sticky: flags.contains('y'),
            is_unicode: flags.contains(['u', 'v']),
            flags: String::from_iter(shown).into(),
            matcher,
            engines,
            names,
        })
    }

    /// What matches the texts that the compiler's matcher can't.
    fn engines(&self) -> &Engines {
        self.engines.get_or_init(|| {
            let engines = Engines::new(&self.source, &self.flags.to_string());
            engines.unwrap_or_else(|_| {
                unreachable!("the compiler has read /{}/{}", self.source, self.flags)
            })
        })
    }

    /// What matches the texts that nothing else can.
    fn regex<'e>(&self, engines: &'e Engines) -> &'e Regex {
        engines.regex.get_or_init(|| {
            let read = read(&self.source, &self.flags.to_string(), true);
            read.unwrap_or_else(|_| {
                unreachable!("/{}/{} has been read before", self.source, self.flags)
            })
            .0
        })
    }

    fn has(&self, flag: char) -> bool {
        self.flags
            .as_ascii()
            .is_some_and(|flags| flags.contains(flag))
    }

    /// The parts of a text between the matches of one that isn't sticky, and what groups match.
    pub fn split(&self, text: &JsString, is_remembered: bool) -> Vec<OptionalString> {
        parts(self, text, is_remembered)
    }

    /// Whether one that isn't global or sticky matches anywhere.
    pub fn test(&self, text: &JsString, is_remembered: bool) -> bool {
        if !is_remembered && let Some((matcher, units)) = self.matcher(text) {
            return (matcher.find)(units, 0, false, &mut []).is_some();
        }
        let found = self.find(text, 0);
        if is_remembered && let Some(found) = &found {
            remember(text, found);
        }
        found.is_some()
    }

    /// What a new one with this pattern finds first, and what its groups match.
    pub fn exec(&self, text: &JsString, is_remembered: bool) -> Option<Vec<OptionalString>> {
        let found = self.find(text, 0)?;
        if is_remembered {
            remember(text, &found);
        }
        Some(texts(&found, text))
    }

    /// What each match at or after `start` is, and what its groups match.
    pub fn match_all(&self, text: &JsString, start: usize) -> Vec<Vec<OptionalString>> {
        let mut matches = Vec::new();
        if start > text.len() {
            return matches;
        }
        self.each_in_turn(text, start, |found| matches.push(texts(&found, text)));
        matches
    }

    /// Passes the matches of a global one to `take`. If it is sticky, each has to start where the
    /// one before ends.
    fn each_in_turn(&self, text: &JsString, start: usize, mut take: impl FnMut(Found)) {
        let is_sticky = self.is_sticky;
        let mut next = start;
        self.find_each(text, start, |found| {
            if is_sticky && found.start() != next {
                return false;
            }
            next = found.end() + usize::from(found.start() == found.end());
            take(found);
            true
        });
    }

    /// The same as [`Self::exec`], or all matches if it is global.
    pub fn matches(&self, text: &JsString, is_remembered: bool) -> Option<Vec<OptionalString>> {
        if !self.is_global {
            return self.exec(text, is_remembered);
        }
        let mut matches = Vec::new();
        let mut last = None;
        self.each_in_turn(text, 0, |found| {
            matches.push(text.substring(found.start(), found.end()).into());
            last = Some(found);
        });
        if is_remembered && let Some(last) = &last {
            remember(text, last);
        }
        last.map(|_| matches)
    }

    /// `text` with what one that isn't sticky matches replaced: the first match, or all of them if
    /// it is global.
    pub fn replace(
        &self,
        text: &JsString,
        replacement: &Value,
        is_remembered: bool,
    ) -> Completion<JsString> {
        let template = match replacement {
            Value::String(template) => template.clone(),
            it if it.as_callable().is_some() => JsString::empty(),
            it => to_string(it)?,
        };
        let only = if self.is_global {
            None
        } else if let Some(found) = self.find(text, 0) {
            Some(found)
        } else {
            return Ok(text.clone());
        };
        if !is_remembered && replacement.as_callable().is_none() && !has_dollar(&template) {
            return Ok(self.replace_plain(text, only, &template));
        }
        let matches = only.map_or_else(|| self.find_all(text), |found| vec![found]);
        if is_remembered && let Some(last) = matches.last() {
            remember(text, last);
        }
        substitute(matches, text, replacement, &template)
    }

    /// The same with a function that replaces matches.
    pub fn replace_with(
        &self,
        text: &JsString,
        is_remembered: bool,
        mut replacement: impl FnMut(&Replaced<'_>) -> Completion<JsString>,
    ) -> Completion<JsString> {
        // All are found before the first is replaced.
        let matches = if self.is_global {
            self.find_all(text)
        } else {
            self.find(text, 0).into_iter().collect()
        };
        if is_remembered && let Some(last) = matches.last() {
            remember(text, last);
        }
        if matches.is_empty() {
            return Ok(text.clone());
        }
        let mut out = StringBuilder::default();
        let mut next = 0;
        for found in matches {
            check_length(out.len())?;
            out.push_range(text, next, found.start());
            next = found.end();
            out.push(&replacement(&Replaced { found, text })?);
        }
        out.push_range(text, next, text.len());
        check_length(out.len())?;
        Ok(out.finish())
    }

    /// The same with a replacement that is only text. `only` is the match if there can't be more.
    fn replace_plain(
        &self,
        text: &JsString,
        only: Option<Found>,
        replacement: &JsString,
    ) -> JsString {
        let mut out = StringBuilder::default();
        // Nothing is copied while the result is one part of the text.
        let mut kept = 0..0;
        let mut is_copied = false;
        let mut next = 0;
        let mut keep = |out: &mut StringBuilder, range: Range, after: Option<&JsString>| {
            if !is_copied && kept.is_empty() {
                kept = range;
            } else if !range.is_empty() {
                if !is_copied {
                    out.push_range(text, kept.start, kept.end);
                    is_copied = true;
                }
                out.push_range(text, range.start, range.end);
            }
            if let Some(after) = after.filter(|it| !it.is_empty()) {
                if !is_copied {
                    out.push_range(text, kept.start, kept.end);
                    is_copied = true;
                }
                out.push(after);
            }
        };
        let mut replace = |found: Found| {
            keep(&mut out, next..found.start(), Some(replacement));
            next = found.end();
            true
        };
        if let Some(found) = only {
            replace(found);
        } else {
            self.find_each(text, 0, replace);
        }
        keep(&mut out, next..text.len(), None);
        if is_copied {
            out.finish()
        } else {
            text.substring(kept.start, kept.end)
        }
    }

    /// All matches.
    fn find_all(&self, text: &JsString) -> Vec<Found> {
        let mut matches = Vec::new();
        self.find_each(text, 0, |found| {
            matches.push(found);
            true
        });
        matches
    }

    /// Runs the matcher at `start` and, unless the expression is sticky, after it.
    fn find(&self, text: &JsString, mut start: usize) -> Option<Found> {
        let mut found = self.find_from(text, start)?;
        // A reference to a group that matched half a pair can end in the middle of a character.
        while self.is_unicode
            && found.end() > 0
            && let Some((0x10000.., 2)) = text.code_point_at(found.end() - 1)
        {
            if self.is_sticky {
                return None;
            }
            start = advance(text, found.start(), true);
            if start > text.len() {
                return None;
            }
            found = self.find_from(text, start)?;
        }
        Some(found)
    }

    fn find_from(&self, text: &JsString, mut start: usize) -> Option<Found> {
        // In the middle of a character, it starts with that.
        if start > 0
            && self.is_unicode
            && let Some((0x10000.., 2)) = text.code_point_at(start - 1)
        {
            start -= 1;
        }
        if let Some((matcher, units)) = self.matcher(text) {
            return self.run_matcher(matcher, units, start, self.is_sticky);
        }
        if self.is_sticky
            && let Some(program) = self.engines().program(text)
        {
            return run(program, text, start, true);
        }
        let mut first = None;
        self.find_each(text, start, |found| {
            first = Some(found);
            false
        });
        first.filter(|found| !self.is_sticky || found.start() == start)
    }

    /// The matcher that the compiler wrote, if it can match `text`.
    #[expect(clippy::inline_always, reason = "it is two comparisons")]
    #[inline(always)]
    fn matcher<'t>(&self, text: &'t JsString) -> Option<(Matcher, &'t [u8])> {
        match (self.matcher, text.units()) {
            (Some(matcher), Units::Latin1(units)) => Some((matcher, units)),
            _ => None,
        }
    }

    #[inline]
    fn run_matcher(
        &self,
        matcher: Matcher,
        text: &[u8],
        start: usize,
        is_sticky: bool,
    ) -> Option<Found> {
        if matcher.groups == 0 {
            let (from, to) = (matcher.find)(text, start, is_sticky, &mut [])?;
            return Some(Found::Simple(from..to));
        }
        let mut slots = Groups::from_elem(UNSET, 2 * matcher.groups);
        let (from, to) = (matcher.find)(text, start, is_sticky, &mut slots)?;
        Some(Found::Own(from..to, slots, self.names.clone()))
    }

    /// Passes the matches at or after `start` to `take`, until it returns false. As when
    /// `lastIndex` moves on, one after an empty match starts later than that.
    fn find_each(&self, text: &JsString, start: usize, mut take: impl FnMut(Found) -> bool) {
        fn each(matches: impl Iterator<Item = Match>, mut take: impl FnMut(Found) -> bool) {
            for found in matches {
                if !take(Found::Grouped(found)) {
                    return;
                }
            }
        }
        if let Some((matcher, units)) = self.matcher(text)
            && matcher.groups == 0
        {
            let mut next = start;
            while next <= units.len()
                && let Some((from, to)) = (matcher.find)(units, next, false, &mut [])
            {
                next = to + usize::from(from == to);
                if !take(Found::Simple(from..to)) {
                    return;
                }
            }
            return;
        }
        if let Some((matcher, units)) = self.matcher(text) {
            let mut next = start;
            while next <= units.len()
                && let Some(found) = self.run_matcher(matcher, units, next, false)
            {
                next = found.end() + usize::from(found.start() == found.end());
                if !take(found) {
                    return;
                }
            }
            return;
        }
        let engines = self.engines();
        if let Some(first) = &engines.first
            && (start > 0 || !first.is_in(text))
        {
            return;
        }
        if let Some(simple) = &engines.simple {
            let mut next = start;
            while next <= text.len()
                && let Some(range) = match text.units() {
                    Units::Latin1(text) => simple.find(text, next),
                    Units::Utf16(text) => simple.find(text, next),
                }
            {
                next = range.end + usize::from(range.is_empty());
                if !take(Found::Simple(range)) {
                    return;
                }
            }
            return;
        }
        if let Some(program) = engines.program(text) {
            let mut next = start;
            while next <= text.len()
                && let Some(found) = run(program, text, next, false)
            {
                next = found.end() + usize::from(found.start() == found.end());
                if !take(found) {
                    return;
                }
            }
            return;
        }
        let regex = self.regex(engines);
        if engines.is_ascii_safe
            && let Some(text) = text.as_ascii()
        {
            each(regex.find_from_ascii(text, start), take);
            return;
        }
        let units = units_of(text);
        if self.is_unicode || text.as_ascii().is_some() {
            each(regex.find_from_utf16(&units, start), take);
        } else {
            each(regex.find_from_ucs2(&units, start), take);
        }
    }
}

/// Runs `program` as [`Program::find`] does.
fn run(program: &Program, text: &JsString, start: usize, is_sticky: bool) -> Option<Found> {
    let (range, slots) = match text.units() {
        Units::Latin1(text) => program.find(text, start, is_sticky),
        Units::Utf16(text) => program.find(text, start, is_sticky),
    }?;
    Some(Found::Own(range, slots, program.names.clone()))
}

thread_local! {
    /// The expressions made last, by their pattern and flags.
    static COMPILED: RefCell<FxHashMap<(JsString, JsString), Rc<RegExp>>> = RefCell::default();
    /// The string matched last that isn't ASCII, and its code units: loops match the same one
    /// again and again.
    static UNITS: RefCell<Option<(JsString, Rc<[u16]>)>> = const { RefCell::new(None) };
}

/// A string's code units, as `regress` reads those that aren't ASCII.
fn units_of(text: &JsString) -> Rc<[u16]> {
    let known = UNITS.with_borrow(|last| match last {
        Some((of, units)) if of.is_same(text) => Some(units.clone()),
        _ => None,
    });
    known.unwrap_or_else(|| {
        let units: Rc<[u16]> = text.to_units().into();
        UNITS.set(Some((text.clone(), units.clone())));
        units
    })
}

fn slots(value: &Value) -> Option<Rc<RegExp>> {
    match value {
        Value::Object(object) if let Slots::RegExp(regexp, _) = object.slots() => {
            Some(regexp.borrow().clone())
        }
        _ => None,
    }
}

/// `RegExpAlloc` and `RegExpInitialize`. `is_usual` is whether the realm's own `RegExp` makes it, not
/// a subclass.
fn allocate(prototype: Object, regexp: Rc<RegExp>, is_usual: bool) -> Object {
    let recompiles_in = is_usual.then(intrinsics);
    let slots = Slots::RegExp(RefCell::new(regexp), recompiles_in);
    let object = Object::with_slots(Some(prototype), slots);
    let attributes = Attributes {
        writable: true,
        enumerable: false,
        configurable: false,
    };
    object.start(&key!("lastIndex"), Property::data(0.0.into(), attributes));
    object
}

/// Evaluates a regular expression literal: each time to a new object.
pub fn regexp_create(regexp: &Rc<RegExp>) -> Value {
    allocate(intrinsics().regexp_prototype.clone(), regexp.clone(), true).into()
}

/// Compiles the pattern of a literal. The compiler has checked its syntax, and mostly wrote a
/// matcher for it.
pub fn regexp_literal(
    source: &str,
    flags: &str,
    matcher: Option<Matcher>,
) -> Completion<Rc<RegExp>> {
    let Some(it) = &matcher else {
        return RegExp::compile(&source.into(), &flags.into());
    };
    let names = it
        .names
        .iter()
        .map(|(name, group)| ((*name).into(), *group));
    let names = (!it.names.is_empty()).then(|| names.collect());
    Ok(RegExp::with_flags(
        source.into(),
        flags,
        matcher,
        OnceCell::new(),
        names,
    ))
}

/// The next `unit` at or after `start`.
#[inline]
pub fn position_of(text: &[u8], start: usize, unit: u8) -> Option<usize> {
    const NEAR: usize = 16;
    let rest = &text[start..];
    // The call takes longer than that.
    let near = &rest[..rest.len().min(NEAR)];
    if let Some(at) = near.iter().position(|it| *it == unit) {
        return Some(start + at);
    }
    let far = &rest[near.len()..];
    if far.is_empty() {
        return None;
    }
    memchr::memchr(unit, far).map(|at| start + near.len() + at)
}

/// Whether a word starts or ends at `at`.
#[inline]
pub fn is_at_edge(text: &[u8], at: usize) -> bool {
    let is_in_word = |unit: u8| unit.is_ascii_alphanumeric() || unit == b'_';
    let is_before = at > 0 && is_in_word(text[at - 1]);
    is_before != text.get(at).is_some_and(|unit| is_in_word(*unit))
}

/// Whether each unit is in one of the ranges.
pub const fn unit_table(ranges: &[(u8, u8)]) -> [bool; 256] {
    let mut table = [false; 256];
    let mut index = 0;
    while index < ranges.len() {
        let (mut unit, last) = (ranges[index].0 as usize, ranges[index].1 as usize);
        while unit <= last {
            table[unit] = true;
            unit += 1;
        }
        index += 1;
    }
    table
}

/// A regular expression literal, whose pattern is compiled once.
#[macro_export]
macro_rules! regexp {
    ($source:literal, $flags:literal, $matcher:expr) => {{
        ::std::thread_local!(
            static PATTERN: $crate::Completion<::std::rc::Rc<$crate::RegExp>> =
                $crate::regexp_literal($source, $flags, $matcher)
        );
        PATTERN.with(|pattern| match pattern {
            Ok(pattern) => Ok($crate::regexp_create(pattern)),
            Err(error) => Err(error.clone()),
        })
    }};
}

/// `text.split(/pattern/)`, as a `Vec` of `OptionalString`s, with the same last argument.
#[macro_export]
macro_rules! regexp_split {
    ($source:literal, $flags:literal, $matcher:expr, $text:expr, $is_remembered:literal) => {{
        ::std::thread_local!(
            static PATTERN: $crate::Completion<::std::rc::Rc<$crate::RegExp>> =
                $crate::regexp_literal($source, $flags, $matcher)
        );
        // Unlike `let`, this keeps a text that `$text` makes.
        match $text {
            text => PATTERN.with(|pattern| match pattern {
                Ok(pattern) => Ok(pattern.split(text, $is_remembered)),
                Err(error) => Err(error.clone()),
            }),
        }
    }};
}

/// `/pattern/.exec(text)`, as an `Option` of what the match and its groups are, with the same last
/// argument.
#[macro_export]
macro_rules! regexp_exec {
    ($source:literal, $flags:literal, $matcher:expr, $text:expr, $is_remembered:literal) => {{
        ::std::thread_local!(
            static PATTERN: $crate::Completion<::std::rc::Rc<$crate::RegExp>> =
                $crate::regexp_literal($source, $flags, $matcher)
        );
        match $text {
            text => PATTERN.with(|pattern| match pattern {
                Ok(pattern) => Ok(pattern.exec(text, $is_remembered)),
                Err(error) => Err(error.clone()),
            }),
        }
    }};
}

/// `text.match(/pattern/)`, as an `Option` of the matches of a global one, or else as above.
#[macro_export]
macro_rules! regexp_match {
    ($source:literal, $flags:literal, $matcher:expr, $text:expr, $is_remembered:literal) => {{
        ::std::thread_local!(
            static PATTERN: $crate::Completion<::std::rc::Rc<$crate::RegExp>> =
                $crate::regexp_literal($source, $flags, $matcher)
        );
        match $text {
            text => PATTERN.with(|pattern| match pattern {
                Ok(pattern) => Ok(pattern.matches(text, $is_remembered)),
                Err(error) => Err(error.clone()),
            }),
        }
    }};
}

/// `text.matchAll(/pattern/)` for a global one, as a list of what each match and its groups are.
#[macro_export]
macro_rules! regexp_match_all {
    ($source:literal, $flags:literal, $matcher:expr, $text:expr) => {{
        ::std::thread_local!(
            static PATTERN: $crate::Completion<::std::rc::Rc<$crate::RegExp>> =
                $crate::regexp_literal($source, $flags, $matcher)
        );
        match $text {
            text => PATTERN.with(|pattern| match pattern {
                Ok(pattern) => Ok(pattern.match_all(text, 0)),
                Err(error) => Err(error.clone()),
            }),
        }
    }};
}

/// What an array that a method of the program's own returned holds, or nothing for `null`.
fn elements_of(result: &Value) -> Completion<Option<Vec<OptionalString>>> {
    if matches!(result, Value::Null) {
        return Ok(None);
    }
    let length = to_length(&get_v_at(result, site!("length"))?)?;
    let elements = (0..length).map(|index| {
        let element = get_v(result, &PropertyKey::from_index(index))?;
        OptionalString::declared(element)
    });
    elements.collect::<Completion<_>>().map(Some)
}

/// `regexp.exec(text)` of an object that a literal made, with the same result and last argument
/// as [`regexp_exec!`].
pub fn regexp_exec_in(
    object: &Value,
    text: &JsString,
    is_remembered: bool,
) -> Completion<Option<Vec<OptionalString>>> {
    if let Value::Object(object) = object
        && let Some(regexp) = unpatched(object)
    {
        let found = find(object, &regexp, text, is_remembered)?;
        return Ok(found.map(|found| texts(&found, text)));
    }
    let method = Method::member(object, site!("exec"))?;
    elements_of(&method.call(&[text.clone().into()], "exec")?)
}

/// `text.match(regexp)`, likewise.
pub fn regexp_match_in(
    object: &Value,
    text: &JsString,
    is_remembered: bool,
) -> Completion<Option<Vec<OptionalString>>> {
    if let Value::Object(object) = object
        && let Some(regexp) = unpatched(object)
        && !regexp.is_sticky
    {
        if !regexp.is_global {
            let found = find(object, &regexp, text, is_remembered)?;
            return Ok(found.map(|found| texts(&found, text)));
        }
        set_last_index(object, 0)?;
        return Ok(regexp.matches(text, is_remembered));
    }
    let text = Value::from(text.clone());
    let method = Method::member(&text, site!("match"))?;
    elements_of(&method.call(std::slice::from_ref(object), "match")?)
}

/// `text.matchAll(regexp)`, likewise.
pub fn regexp_match_all_in(
    object: &Value,
    text: &JsString,
) -> Completion<Vec<Vec<OptionalString>>> {
    if let Value::Object(object) = object
        && let Some(regexp) = unpatched(object)
    {
        return Ok(regexp.match_all(text, last_index(object)?));
    }
    let text = Value::from(text.clone());
    let method = Method::member(&text, site!("matchAll"))?;
    let iterable = method.call(std::slice::from_ref(object), "matchAll")?;
    let mut iterator = crate::iterate(&iterable, "matchAll")?;
    let mut matches = Vec::new();
    while let Some(found) = iterator.step_value()? {
        matches.extend(elements_of(&found)?);
    }
    Ok(matches)
}

/// `text.split(separator)`, likewise. The separator can also be a String.
pub fn regexp_split_in(
    separator: &Value,
    text: &JsString,
    is_remembered: bool,
) -> Completion<Vec<OptionalString>> {
    match separator {
        Value::String(separator) => return Ok(text.split(separator)),
        Value::Object(object) => {
            if let Some(regexp) = unpatched(object)
                && !regexp.is_sticky
            {
                return Ok(regexp.split(text, is_remembered));
            }
        }
        _ => {}
    }
    let text = Value::from(text.clone());
    let method = Method::member(&text, site!("split"))?;
    let parts = elements_of(&method.call(std::slice::from_ref(separator), "split")?)?;
    Ok(parts.unwrap_or_default())
}

/// What a match and its groups are.
fn texts(found: &Found, text: &JsString) -> Vec<OptionalString> {
    let mut texts = Vec::with_capacity(1 + found.count());
    texts.extend(found.groups().map(|range| match range {
        Some(range) => text.substring(range.start, range.end).into(),
        None => OptionalString::UNDEFINED,
    }));
    texts
}

/// `/pattern/.test(text)`, whose last argument is whether something could ask for `RegExp.$1`.
#[macro_export]
macro_rules! regexp_test {
    ($source:literal, $flags:literal, $matcher:expr, $text:expr, $is_remembered:literal) => {{
        ::std::thread_local!(
            static PATTERN: $crate::Completion<::std::rc::Rc<$crate::RegExp>> =
                $crate::regexp_literal($source, $flags, $matcher)
        );
        // What `$text` borrows from lives as long as the `match`.
        match $text {
            text => PATTERN.with(|pattern| match pattern {
                Ok(pattern) => Ok(pattern.test(text, $is_remembered)),
                Err(error) => Err(error.clone()),
            }),
        }
    }};
}

/// `object.test(argument)`, where nothing changed `RegExp.prototype`. The last argument is whether
/// something could ask for `RegExp.$1`.
pub fn regexp_test_in(
    object: &Value,
    argument: &Value,
    site: &'static Site,
    source: &str,
    is_remembered: bool,
) -> Completion {
    if let Value::Object(object) = object
        && let Slots::RegExp(regexp, _) = object.slots()
        && object.has_only_first(&intrinsics().regexp_prototype)
    {
        return Ok(test_plain(object, regexp, argument, is_remembered)?.into());
    }
    Method::member(object, site)?.call(std::slice::from_ref(argument), source)
}

/// `ToBoolean` of [`regexp_test_in`].
#[inline]
pub fn regexp_is_match_in(
    object: &Value,
    argument: &Value,
    site: &'static Site,
    source: &str,
    is_remembered: bool,
) -> Completion<bool> {
    if let Value::Object(object) = object
        && let Slots::RegExp(regexp, _) = object.slots()
        && object.has_only_first(&intrinsics().regexp_prototype)
    {
        return test_plain(object, regexp, argument, is_remembered);
    }
    let result = regexp_test_in(object, argument, site, source, is_remembered)?;
    Ok(to_boolean(&result))
}

/// The same for an expression that has only its own `lastIndex`.
fn test_plain(
    object: &Object,
    regexp: &RefCell<Rc<RegExp>>,
    argument: &Value,
    is_remembered: bool,
) -> Completion<bool> {
    if !is_remembered
        && let Value::String(text) = argument
        && let Some(found) = test_onwards(object, &regexp.borrow(), text)
    {
        return Ok(found);
    }
    let made;
    let text = if let Value::String(text) = argument {
        text
    } else {
        made = to_string(argument)?;
        &made
    };
    let regexp = regexp.borrow();
    if !(regexp.is_global || regexp.is_sticky) {
        last_index(object)?;
        return Ok(regexp.test(text, is_remembered));
    }
    Ok(find(object, &regexp, text, is_remembered)?.is_some())
}

/// `test` with a matcher that the compiler wrote, which starts at `lastIndex` and sets it. `None` if
/// that isn't as simple.
#[inline]
fn test_onwards(object: &Object, regexp: &RegExp, text: &JsString) -> Option<bool> {
    let (matcher, units) = regexp.matcher(text)?;
    if !(regexp.is_global || regexp.is_sticky) {
        return None;
    }
    object.replace_first_number(|start| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "compared with what it was"
        )]
        let whole = start as u32;
        if f64::from(whole).to_bits() != start.to_bits() || whole as usize > units.len() {
            return None;
        }
        let found = (matcher.find)(units, whole as usize, regexp.is_sticky, &mut []);
        #[expect(clippy::cast_precision_loss, reason = "lengths are under 2^53")]
        let end = found.map_or(0.0, |(_, end)| end as f64);
        Some((end, found.is_some()))
    })
}

/// `text.replace(/pattern/, replacement)`, whose last argument is as above.
#[macro_export]
macro_rules! regexp_replace {
    ($source:literal, $flags:literal, $matcher:expr, $text:expr, $replacement:expr, $is_remembered:literal) => {{
        ::std::thread_local!(
            static PATTERN: $crate::Completion<::std::rc::Rc<$crate::RegExp>> =
                $crate::regexp_literal($source, $flags, $matcher)
        );
        // The function that replaces may run this again.
        match PATTERN.with(::std::clone::Clone::clone) {
            Ok(pattern) => pattern.replace($text, $replacement, $is_remembered),
            Err(error) => Err(error),
        }
    }};
}

/// `text.replace(/pattern/, replacement)` with a function that needs no object. It gets a
/// [`Replaced`].
#[macro_export]
macro_rules! regexp_replace_with {
    ($source:literal, $flags:literal, $matcher:expr, $text:expr, $is_remembered:literal, |$found:ident| $replacement:expr) => {{
        ::std::thread_local!(
            static PATTERN: $crate::Completion<::std::rc::Rc<$crate::RegExp>> =
                $crate::regexp_literal($source, $flags, $matcher)
        );
        // The function that replaces may run this again.
        match PATTERN.with(::std::clone::Clone::clone) {
            Ok(pattern) => pattern.replace_with(
                $text,
                $is_remembered,
                |$found: &$crate::Replaced<'_>| -> $crate::Completion<$crate::JsString> {
                    $replacement
                },
            ),
            Err(error) => Err(error),
        }
    }};
}

/// `object.replace(/pattern/, replacement)`, or with another method, whose last argument is the
/// code of the function.
#[macro_export]
macro_rules! regexp_replace_in {
    ($source:literal, $flags:literal, $matcher:expr, $method:literal, $object:expr, $replacement:expr, $is_remembered:literal, $code:literal) => {
        match ($object, $replacement) {
            (object, replacement) => {
                if let $crate::Value::String(text) = object {
                    $crate::regexp_replace!(
                        $source,
                        $flags,
                        $matcher,
                        text,
                        replacement,
                        $is_remembered
                    )
                    .map($crate::Value::String)
                } else {
                    $crate::Method::member(object, $crate::site!($method)).and_then(|method| {
                        let pattern = $crate::regexp!($source, $flags, $matcher)?;
                        method.call(&[pattern, $crate::Value::clone(replacement)], $code)
                    })
                }
            }
        }
    };
}

fn construct(call: &Call<'_>) -> Completion {
    let (pattern, flags) = (call.argument(0), call.argument(1));
    let is_pattern_regexp = is_regexp(&pattern)?;
    let new_target = if let Some(new_target) = call.new_target {
        new_target.clone()
    } else {
        let own = intrinsics().regexp();
        if is_pattern_regexp && flags.is_undefined() {
            let constructor = get_v_at(&pattern, site!("constructor"))?;
            if same_value(&constructor, &(&own).into()) {
                return Ok(pattern);
            }
        }
        own
    };
    let (source, flags) = if let Some(regexp) = slots(&pattern) {
        let flags = if flags.is_undefined() {
            regexp.flags.clone().into()
        } else {
            flags
        };
        (regexp.source.clone().into(), flags)
    } else if is_pattern_regexp {
        let source = get_v_at(&pattern, site!("source"))?;
        let flags = if flags.is_undefined() {
            get_v_at(&pattern, site!("flags"))?
        } else {
            flags
        };
        (source, flags)
    } else {
        (pattern, flags)
    };
    let prototype = get_prototype_from_constructor(&new_target, &intrinsics().regexp_prototype)?;
    let text = |value: &Value| {
        if value.is_undefined() {
            Ok(JsString::empty())
        } else {
            to_string(value)
        }
    };
    let (source, flags) = (text(&source)?, text(&flags)?);
    let is_usual = new_target == intrinsics().regexp();
    Ok(allocate(prototype, RegExp::compile(&source, &flags)?, is_usual).into())
}

/// `EscapeRegExpPattern`.
fn escape_pattern(source: &JsString) -> JsString {
    if source.is_empty() {
        return "(?:)".into();
    }
    let mut out = StringBuilder::default();
    let mut in_class = false;
    let mut is_escaped = false;
    for unit in source.to_units() {
        let character = u8::try_from(unit).unwrap_or(0);
        match character {
            b'\n' => out.push_str(if is_escaped { "n" } else { "\\n" }),
            b'\r' => out.push_str(if is_escaped { "r" } else { "\\r" }),
            b'/' if !in_class && !is_escaped => out.push_str("\\/"),
            _ if unit == 0x2028 => out.push_str(if is_escaped { "u2028" } else { "\\u2028" }),
            _ if unit == 0x2029 => out.push_str(if is_escaped { "u2029" } else { "\\u2029" }),
            _ => out.push_unit(unit),
        }
        if is_escaped {
            is_escaped = false;
        } else {
            match character {
                b'\\' => is_escaped = true,
                b'[' => in_class = true,
                b']' => in_class = false,
                _ => {}
            }
        }
    }
    out.finish()
}

/// How a regular expression prints: `/source/flags`.
pub(crate) fn literal(object: &Object) -> Option<String> {
    let regexp = slots(&object.into())?;
    Some(format!(
        "/{}/{}",
        escape_pattern(&regexp.source),
        regexp.flags
    ))
}

/// `AdvanceStringIndex`.
fn advance(text: &JsString, index: usize, is_unicode: bool) -> usize {
    if is_unicode {
        index + text.code_point_at(index).map_or(1, |(_, width)| width)
    } else {
        index + 1
    }
}

/// The object's expression, if every property that the methods of `RegExp.prototype` use is as
/// it was made: what they would look up is known then, and calls nothing of the program's.
fn unpatched(object: &Object) -> Option<Rc<RegExp>> {
    let Slots::RegExp(regexp, _) = object.slots() else {
        return None;
    };
    let prototype = &intrinsics().regexp_prototype;
    let is_unpatched = object.inherits_from(prototype)
        && prototype.is_as_set_up()
        && object.plain_properties().is_one_writable_number();
    is_unpatched.then(|| regexp.borrow().clone())
}

fn last_index(object: &Object) -> Completion<usize> {
    // It is the first property of a regular expression for good, as it isn't configurable.
    if matches!(object.slots(), Slots::RegExp(..))
        && let Some(index) = object.first_number()
    {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "compared with what it was"
        )]
        let whole = index as u32;
        if f64::from(whole).to_bits() == index.to_bits() {
            return Ok(whole as usize);
        }
        return to_length(&index.into());
    }
    to_length(&object.read(site!("lastIndex"))?)
}

fn set_last_index(object: &Object, index: usize) -> Completion<()> {
    #[expect(clippy::cast_precision_loss, reason = "lengths are under 2^53")]
    if matches!(object.slots(), Slots::RegExp(..)) && object.set_first_number(index as f64) {
        return Ok(());
    }
    set(object, &key!("lastIndex"), index.into())
}

/// What `RegExp.$1` and the like are about, from the legacy features proposal: the last
/// successful match of any expression.
struct LastMatch {
    text: JsString,
    /// The match and its first nine groups.
    ranges: [Option<Range>; 10],
    last_group: Option<Range>,
}

/// What `RegExp`'s own properties are about.
#[derive(Default)]
pub(crate) struct Legacy {
    last_match: RefCell<Option<LastMatch>>,
    /// `RegExp.input`: the last match's text, or what the program set it to since.
    input: RefCell<Option<JsString>>,
}

impl LastMatch {
    fn new(text: &JsString, found: &Found) -> Self {
        let mut ranges = [const { None }; 10];
        for (range, group) in ranges.iter_mut().zip(found.groups()) {
            *range = group;
        }
        Self {
            text: text.clone(),
            ranges,
            last_group: found.last_group(),
        }
    }

    /// `GetLegacyRegExpStaticProperty`: part of the last match's text, or nothing before anything
    /// has matched.
    fn part(call: &Call<'_>, select: impl FnOnce(&Self) -> Option<Range>) -> Completion {
        let last = legacy(call)?.last_match.borrow();
        let part = last
            .as_ref()
            .and_then(|last| select(last).map(|range| last.text.substring(range.start, range.end)));
        Ok(part.unwrap_or_else(JsString::empty).into())
    }

    fn group<const N: usize>(call: &Call<'_>) -> Completion {
        Self::part(call, |last| last.ranges[N].clone())
    }
}

/// What the properties of the realm's `RegExp` are about. Others don't have them.
fn legacy(call: &Call<'_>) -> Completion<&'static Legacy> {
    let realm = intrinsics();
    if *call.this != realm.regexp() {
        return Err(super::incompatible_receiver("RegExp", call.this));
    }
    Ok(&realm.legacy_regexp)
}

/// `RegExp.$1` to `$9`, `lastMatch` and the others.
fn set_up_last_match(constructor: &Object) {
    fn matched(last: &LastMatch) -> Range {
        last.ranges[0].clone().unwrap_or_default()
    }
    let input: function::Code = |call| {
        let input = legacy(call)?.input.borrow().clone();
        Ok(input.unwrap_or_else(JsString::empty).into())
    };
    let set_input: function::Code = |call| {
        let legacy = legacy(call)?;
        legacy.input.replace(Some(to_string(call.borrowed(0))?));
        Ok(Value::Undefined)
    };
    let last_group: function::Code = |call| LastMatch::part(call, |last| last.last_group.clone());
    let left: function::Code = |call| LastMatch::part(call, |last| Some(0..matched(last).start));
    let right: function::Code =
        |call| LastMatch::part(call, |last| Some(matched(last).end..last.text.len()));
    for name in ["input", "$_"] {
        constructor.accessor(name, input, Some(set_input));
    }
    for (name, get) in [
        ("lastMatch", LastMatch::group::<0>),
        ("$&", LastMatch::group::<0>),
        ("lastParen", last_group),
        ("$+", last_group),
        ("leftContext", left),
        ("$`", left),
        ("rightContext", right),
        ("$'", right),
        ("$1", LastMatch::group::<1>),
        ("$2", LastMatch::group::<2>),
        ("$3", LastMatch::group::<3>),
        ("$4", LastMatch::group::<4>),
        ("$5", LastMatch::group::<5>),
        ("$6", LastMatch::group::<6>),
        ("$7", LastMatch::group::<7>),
        ("$8", LastMatch::group::<8>),
        ("$9", LastMatch::group::<9>),
    ] as [(&str, function::Code); 17]
    {
        constructor.getter(name, get);
    }
}

/// Makes `found` what `RegExp.$1` and the like are about.
fn remember(text: &JsString, found: &Found) {
    let legacy = &intrinsics().legacy_regexp;
    legacy.last_match.replace(Some(LastMatch::new(text, found)));
    legacy.input.replace(Some(text.clone()));
}

/// The start of `RegExpBuiltinExec`: matches, and updates `lastIndex`.
fn find(
    object: &Object,
    regexp: &RegExp,
    text: &JsString,
    is_remembered: bool,
) -> Completion<Option<Found>> {
    let start = last_index(object)?;
    // Converting `lastIndex` can have run code that called `compile`.
    let changed = match object.slots() {
        Slots::RegExp(slot, _) => Some(slot.borrow().clone()),
        _ => None,
    };
    let regexp = changed.as_deref().unwrap_or(regexp);
    let keeps_index = regexp.is_global || regexp.is_sticky;
    let start = if keeps_index { start } else { 0 };
    let found = if start > text.len() {
        None
    } else {
        regexp.find(text, start)
    };
    if is_remembered && let Some(found) = &found {
        remember(text, found);
    }
    if keeps_index {
        set_last_index(object, found.as_ref().map_or(0, Found::end))?;
    }
    Ok(found)
}

/// The object of a match's named groups, or `undefined` if there are none.
fn named_groups(found: &Found, value: &dyn Fn(Option<Range>) -> Value) -> Value {
    let groups = match found {
        Found::Own(_, _, Some(names)) => {
            let groups = Object::create(None);
            for (name, index) in names.iter() {
                let name = PropertyKey::from(&**name);
                groups.define(name, value(found.group(*index)), Attributes::ALL);
            }
            groups
        }
        Found::Grouped(found) if found.named_groups().next().is_some() => {
            let groups = Object::create(None);
            for (name, range) in found.named_groups() {
                groups.define(PropertyKey::from(name), value(range), Attributes::ALL);
            }
            groups
        }
        _ => return Value::Undefined,
    };
    groups.into()
}

/// `RegExpBuiltinExec`.
fn builtin_exec(object: &Object, regexp: &RegExp, text: &JsString) -> Completion {
    Ok(match find(object, regexp, text, true)? {
        Some(found) => match_array(regexp, &found, text),
        None => Value::Null,
    })
}

/// The array for a match.
fn match_array(regexp: &RegExp, found: &Found, text: &JsString) -> Value {
    let part = |range: Option<Range>| match range {
        Some(range) => text.substring(range.start, range.end).into(),
        None => Value::Undefined,
    };
    let result = create_array_from_list(found.groups().map(part));
    result.start_with(
        literal!["index".into(), "input".into(), "groups".into()],
        [
            found.start().into(),
            text.clone().into(),
            named_groups(found, &part),
        ],
    );
    if regexp.has('d') {
        let pair = |range: Option<Range>| match range {
            Some(range) => create_array_from_list([range.start.into(), range.end.into()]).into(),
            None => Value::Undefined,
        };
        let indices = create_array_from_list(found.groups().map(pair));
        indices.define(key!("groups"), named_groups(found, &pair), Attributes::ALL);
        result.define(key!("indices"), indices.into(), Attributes::ALL);
    }
    result.into()
}

/// `RegExpExec`.
fn exec(object: &Object, text: &JsString) -> Completion {
    let this: Value = object.into();
    let method = object.read(site!("exec"))?;
    if method.as_callable().is_some() && !is_original_exec(&method) {
        let result = crate::call(&method, &this, &[text.clone().into()])?;
        return if matches!(result, Value::Object(_) | Value::Null) {
            Ok(result)
        } else {
            Err(error::type_error(
                "object null is not a function or its return value is not iterable",
            ))
        };
    }
    match slots(&this) {
        Some(regexp) => builtin_exec(object, &regexp, text),
        None => Err(super::incompatible_receiver("RegExp.prototype.exec", &this)),
    }
}

fn is_original_exec(method: &Value) -> bool {
    is_original(&intrinsics().originals.exec, method)
}

fn this_object<'v>(call: &Call<'v>, method: &str) -> Completion<&'v Object> {
    call.this.as_object().ok_or_else(|| {
        super::incompatible_receiver(&format!("RegExp.prototype.{method}"), call.this)
    })
}

fn flags_of(object: &Object) -> Completion<JsString> {
    to_string(&object.read(site!("flags"))?)
}

fn contains(flags: &JsString, flag: &str) -> bool {
    flags.index_of(&flag.into(), 0).is_some()
}

fn is_unicode(flags: &JsString) -> bool {
    contains(flags, "u") || contains(flags, "v")
}

/// Moves `lastIndex` on after an empty match.
fn step_over_empty(object: &Object, text: &JsString, unicode: bool) -> Completion<()> {
    let index = last_index(object)?;
    set_last_index(object, advance(text, index, unicode))
}

/// Every match of a global expression that isn't sticky, which leaves `lastIndex` at 0.
fn all_matches(object: &Object, regexp: &RegExp, text: &JsString) -> Completion<Vec<Found>> {
    set_last_index(object, 0)?;
    let matches = regexp.find_all(text);
    if let Some(last) = matches.last() {
        remember(text, last);
    }
    Ok(matches)
}

/// `RegExp.prototype[Symbol.match]`.
fn match_(call: &Call<'_>) -> Completion {
    let object = this_object(call, "@@match")?;
    let text = to_string(call.borrowed(0))?;
    if let Some(regexp) = unpatched(object) {
        if !regexp.is_global {
            return builtin_exec(object, &regexp, &text);
        }
        if !regexp.is_sticky {
            let matches = all_matches(object, &regexp, &text)?;
            if matches.is_empty() {
                return Ok(Value::Null);
            }
            let matched = |found: Found| text.substring(found.start(), found.end()).into();
            return Ok(create_array_from_list(matches.into_iter().map(matched)).into());
        }
    }
    let flags = flags_of(object)?;
    if !contains(&flags, "g") {
        return exec(object, &text);
    }
    set_last_index(object, 0)?;
    let mut matches = Vec::new();
    loop {
        let result = exec(object, &text)?;
        if matches!(result, Value::Null) {
            break;
        }
        let matched = to_string(&get_v(&result, &key!("0"))?)?;
        if matched.is_empty() {
            step_over_empty(object, &text, is_unicode(&flags))?;
        }
        matches.push(matched.into());
    }
    Ok(if matches.is_empty() {
        Value::Null
    } else {
        create_array_from_list(matches).into()
    })
}

/// `RegExp.prototype[Symbol.matchAll]`.
fn match_all(call: &Call<'_>) -> Completion {
    let object = this_object(call, "@@matchAll")?;
    let text = to_string(call.borrowed(0))?;
    let constructor = species_constructor(object, &intrinsics().regexp())?;
    let flags = flags_of(object)?;
    let matcher = crate::evaluate_new(
        &constructor.into(),
        &[object.into(), flags.clone().into()],
        "RegExp",
    )?;
    let matcher = to_object(&matcher)?;
    set_last_index(&matcher, last_index(object)?)?;
    let mut is_done = false;
    Ok(iterator::create(Brand::RegExpString, move || {
        if is_done {
            return Ok(None);
        }
        let result = exec(&matcher, &text)?;
        if matches!(result, Value::Null) {
            return Ok(None);
        }
        if !contains(&flags, "g") {
            is_done = true;
            return Ok(Some(result));
        }
        if to_string(&get_v(&result, &key!("0"))?)?.is_empty() {
            step_over_empty(&matcher, &text, is_unicode(&flags))?;
        }
        Ok(Some(result))
    }))
}

/// `RegExp.prototype[Symbol.replace]`.
fn replace(call: &Call<'_>) -> Completion {
    let object = this_object(call, "@@replace")?;
    let text = to_string(call.borrowed(0))?;
    let replacement = call.argument(1);
    let is_function = replacement.as_callable().is_some();
    let template = if is_function {
        JsString::empty()
    } else {
        to_string(&replacement)?
    };
    if let Some(regexp) = unpatched(object)
        && !regexp.is_sticky
    {
        return replace_unpatched(object, &regexp, &text, &replacement, &template);
    }
    let flags = flags_of(object)?;
    let is_global = contains(&flags, "g");
    if is_global {
        set_last_index(object, 0)?;
    }
    let mut results = Vec::new();
    loop {
        let result = exec(object, &text)?;
        if matches!(result, Value::Null) {
            break;
        }
        if !is_global {
            results.push(result);
            break;
        }
        if to_string(&get_v(&result, &key!("0"))?)?.is_empty() {
            step_over_empty(object, &text, is_unicode(&flags))?;
        }
        results.push(result);
    }
    let mut out = StringBuilder::default();
    let mut next = 0;
    for result in results {
        let count = to_length(&get_v_at(&result, site!("length"))?)?;
        let matched = to_string(&get_v(&result, &key!("0"))?)?;
        #[expect(clippy::cast_precision_loss, reason = "lengths are under 2^53")]
        let position = to_integer_or_infinity(&get_v_at(&result, site!("index"))?)?
            .clamp(0.0, text.len() as f64);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to the string"
        )]
        let position = position as usize;
        let mut captures = Vec::new();
        for index in 1..count {
            let capture = get_v(&result, &PropertyKey::from_index(index))?;
            captures.push(if capture.is_undefined() {
                capture
            } else {
                to_string(&capture)?.into()
            });
        }
        let mut groups = get_v_at(&result, site!("groups"))?;
        let mut replaced = StringBuilder::default();
        if is_function {
            let mut arguments = vec![matched.clone().into()];
            arguments.append(&mut captures);
            arguments.extend([position.into(), text.clone().into()]);
            if !groups.is_undefined() {
                arguments.push(groups);
            }
            let value = crate::call(&replacement, &Value::Undefined, &arguments)?;
            replaced.push(&to_string(&value)?);
        } else {
            if !groups.is_undefined() {
                groups = to_object(&groups)?.into();
            }
            let of = Substitution {
                matched: &matched,
                text: &text,
                position,
                captures: &captures,
                groups: &groups,
            };
            get_substitution(&mut replaced, &of, &template)?;
        }
        if position >= next {
            out.push(&text.substring(next, position));
            out.push(&replaced.finish());
            check_length(out.len())?;
            next = position + matched.len();
        }
    }
    if next < text.len() {
        out.push(&text.substring(next, text.len()));
        check_length(out.len())?;
    }
    Ok(out.finish().into())
}

/// The rest of [`replace`] for an [`unpatched`] expression that isn't sticky. `template` counts
/// where `replacement` is no function.
fn replace_unpatched(
    object: &Object,
    regexp: &RegExp,
    text: &JsString,
    replacement: &Value,
    template: &JsString,
) -> Completion {
    let matches = if regexp.is_global {
        all_matches(object, regexp, text)?
    } else {
        find(object, regexp, text, true)?.into_iter().collect()
    };
    substitute(matches, text, replacement, template).map(Value::from)
}

/// Whether a replacement stands for more than itself.
fn has_dollar(template: &JsString) -> bool {
    template.units().position(b'$'.into(), 0).is_some()
}

/// `text` with these matches replaced.
fn substitute(
    matches: Vec<Found>,
    text: &JsString,
    replacement: &Value,
    template: &JsString,
) -> Completion<JsString> {
    if matches.is_empty() {
        return Ok(text.clone());
    }
    let is_function = replacement.as_callable().is_some();
    let is_plain = !has_dollar(template);
    let part = |range: Option<Range>| -> Value {
        range.map_or(Value::Undefined, |range| {
            text.substring(range.start, range.end).into()
        })
    };
    let mut out = StringBuilder::default();
    let mut next = 0;
    for found in matches {
        check_length(out.len())?;
        out.push_range(text, next, found.start());
        next = found.end();
        if !is_function && is_plain {
            out.push(template);
            continue;
        }
        let groups = named_groups(&found, &part);
        if is_function {
            let mut arguments: Vec<Value> = found.groups().map(part).collect();
            arguments.extend([found.start().into(), text.clone().into()]);
            if !groups.is_undefined() {
                arguments.push(groups);
            }
            let value = crate::call(replacement, &Value::Undefined, &arguments)?;
            out.push(&to_string(&value)?);
        } else {
            let captures: Vec<Value> = found.groups().skip(1).map(part).collect();
            let of = Substitution {
                matched: &text.substring(found.start(), found.end()),
                text,
                position: found.start(),
                captures: &captures,
                groups: &groups,
            };
            get_substitution(&mut out, &of, template)?;
        }
    }
    out.push_range(text, next, text.len());
    check_length(out.len())?;
    Ok(out.finish())
}

/// `RegExp.prototype[Symbol.search]`.
fn search(call: &Call<'_>) -> Completion {
    let object = this_object(call, "@@search")?;
    let text = to_string(call.borrowed(0))?;
    let previous = object.read(site!("lastIndex"))?;
    if !same_value(&previous, &0.0.into()) {
        set_last_index(object, 0)?;
    }
    let result = exec(object, &text)?;
    let current = object.read(site!("lastIndex"))?;
    if !same_value(&current, &previous) {
        set(object, &key!("lastIndex"), previous)?;
    }
    if matches!(result, Value::Null) {
        return Ok((-1.0).into());
    }
    get_v_at(&result, site!("index"))
}

/// `RegExp.prototype[Symbol.split]`.
fn split(call: &Call<'_>) -> Completion {
    let object = this_object(call, "@@split")?;
    let text = to_string(call.borrowed(0))?;
    if intrinsics().regexp().is_as_set_up()
        && matches!(call.borrowed(1), Value::Undefined)
        && let Some(regexp) = unpatched(object)
        && !regexp.is_sticky
    {
        return Ok(split_unpatched(&regexp, &text));
    }
    let constructor = species_constructor(object, &intrinsics().regexp())?;
    let flags = flags_of(object)?;
    let unicode = is_unicode(&flags);
    let new_flags = if contains(&flags, "y") {
        flags
    } else {
        flags.concat(&"y".into())
    };
    let splitter = crate::evaluate_new(
        &constructor.into(),
        &[object.into(), new_flags.into()],
        "RegExp",
    )?;
    let splitter = to_object(&splitter)?;
    let limit = match call.argument(1) {
        Value::Undefined => u32::MAX,
        limit => to_uint32(&limit)?,
    };
    let mut parts: Vec<Value> = Vec::new();
    let is_full = |parts: &Vec<Value>| u32::try_from(parts.len()).is_ok_and(|count| count == limit);
    if limit == 0 {
        return Ok(create_array_from_list(parts).into());
    }
    if text.is_empty() {
        if matches!(exec(&splitter, &text)?, Value::Null) {
            parts.push(text.into());
        }
        return Ok(create_array_from_list(parts).into());
    }
    let mut start = 0;
    let mut index = 0;
    while index < text.len() {
        // Without its own `exec`, the splitter can skip to where it next matches.
        if let Some(next) = next_match(&splitter, &text, index) {
            index = next;
            if index >= text.len() {
                break;
            }
        }
        set_last_index(&splitter, index)?;
        let result = exec(&splitter, &text)?;
        let end = if matches!(result, Value::Null) {
            start
        } else {
            last_index(&splitter)?.min(text.len())
        };
        if end == start {
            index = advance(&text, index, unicode);
            continue;
        }
        parts.push(text.substring(start, index).into());
        if is_full(&parts) {
            return Ok(create_array_from_list(parts).into());
        }
        start = end;
        let count = to_length(&get_v_at(&result, site!("length"))?)?;
        for capture in 1..count {
            parts.push(get_v(&result, &PropertyKey::from_index(capture))?);
            if is_full(&parts) {
                return Ok(create_array_from_list(parts).into());
            }
        }
        index = start;
    }
    parts.push(text.substring(start, text.len()).into());
    Ok(create_array_from_list(parts).into())
}

/// [`split`] without a limit, for an [`unpatched`] expression that isn't sticky.
fn split_unpatched(regexp: &RegExp, text: &JsString) -> Value {
    let parts = regexp.split(text, true).into_iter();
    create_array_from_list(parts.map(OptionalString::value)).into()
}

/// The parts of [`split_unpatched`].
fn parts(regexp: &RegExp, text: &JsString, is_remembered: bool) -> Vec<OptionalString> {
    if text.is_empty() {
        let found = regexp.find(text, 0);
        if let Some(found) = &found
            && is_remembered
        {
            remember(text, found);
        }
        let whole = found.is_none().then(|| text.clone().into());
        return whole.into_iter().collect();
    }
    let mut parts: Vec<OptionalString> = Vec::new();
    let mut start = 0;
    let mut index = 0;
    let mut last = None;
    while index < text.len()
        && let Some(found) = regexp.find(text, index)
        && found.start() < text.len()
    {
        let end = found.end();
        if end == start {
            index = advance(text, found.start(), regexp.is_unicode);
            last = Some(found);
            continue;
        }
        parts.push(text.substring(start, found.start()).into());
        for group in found.groups().skip(1) {
            parts.push(match group {
                Some(range) => text.substring(range.start, range.end).into(),
                None => OptionalString::UNDEFINED,
            });
        }
        start = end;
        index = end;
        last = Some(found);
    }
    if let Some(found) = &last
        && is_remembered
    {
        remember(text, found);
    }
    parts.push(text.substring(start, text.len()).into());
    parts
}

/// Where an [`unpatched`] expression matches at or after `index`; the text's length if nowhere.
fn next_match(object: &Object, text: &JsString, index: usize) -> Option<usize> {
    let regexp = unpatched(object)?;
    let mut found = None;
    regexp.find_each(text, index, |first| {
        found = Some(first);
        false
    });
    Some(match found {
        Some(found) => found.start(),
        None if regexp.is_unicode => index,
        None => text.len(),
    })
}

/// `RegExp.escape`.
fn escape(call: &Call<'_>) -> Completion {
    let Value::String(text) = call.argument(0) else {
        return Err(error::type_error("Argument must be a string"));
    };
    let mut out = StringBuilder::default();
    let mut index = 0;
    while let Some((point, width)) = text.code_point_at(index) {
        let character = char::from_u32(point).unwrap_or('\u{fffd}');
        let is_lone = char::from_u32(point).is_none();
        if index == 0 && character.is_ascii_alphanumeric() {
            out.push_str(&format!("\\x{point:02x}"));
        } else if "^$\\.*+?()[]{}|/".contains(character) {
            out.push_str("\\");
            out.push_code_point(point);
        } else if let Some(control) = match character {
            '\t' => Some("\\t"),
            '\n' => Some("\\n"),
            '\u{b}' => Some("\\v"),
            '\u{c}' => Some("\\f"),
            '\r' => Some("\\r"),
            _ => None,
        } {
            out.push_str(control);
        } else if ",-=<>#&!%:;@~'`\"".contains(character)
            || is_lone
            || crate::operations::is_whitespace(u16::try_from(point).unwrap_or(0))
        {
            if point <= 0xFF {
                out.push_str(&format!("\\x{point:02x}"));
            } else {
                out.push_str(&format!("\\u{point:04x}"));
            }
        } else {
            out.push_code_point(point);
        }
        index += width;
    }
    Ok(out.finish().into())
}

/// The getter of a flag's property.
fn flag(call: &Call<'_>, flag: char, name: &str) -> Completion {
    if let Some(regexp) = slots(call.this) {
        return Ok(regexp.has(flag).into());
    }
    if call.this.as_object() == Some(&intrinsics().regexp_prototype) {
        return Ok(Value::Undefined);
    }
    Err(error::type_error(&format!(
        "RegExp.prototype.{name} getter called on non-RegExp object"
    )))
}

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.regexp_prototype;
    let constructor = realm.constructor("RegExp", 2, prototype, construct);
    constructor.methods(&[("escape", 1, escape)]);
    constructor.getter(Symbol::species(), |call| Ok(call.this.clone()));
    set_up_last_match(&constructor);
    realm.set_function(crate::realm::IntrinsicFunction::regexp, constructor);

    let exec_method = function::builtin("exec", 1, |call| {
        let Some(regexp) = slots(call.this) else {
            return Err(super::incompatible_receiver(
                "RegExp.prototype.exec",
                call.this,
            ));
        };
        let object = this_object(call, "exec")?;
        builtin_exec(object, &regexp, &to_string(call.borrowed(0))?)
    });
    prototype.define("exec", (&exec_method).into(), Attributes::HIDDEN);
    let _ = realm.originals.exec.set(exec_method);

    let getters: [(&str, function::Code); 8] = [
        ("dotAll", |call| flag(call, 's', "dotAll")),
        ("global", |call| flag(call, 'g', "global")),
        ("hasIndices", |call| flag(call, 'd', "hasIndices")),
        ("ignoreCase", |call| flag(call, 'i', "ignoreCase")),
        ("multiline", |call| flag(call, 'm', "multiline")),
        ("sticky", |call| flag(call, 'y', "sticky")),
        ("unicode", |call| flag(call, 'u', "unicode")),
        ("unicodeSets", |call| flag(call, 'v', "unicodeSets")),
    ];
    for (name, code) in getters {
        prototype.getter(name, code);
    }
    prototype.getter("flags", |call| {
        let object = this_object(call, "flags")?;
        let mut flags = StringBuilder::default();
        for (flag, name) in FLAGS {
            if to_boolean(&object.get(&PropertyKey::from(name), call.this)?) {
                flags.push_str(flag.encode_utf8(&mut [0; 4]));
            }
        }
        Ok(flags.finish().into())
    });
    prototype.getter("source", |call| {
        if let Some(regexp) = slots(call.this) {
            return Ok(escape_pattern(&regexp.source).into());
        }
        if call.this.as_object() == Some(&intrinsics().regexp_prototype) {
            return Ok("(?:)".into());
        }
        Err(error::type_error(
            "RegExp.prototype.source getter called on non-RegExp object",
        ))
    });
    prototype.methods(&[
        ("compile", 2, |call| {
            let Value::Object(object) = call.this else {
                return Err(super::incompatible_receiver(
                    "RegExp.prototype.compile",
                    call.this,
                ));
            };
            let Slots::RegExp(slot, recompiles_in) = object.slots() else {
                return Err(super::incompatible_receiver(
                    "RegExp.prototype.compile",
                    call.this,
                ));
            };
            if !recompiles_in.is_some_and(|realm| std::ptr::eq(realm, intrinsics())) {
                return Err(error::type_error(
                    "RegExp.prototype.compile was called on an expression of a subclass or another realm",
                ));
            }
            let text = |value: Value| match value {
                Value::Undefined => Ok(JsString::empty()),
                value => to_string(&value),
            };
            let compiled = match slots(call.borrowed(0)) {
                Some(_) if !call.borrowed(1).is_undefined() => {
                    return Err(error::type_error("Invalid flags"));
                }
                Some(regexp) => regexp,
                None => RegExp::compile(&text(call.argument(0))?, &text(call.argument(1))?)?,
            };
            slot.replace(compiled);
            set_last_index(object, 0)?;
            Ok(object.into())
        }),
        ("test", 1, |call| {
            let object = this_object(call, "test")?;
            let text = to_string(call.borrowed(0))?;
            if is_original_exec(&object.read(site!("exec"))?)
                && let Some(regexp) = slots(call.this)
            {
                return Ok(find(object, &regexp, &text, true)?.is_some().into());
            }
            Ok((!matches!(exec(object, &text)?, Value::Null)).into())
        }),
        ("toString", 0, |call| {
            let object = this_object(call, "toString")?;
            let mut out = StringBuilder::default();
            out.push_str("/");
            out.push(&to_string(&object.read(site!("source"))?)?);
            out.push_str("/");
            out.push(&to_string(&object.read(site!("flags"))?)?);
            Ok(out.finish().into())
        }),
    ]);
    prototype.symbol_method(Symbol::match_(), 1, match_);
    prototype.symbol_method(Symbol::match_all(), 1, match_all);
    prototype.symbol_method(Symbol::replace(), 2, replace);
    prototype.symbol_method(Symbol::search(), 1, search);
    prototype.symbol_method(Symbol::split(), 2, split);
}

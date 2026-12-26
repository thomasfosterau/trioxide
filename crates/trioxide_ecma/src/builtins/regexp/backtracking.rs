//! A matcher for most regular expressions, which goes back as ECMA-262's does (§22.2.2) but looks
//! at the next character first, so that it seldom has to.

use std::{cell::RefCell, ops::Range, rc::Rc, sync::OnceLock};

use smallvec::SmallVec;

use super::simple::{LAST, Parser, SPACES, Set, complement};
use crate::JsString;

/// What a slot holds that nothing was saved in.
const UNSET: usize = usize::MAX;
/// The most instructions that a pattern may need, as repeated groups are written out.
const MOST_OPS: usize = 1000;
/// How deep groups may be inside each other.
const DEEPEST: usize = 40;

/// Where each group starts and ends.
pub(super) type Slots = SmallVec<[usize; 8]>;
/// The names of groups, in order, with their numbers from 1.
pub(super) type Names = Rc<[(Box<str>, usize)]>;

/// A compiled pattern.
pub(super) struct Program {
    ops: Vec<Op>,
    sets: Vec<Set>,
    /// How many of the slots are for groups. The rest is for loops.
    group_slots: usize,
    slots: usize,
    /// Whether it only matches at the start of a text.
    is_at_start: bool,
    /// The characters a match starts with, unless it can be empty.
    first: Option<Set>,
    /// The second ones, unless a match can be shorter.
    second: Option<Set>,
    /// The set of a loop without an end that a match starts with. Where that didn't lead to a match,
    /// starting later in the same run of its characters doesn't either.
    run: Option<SetId>,
    /// Whether it only knows how to match texts of one byte for each code unit.
    is_narrow: bool,
    ignores_case: bool,
    pub(super) names: Option<Names>,
    /// What was left to try, kept for its memory.
    stack: RefCell<Vec<Entry>>,
}

/// The number of a set.
type SetId = usize;

enum Op {
    Unit(u16),
    Set(SetId),
    Repeat(Repeat),
    /// Goes on with the first, then with the second.
    Split(Branch, Branch),
    Jump(usize),
    Save(usize),
    /// Forgets what groups matched in the last round of a loop.
    Clear(Range<usize>),
    /// Whether the position has changed since it was saved in this slot.
    HasMoved(usize),
    Start,
    End,
    LineStart,
    LineEnd,
    /// Whether it is at the edge of a word, or isn't.
    Edge(bool),
    /// Whether the instructions up to the second don't match here, or do.
    Look {
        is_negated: bool,
        end: usize,
    },
    /// What a group matched, again.
    Again(usize),
    Accept,
}

/// A repeated set.
struct Repeat {
    set: SetId,
    least: usize,
    most: usize,
    is_greedy: bool,
    /// Whether no fewer characters than it can take could match.
    is_final: bool,
    /// What has to follow, if that is known.
    next: Option<SetId>,
}

struct Branch {
    to: usize,
    /// What it starts with, unless it could match nothing.
    first: Option<SetId>,
}

/// Something left to try.
enum Entry {
    Go {
        op: usize,
        at: usize,
    },
    /// A greedy loop could take fewer characters, down to `from`.
    Fewer {
        op: usize,
        from: usize,
        at: usize,
    },
    /// A lazy one could take more, up to `to`.
    More {
        op: usize,
        at: usize,
        to: usize,
    },
    Restore {
        slot: usize,
        to: usize,
    },
}

enum Node {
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
    fn can_be_empty(&self) -> bool {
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

/// `Canonicalize` without the `u` flag, of every code unit.
fn upper_case() -> &'static [u16] {
    static UNITS: OnceLock<Vec<u16>> = OnceLock::new();
    UNITS.get_or_init(|| {
        let upper = |unit: u16| {
            let mut upper = char::from_u32(unit.into())?.to_uppercase();
            let one = u16::try_from(u32::from(upper.next()?)).ok()?;
            (upper.next().is_none() && (unit < 0x80 || one >= 0x80)).then_some(one)
        };
        (0..=LAST).map(|unit| upper(unit).unwrap_or(unit)).collect()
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
        let upper = upper_case();
        let mut has = vec![false; upper.len()];
        for &(from, to) in &ranges {
            for upper in &upper[usize::from(from)..=usize::from(to)] {
                has[usize::from(*upper)] = true;
            }
        }
        ranges.extend((0..=LAST).filter_map(|unit| {
            let is_in = has[usize::from(upper[usize::from(unit)])];
            is_in.then_some((unit, unit))
        }));
    }
    Some(ranges)
}

/// The same with the `u` flag, for texts of one byte for each code unit.
fn fold_unicode(mut ranges: Vec<(u16, u16)>) -> Option<Vec<(u16, u16)>> {
    fold_ascii(&mut ranges);
    has_no_case(&ranges).then_some(ranges)
}

/// Reads a pattern that is known to be valid. What this matcher doesn't do is `None`.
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

/// Writes the instructions of a pattern.
struct Writer {
    ops: Vec<Op>,
    slots: usize,
    is_multiline: bool,
    /// How many nodes it has written, counting each round of repeated ones.
    nodes: usize,
}

impl Writer {
    fn push(&mut self, op: Op) -> Option<usize> {
        self.ops.push(op);
        (self.ops.len() <= MOST_OPS).then_some(self.ops.len() - 1)
    }

    /// A split whose branches are known later.
    fn split(&mut self) -> Option<usize> {
        let branch = || Branch { to: 0, first: None };
        self.push(Op::Split(branch(), branch()))
    }

    /// Makes the split at `split` go to `inside` first, or to `after` if it isn't greedy.
    fn set_split(&mut self, split: usize, inside: usize, after: usize, is_greedy: bool) {
        if let Op::Split(first, second) = &mut self.ops[split] {
            (first.to, second.to) = if is_greedy {
                (inside, after)
            } else {
                (after, inside)
            };
        }
    }

    fn node(&mut self, node: &Node) -> Option<()> {
        self.nodes += 1;
        if self.nodes > 10 * MOST_OPS {
            return None;
        }
        match node {
            Node::Set(set) => {
                self.push(Op::Set(*set))?;
            }
            Node::Sequence(nodes) => {
                for node in nodes {
                    self.node(node)?;
                }
            }
            Node::Either(nodes) => {
                let mut jumps = Vec::new();
                for (index, node) in nodes.iter().enumerate() {
                    if index + 1 == nodes.len() {
                        self.node(node)?;
                        break;
                    }
                    let split = self.split()?;
                    self.node(node)?;
                    jumps.push(self.push(Op::Jump(0))?);
                    self.set_split(split, split + 1, self.ops.len(), true);
                }
                let end = self.ops.len();
                for jump in jumps {
                    self.ops[jump] = Op::Jump(end);
                }
            }
            Node::Group(group, node) => {
                self.push(Op::Save(2 * group - 2))?;
                self.node(node)?;
                self.push(Op::Save(2 * group - 1))?;
            }
            Node::Repeat {
                node,
                least,
                most,
                is_greedy,
                slots,
            } => self.repeat(node, *least, *most, *is_greedy, slots)?,
            Node::Start if self.is_multiline => {
                self.push(Op::LineStart)?;
            }
            Node::Start => {
                self.push(Op::Start)?;
            }
            Node::End if self.is_multiline => {
                self.push(Op::LineEnd)?;
            }
            Node::End => {
                self.push(Op::End)?;
            }
            Node::Edge(is_edge) => {
                self.push(Op::Edge(*is_edge))?;
            }
            Node::Again(group) => {
                self.push(Op::Again(*group))?;
            }
            Node::Look(is_negated, node) => {
                let look = self.push(Op::Jump(0))?;
                self.node(node)?;
                self.push(Op::Accept)?;
                self.ops[look] = Op::Look {
                    is_negated: *is_negated,
                    end: self.ops.len(),
                };
            }
        }
        Some(())
    }

    fn repeat(
        &mut self,
        node: &Node,
        least: usize,
        most: usize,
        is_greedy: bool,
        slots: &Range<usize>,
    ) -> Option<()> {
        if let Node::Set(set) = node {
            self.push(Op::Repeat(Repeat {
                set: *set,
                least,
                most,
                is_greedy,
                is_final: false,
                next: None,
            }))?;
            return Some(());
        }
        let round = |writer: &mut Self| {
            if !slots.is_empty() && most > 1 {
                writer.push(Op::Clear(slots.clone()))?;
            }
            writer.node(node)
        };
        for _ in 0..least {
            round(self)?;
        }
        let can_be_empty = node.can_be_empty();
        // A round that is optional has to match something.
        let optional = |writer: &mut Self| {
            if !can_be_empty {
                return round(writer);
            }
            let slot = writer.slots;
            writer.slots += 1;
            writer.push(Op::Save(slot))?;
            round(writer)?;
            writer.push(Op::HasMoved(slot)).map(drop)
        };
        if most == usize::MAX {
            let split = self.split()?;
            optional(self)?;
            self.push(Op::Jump(split))?;
            self.set_split(split, split + 1, self.ops.len(), is_greedy);
            return Some(());
        }
        let mut splits = Vec::new();
        for _ in least..most {
            splits.push(self.split()?);
            optional(self)?;
        }
        for split in splits {
            self.set_split(split, split + 1, self.ops.len(), is_greedy);
        }
        Some(())
    }
}

/// What can come next from somewhere in a pattern.
#[derive(Default)]
struct Ahead {
    /// The instructions that take a character.
    takers: Vec<usize>,
    /// Whether it surely matches with nothing more.
    is_done: bool,
    /// Whether it could, if what it asks of the position holds.
    may_be_done: bool,
}

impl Ahead {
    /// Looks from the instruction `from`. If `is_inside`, more characters follow, so the end of
    /// the text isn't here.
    fn new(ops: &[Op], from: usize, is_inside: bool) -> Self {
        let mut it = Self::default();
        let mut seen = vec![[false; 2]; ops.len()];
        let mut left = vec![(from, true)];
        while let Some((at, is_sure)) = left.pop() {
            if std::mem::replace(&mut seen[at][usize::from(is_sure)], true) {
                continue;
            }
            match &ops[at] {
                Op::Unit(_) | Op::Set(_) => it.takers.push(at),
                Op::Repeat(repeat) => {
                    it.takers.push(at);
                    if repeat.least == 0 {
                        left.push((at + 1, is_sure));
                    }
                }
                Op::Split(first, second) => {
                    left.extend([(first.to, is_sure), (second.to, is_sure)]);
                }
                Op::Jump(to) => left.push((*to, is_sure)),
                Op::Save(_) | Op::Clear(_) => left.push((at + 1, is_sure)),
                Op::End if is_inside => {}
                Op::HasMoved(_)
                | Op::Start
                | Op::End
                | Op::LineStart
                | Op::LineEnd
                | Op::Edge(_) => left.push((at + 1, false)),
                Op::Look { end, .. } => left.push((*end, false)),
                Op::Accept if is_sure => it.is_done = true,
                // The first could be anything, or nothing.
                Op::Again(_) | Op::Accept => it.may_be_done = true,
            }
        }
        it
    }

    /// The characters that have to come next, unless it could match without any.
    fn first(&self, ops: &[Op], sets: &[Set]) -> Option<Set> {
        if self.is_done || self.may_be_done {
            return None;
        }
        let ranges = self.takers.iter().flat_map(|at| match &ops[*at] {
            Op::Unit(unit) => vec![(*unit, *unit)],
            Op::Set(set) | Op::Repeat(Repeat { set, .. }) => sets[*set].ranges.clone(),
            _ => Vec::new(),
        });
        Some(Set::new(ranges.collect(), false))
    }
}

impl Program {
    /// The program of the pattern `source`, unless it needs what this matcher doesn't have. It is
    /// known to be valid.
    pub(super) fn new(source: &JsString, flags: &str) -> Option<Self> {
        let units = source.to_units();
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
                units: &units,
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
        if !reader.parser.units.is_empty() || reader.last_again > reader.groups {
            return None;
        }
        let group_slots = 2 * reader.groups;
        let mut writer = Writer {
            ops: Vec::new(),
            slots: group_slots,
            is_multiline: flags.contains('m'),
            nodes: 0,
        };
        writer.node(&node)?;
        writer.push(Op::Accept)?;
        let mut it = Self {
            ops: writer.ops,
            sets: reader.sets,
            group_slots,
            slots: writer.slots,
            is_at_start: false,
            first: None,
            second: None,
            run: None,
            is_narrow: is_unicode,
            ignores_case,
            names: (!reader.names.is_empty()).then(|| reader.names.into()),
            stack: RefCell::default(),
        };
        it.look_ahead();
        Some(it)
    }

    /// Finds out what can follow each choice.
    fn look_ahead(&mut self) {
        let mut start = self.ops.iter().filter(|op| !matches!(op, Op::Save(_)));
        let is_again = self.ops.iter().any(|op| matches!(op, Op::Again(_)));
        self.run = match start.next() {
            Some(Op::Repeat(it)) if it.least <= 1 && it.most == usize::MAX && !is_again => {
                Some(it.set)
            }
            _ => None,
        };
        let first = Ahead::new(&self.ops, 0, false);
        self.is_at_start = matches!(self.ops[0], Op::Start);
        self.first = first.first(&self.ops, &self.sets);
        if self.first.is_some() {
            self.second = self.after(&first);
        }
        for at in 0..self.ops.len() {
            match &self.ops[at] {
                Op::Set(set) => {
                    if let [(from, to)] = self.sets[*set].ranges[..]
                        && from == to
                    {
                        self.ops[at] = Op::Unit(from);
                    }
                }
                Op::Split(first, second) => {
                    let branches = [first.to, second.to].map(|to| {
                        let set = Ahead::new(&self.ops, to, false).first(&self.ops, &self.sets);
                        let first = set.map(|set| self.add(set));
                        Branch { to, first }
                    });
                    let [first, second] = branches;
                    self.ops[at] = Op::Split(first, second);
                }
                Op::Repeat(repeat) => {
                    let ahead = Ahead::new(&self.ops, at + 1, true);
                    let next = ahead.first(&self.ops, &self.sets);
                    let set = &self.sets[repeat.set];
                    let is_final =
                        ahead.is_done || next.as_ref().is_some_and(|it| !it.overlaps(set));
                    let next = next.map(|set| self.add(set));
                    if let Op::Repeat(repeat) = &mut self.ops[at] {
                        repeat.is_final = repeat.is_greedy && is_final;
                        repeat.next = next;
                    }
                }
                _ => {}
            }
        }
    }

    /// The characters that can come second, unless there may be none.
    fn after(&self, first: &Ahead) -> Option<Set> {
        let mut ranges = Vec::new();
        for &at in &first.takers {
            if let Op::Repeat(repeat) = &self.ops[at] {
                ranges.extend(&self.sets[repeat.set].ranges);
            }
            let next = Ahead::new(&self.ops, at + 1, false).first(&self.ops, &self.sets)?;
            ranges.extend(next.ranges);
        }
        Some(Set::new(ranges, false))
    }

    fn add(&mut self, set: Set) -> SetId {
        let known = self.sets.iter().position(|it| it.ranges == set.ranges);
        known.unwrap_or_else(|| {
            self.sets.push(set);
            self.sets.len() - 1
        })
    }

    /// Whether it can match texts with characters above U+00FF too.
    pub(super) fn matches_wide(&self) -> bool {
        !self.is_narrow
    }

    /// The first match at or after `start`, or only one there if `is_sticky`.
    pub(super) fn find<U: Copy + Into<u16>>(
        &self,
        text: &[U],
        start: usize,
        is_sticky: bool,
    ) -> Option<(Range<usize>, Slots)> {
        let mut stack = self.stack.take();
        stack.clear();
        let mut slots = SmallVec::from_elem(UNSET, self.slots);
        let mut start = start;
        let found = loop {
            if !is_sticky && !self.is_at_start {
                match self.candidate(text, start) {
                    Some(at) => start = at,
                    None => break None,
                }
            }
            if let Some(end) = self.run(text, 0, start, &mut slots, &mut stack) {
                break Some(start..end);
            }
            if is_sticky || self.is_at_start || start >= text.len() {
                break None;
            }
            start += match self.run {
                Some(set) => {
                    let set = &self.sets[set];
                    let rest = text[start..].iter();
                    let run = rest.take_while(|unit| set.contains((**unit).into()));
                    run.count().max(1)
                }
                None => 1,
            };
            slots.fill(UNSET);
        };
        self.stack.replace(stack);
        slots.truncate(self.group_slots);
        found.map(|range| (range, slots))
    }

    /// The next place at or after `start` whose first characters could start a match.
    #[inline]
    fn candidate<U: Copy + Into<u16>>(&self, text: &[U], start: usize) -> Option<usize> {
        let Some(first) = &self.first else {
            return Some(start);
        };
        let rest = &text[start..];
        let Some(second) = &self.second else {
            let found = rest.iter().position(|it| first.contains((*it).into()));
            return found.map(|at| start + at);
        };
        let mut pairs = rest.windows(2);
        let found = pairs
            .position(|pair| first.contains(pair[0].into()) && second.contains(pair[1].into()));
        found.map(|at| start + at)
    }

    /// Where the instructions from `op` on match up to, from `at` on.
    fn run<U: Copy + Into<u16>>(
        &self,
        text: &[U],
        mut op: usize,
        mut at: usize,
        slots: &mut Slots,
        stack: &mut Vec<Entry>,
    ) -> Option<usize> {
        let base = stack.len();
        // Nothing has to be restored while there is nothing else to try.
        let save = |slots: &mut Slots, stack: &mut Vec<Entry>, slot: usize, value: usize| {
            if stack.len() > base {
                let to = slots[slot];
                stack.push(Entry::Restore { slot, to });
            }
            slots[slot] = value;
        };
        let unit = |at: usize| -> Option<u16> { text.get(at).map(|unit| (*unit).into()) };
        let can_start = |branch: &Branch, at: usize| match branch.first {
            Some(set) => unit(at).is_some_and(|unit| self.sets[set].contains(unit)),
            None => true,
        };
        loop {
            let matches = match &self.ops[op] {
                Op::Unit(expected) => {
                    let is_it = unit(at) == Some(*expected);
                    at += 1;
                    is_it
                }
                Op::Set(set) => {
                    let is_in = unit(at).is_some_and(|unit| self.sets[*set].contains(unit));
                    at += 1;
                    is_in
                }
                Op::Repeat(repeat) => {
                    let set = &self.sets[repeat.set];
                    let rest = &text[at..];
                    let wanted = if repeat.is_greedy {
                        repeat.most
                    } else {
                        repeat.least
                    };
                    let count = rest.iter().take(wanted);
                    let count = count
                        .take_while(|unit| set.contains((**unit).into()))
                        .count();
                    let is_enough = count >= repeat.least;
                    if is_enough && repeat.is_greedy {
                        if !repeat.is_final && count > repeat.least {
                            let from = at + repeat.least;
                            let at = at + count;
                            stack.push(Entry::Fewer { op, from, at });
                        }
                    } else if is_enough && repeat.most > repeat.least {
                        let to = at.saturating_add(repeat.most).min(text.len());
                        let at = at + count;
                        stack.push(Entry::More { op, at, to });
                    }
                    at += count;
                    is_enough
                }
                Op::Split(first, second) => {
                    if !can_start(first, at) {
                        op = second.to;
                        continue;
                    }
                    if can_start(second, at) {
                        stack.push(Entry::Go { op: second.to, at });
                    }
                    op = first.to;
                    continue;
                }
                Op::Jump(to) => {
                    op = *to;
                    continue;
                }
                Op::Save(slot) => {
                    save(slots, stack, *slot, at);
                    true
                }
                Op::Clear(range) => {
                    for slot in range.clone() {
                        if slots[slot] != UNSET {
                            save(slots, stack, slot, UNSET);
                        }
                    }
                    true
                }
                Op::HasMoved(slot) => slots[*slot] != at,
                Op::Start => at == 0,
                Op::End => at == text.len(),
                Op::LineStart => at == 0 || unit(at - 1).is_some_and(is_line_end),
                Op::LineEnd => unit(at).is_none_or(is_line_end),
                Op::Edge(is_edge) => {
                    let is_before = at > 0 && unit(at - 1).is_some_and(is_in_word);
                    let is_after = unit(at).is_some_and(is_in_word);
                    (is_before != is_after) == *is_edge
                }
                Op::Look { is_negated, end } => {
                    let height = stack.len();
                    let before = slots.clone();
                    let is_found = self.run(text, op + 1, at, slots, stack).is_some();
                    stack.truncate(height);
                    if *is_negated || !is_found {
                        *slots = before;
                    } else if stack.len() > base {
                        for (slot, to) in before.into_iter().enumerate() {
                            if slots[slot] != to {
                                stack.push(Entry::Restore { slot, to });
                            }
                        }
                    }
                    op = *end - 1;
                    is_found != *is_negated
                }
                Op::Again(group) => {
                    let range = self::group(&slots[2 * group - 2..2 * group]).unwrap_or_default();
                    let end = at + range.len();
                    let is_same = text.get(at..end).is_some_and(|units| {
                        let mut pairs = units.iter().zip(&text[range]);
                        pairs.all(|(unit, other)| self.is_same((*unit).into(), (*other).into()))
                    });
                    at = end;
                    is_same
                }
                Op::Accept => return Some(at),
            };
            if matches {
                op += 1;
                continue;
            }
            // Goes back to what is left to try.
            loop {
                if stack.len() == base {
                    return None;
                }
                match stack.pop()? {
                    Entry::Restore { slot, to } => slots[slot] = to,
                    Entry::Go { op: to, at: from } => {
                        (op, at) = (to, from);
                        break;
                    }
                    Entry::Fewer {
                        op: repeat,
                        from,
                        at: last,
                    } => {
                        let next = self.next(repeat);
                        let fits = text[from..last].iter().rposition(|unit| {
                            next.is_none_or(|next| next.contains((*unit).into()))
                        });
                        let Some(shorter) = fits else {
                            continue;
                        };
                        at = from + shorter;
                        if at > from {
                            stack.push(Entry::Fewer {
                                op: repeat,
                                from,
                                at,
                            });
                        }
                        op = repeat + 1;
                        break;
                    }
                    Entry::More {
                        op: repeat,
                        at: last,
                        to,
                    } => {
                        let Op::Repeat(Repeat { set, .. }) = &self.ops[repeat] else {
                            continue;
                        };
                        let set = &self.sets[*set];
                        let next = self.next(repeat);
                        at = last;
                        let is_longer = loop {
                            if at >= to || !unit(at).is_some_and(|unit| set.contains(unit)) {
                                break false;
                            }
                            at += 1;
                            // At the end of the text, only its end can follow.
                            let Some(next) = next else { break true };
                            if unit(at).is_none_or(|unit| next.contains(unit)) {
                                break true;
                            }
                        };
                        if !is_longer {
                            continue;
                        }
                        stack.push(Entry::More { op: repeat, at, to });
                        op = repeat + 1;
                        break;
                    }
                }
            }
        }
    }

    fn is_same(&self, unit: u16, other: u16) -> bool {
        let upper = |unit: u16| upper_case()[usize::from(unit)];
        unit == other || self.ignores_case && upper(unit) == upper(other)
    }

    /// What has to follow the loop at `op`.
    fn next(&self, op: usize) -> Option<&Set> {
        match &self.ops[op] {
            Op::Repeat(Repeat { next, .. }) => next.map(|next| &self.sets[next]),
            _ => None,
        }
    }
}

/// The range that a group matched.
pub(super) fn group(slots: &[usize]) -> Option<Range<usize>> {
    match slots {
        [start, end] if *start != UNSET && *end != UNSET => Some(*start..*end),
        _ => None,
    }
}

fn is_line_end(unit: u16) -> bool {
    matches!(unit, 0xa | 0xd | 0x2028 | 0x2029)
}

fn is_in_word(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|unit| unit.is_ascii_alphanumeric() || unit == b'_')
}

#[cfg(test)]
mod tests {
    use regress::Regex;

    use super::{Program, Range, group};

    /// Compares every match in `text` from every position with the engine's.
    fn compare(pattern: &str, flags: &str, texts: &[&str]) {
        let program = Program::new(&pattern.into(), flags);
        let program = program.unwrap_or_else(|| panic!("/{pattern}/{flags} isn't supported"));
        let regex = Regex::with_flags(pattern, flags).expect(pattern);
        for text in texts {
            let units: Vec<u16> = text.encode_utf16().collect();
            let bytes: Option<Vec<u8>> = units.iter().map(|it| u8::try_from(*it).ok()).collect();
            for start in 0..=units.len() {
                let expected = regex.find_from_ucs2(&units, start).next();
                let expected = expected.map(|it| (it.range(), it.captures.clone()));
                let check = |found: Option<(Range<usize>, super::Slots)>| {
                    let found = found.map(|(range, slots)| {
                        let groups: Vec<_> = slots.chunks(2).map(group).collect();
                        (range, groups)
                    });
                    assert_eq!(
                        found, expected,
                        "/{pattern}/{flags} in {text:?} from {start}"
                    );
                };
                if let Some(bytes) = &bytes {
                    check(program.find(bytes, start, false));
                }
                if program.matches_wide() {
                    check(program.find(&units, start, false));
                }
            }
        }
    }

    #[test]
    fn finds_what_the_engine_finds() {
        let texts = [
            "",
            "2026-12-26",
            "a.b+c@example-site.com, x@y.z",
            "The wife and the daughters of a MAN; truth",
            "\u{e9}t\u{e9} \u{c9}T\u{c9}\u{a0}\u{ff}\u{178}\u{b5}\u{39c}",
            "aXbxABab\nab\r\nb\u{2028}a",
            "sKk\u{131}I",
            "<a href=\"x\">text</a><b/>",
            "aaaaab aaab ab",
        ];
        for pattern in [
            r"^(\d{4})-(\d{2})-(\d{2})$",
            r"^([a-z0-9_.+-]+)@([a-z0-9-]+)\.([a-z]{2,})",
            "man|wife|truth|daughters",
            r"([a-z]+)s\b",
            r"\B[a-z]",
            "<(\\w+)([^>]*?)>",
            "(?<year>\\d+)-(?<month>\\d+)",
            "(a*)*b",
            "(a*)+",
            "(?:(a)|(b)|c)+",
            "(?:a|ab)(?:c|bcd)?(d*)",
            "(?=(?:a+))a*b",
            "a(?!b)",
            "x*?b",
            ".+?b$",
            "a{2,3}?b",
            "(a{2,3}){1,2}",
            "(?:a?){3}b",
            "^",
            "$",
            "^a|b$",
            "[\u{e0}-\u{ff}]+",
            "[^\u{e9}]+",
            "\u{b5}",
            "[^a-z]+",
            r"\S+",
            "()|a",
            "",
            "(z)((a+)?(b+)?(c))*",
            r"(\w)\1",
            r"(?<it>[ab]+?)\k<it>",
            r"(?=(\w+))\1:?",
            r"(?!(a)b)\1a",
        ] {
            for flags in ["", "i", "m", "s", "im"] {
                compare(pattern, flags, &texts);
            }
        }
        for pattern in ["[^a]+", ".b", r"\S+", "(?:)", "[a-z]+"] {
            compare(pattern, "u", &texts[..4]);
            compare(pattern, "iu", &texts[..4]);
        }
    }

    #[test]
    fn leaves_the_rest_to_the_engine() {
        for pattern in [
            "(?<=a)b",
            r"(a)\2",
            r"\k<a>(?<a>x)",
            "a{",
            "]",
            r"\cA",
            "(?i:a)",
            "(?:a{500}b){501}",
            "(?:(?:){900}){900}",
        ] {
            assert!(Program::new(&pattern.into(), "").is_none(), "/{pattern}/");
        }
        for (pattern, flags) in [
            ("[a]", "v"),
            (r"\p{L}", "u"),
            ("\u{1f600}?", "u"),
            (r"\w", "iu"),
        ] {
            assert!(
                Program::new(&pattern.into(), flags).is_none(),
                "/{pattern}/{flags}"
            );
        }
    }
}

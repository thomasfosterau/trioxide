//! Writes a matcher in Rust for a regular expression, for texts of one byte for each code unit.
//!
//! What comes after a part of a pattern is written inside it. Code that gets to its end hasn't
//! matched, so that what is around it tries the next way, and a match returns. Where only the first
//! way through a part can lead to a match, the part is a closure that returns where that ends, so
//! that nothing goes back into it. Patterns that would need a stack are left to the runtime.

use std::fmt::Write as _;

use self::pattern::{Node, Pattern, SetId};

#[expect(dead_code, reason = "the matchers of the runtime use more of it")]
#[path = "../../trioxide_ecma/src/builtins/regexp/pattern.rs"]
mod pattern;

/// How long the code of a matcher may get.
const LONGEST: usize = 40_000;
/// Longer code than this is written once, though several ways lead there.
const SHORT: usize = 160;
/// How many rounds of a loop may be written out.
const MOST_ROUNDS: usize = 8;
/// How many groups a pattern may have.
const MOST_GROUPS: usize = 24;

/// Which code units there are in a set.
type Units = [bool; 256];

fn union(one: &Units, other: &Units) -> Units {
    std::array::from_fn(|unit| one[unit] || other[unit])
}

fn are_apart(one: &Units, other: &Units) -> bool {
    one.iter().zip(other).all(|(one, other)| !(*one && *other))
}

/// The one unit of a set.
fn only(units: &Units) -> Option<u8> {
    let mut all = (0..=u8::MAX).filter(|unit| units[usize::from(*unit)]);
    let first = all.next()?;
    all.next().is_none().then_some(first)
}

/// What has to come next for a match.
#[derive(Clone)]
struct Follow {
    /// Whether it surely matches, whatever comes.
    is_done: bool,
    /// The units that can come next where the text goes on, if that is known.
    next: Option<Units>,
}

impl Follow {
    const DONE: Self = Self {
        is_done: true,
        next: None,
    };
    const UNKNOWN: Self = Self {
        is_done: false,
        next: None,
    };

    fn or(&self, other: &Self) -> Self {
        Self {
            is_done: self.is_done || other.is_done,
            next: self
                .next
                .as_ref()
                .zip(other.next.as_ref())
                .map(|(one, other)| union(one, other)),
        }
    }

    /// The same if it isn't sure.
    fn unsure(self) -> Self {
        Self {
            is_done: false,
            ..self
        }
    }

    /// Whether nothing that starts with one of `units` can come next.
    fn excludes(&self, units: Option<&Units>) -> bool {
        let next = self.next.as_ref().filter(|_| !self.is_done);
        next.zip(units)
            .is_some_and(|(next, units)| are_apart(next, units))
    }
}

/// The code for the rest of a pattern, and what that needs.
#[derive(Clone)]
struct Rest {
    code: String,
    follow: Follow,
}

struct Writer {
    sets: Vec<Units>,
    is_multiline: bool,
    ignores_case: bool,
    groups: usize,
    next_id: usize,
    /// What the closure around the code being written returns.
    result: String,
    /// The tables of the sets that aren't a few ranges.
    tables: Vec<Units>,
}

/// A function that matches a pattern.
pub struct Matcher {
    /// The function.
    pub item: String,
    /// The `js::Matcher` with it.
    pub value: String,
}

/// A function `name` that matches the pattern, if it can be written.
pub fn matcher(name: &str, source: &str, flags: &str) -> Option<Matcher> {
    let units: Vec<u16> = source.encode_utf16().collect();
    let pattern = Pattern::read(&units, flags)?;
    if pattern.groups > MOST_GROUPS {
        return None;
    }
    let sets = pattern.sets.iter();
    let sets = sets
        .map(|set| std::array::from_fn(|unit| (0..).nth(unit).is_some_and(|it| set.contains(it))));
    let mut writer = Writer {
        sets: sets.collect(),
        is_multiline: flags.contains('m'),
        ignores_case: flags.contains('i'),
        groups: pattern.groups,
        next_id: 0,
        result: String::new(),
        tables: Vec::new(),
    };
    let names = pattern.names.iter();
    let names: Vec<(&str, usize)> = names.map(|(name, group)| (&**name, *group)).collect();
    Some(Matcher {
        item: writer.function(name, &pattern.node)?,
        value: format!("js::Matcher::new({name}, {}, &{names:?})", pattern.groups),
    })
}

/// The slots of the groups in a part of a pattern, in order.
fn slots(node: &Node) -> Vec<usize> {
    let mut slots = match node {
        Node::Sequence(nodes) | Node::Either(nodes) => nodes.iter().flat_map(slots).collect(),
        Node::Group(group, node) => {
            let mut slots = slots(node);
            slots.extend([2 * group - 2, 2 * group - 1]);
            slots
        }
        Node::Repeat { slots, .. } => slots.clone().collect(),
        Node::Look(is_negated, node) if !is_negated => slots(node),
        _ => Vec::new(),
    };
    slots.sort_unstable();
    slots
}

/// The fewest units that a match has.
fn shortest(node: &Node) -> usize {
    match node {
        Node::Set(_) => 1,
        Node::Sequence(nodes) => nodes.iter().map(shortest).fold(0, usize::saturating_add),
        Node::Either(nodes) => nodes.iter().map(shortest).min().unwrap_or(0),
        Node::Group(_, node) => shortest(node),
        Node::Repeat { node, least, .. } => shortest(node).saturating_mul(*least),
        Node::Start | Node::End | Node::Edge(_) | Node::Again(_) | Node::Look(..) => 0,
    }
}

/// Whether a match can only start where the text or a line does.
fn is_at_start(node: &Node) -> bool {
    match node {
        Node::Start => true,
        Node::Sequence(nodes) => nodes.first().is_some_and(is_at_start),
        Node::Either(nodes) => nodes.iter().all(is_at_start),
        Node::Group(_, node) => is_at_start(node),
        _ => false,
    }
}

fn has_again(node: &Node) -> bool {
    match node {
        Node::Again(_) => true,
        Node::Sequence(nodes) | Node::Either(nodes) => nodes.iter().any(has_again),
        Node::Group(_, node) | Node::Repeat { node, .. } | Node::Look(_, node) => has_again(node),
        Node::Set(_) | Node::Start | Node::End | Node::Edge(_) => false,
    }
}

/// The set of a loop without an end that a match starts with. Where that didn't lead to a match,
/// starting later in the same run of its units doesn't either.
fn run(node: &Node) -> Option<SetId> {
    match node {
        Node::Sequence(nodes) => run(nodes.first()?),
        Node::Group(_, node) => run(node),
        Node::Repeat {
            node, least, most, ..
        } if *least <= 1 && *most == usize::MAX => match **node {
            Node::Set(set) => Some(set),
            _ => None,
        },
        _ => None,
    }
}

/// `[a, s0, s1]`, for the slots.
fn results(at: &str, slots: &[usize], prefix: &str) -> String {
    let slots = slots.iter().map(|slot| format!(", {prefix}{slot}"));
    format!("[{at}{}]", slots.collect::<String>())
}

impl Writer {
    fn id(&mut self) -> usize {
        self.next_id += 1;
        self.next_id
    }

    fn function(&mut self, name: &str, node: &Node) -> Option<String> {
        let slots: Vec<usize> = (0..2 * self.groups).collect();
        self.result = format!("[usize; {}]", 1 + slots.len());
        let accept = Rest {
            code: format!("return Some({});", results("at", &slots, "s")),
            follow: Follow::DONE,
        };
        let first = self.first(node, &accept.follow);
        let body = self.node(node, &accept)?.code;
        if body.len() > LONGEST {
            return None;
        }
        let unset: String = slots.iter().fold(String::new(), |mut out, slot| {
            let _ = write!(out, "let s{slot} = usize::MAX;");
            out
        });
        let search = if is_at_start(node) && !self.is_multiline {
            "if start > 0 { return None; } let found = attempt(start)?;".to_owned()
        } else {
            let next = first.next.filter(|_| shortest(node) > 0 && !first.is_done);
            let candidate = next.as_ref().map_or_else(String::new, |next| {
                if let Some(unit) = only(next) {
                    return format!("start = js::position_of(text, start, {})?;", byte(unit));
                }
                let is_in = self.is_in("*it", next);
                format!("start += text[start..].iter().position(|it| {is_in})?;")
            });
            let skip = match run(node).filter(|_| !has_again(node)) {
                Some(set) => {
                    let units = self.sets[set];
                    let is_in = self.is_in("**it", &units);
                    format!(
                        "start += text[start..].iter().take_while(|it| {is_in}).count().max(1);"
                    )
                }
                None => "start += 1;".to_owned(),
            };
            format!(
                "let mut start = start;
                let found = if is_sticky {{ attempt(start)? }} else {{ loop {{
                    {candidate}
                    if let Some(found) = attempt(start) {{ break found; }}
                    if start >= text.len() {{ return None; }}
                    {skip}
                }} }};"
            )
        };
        let save = match self.groups {
            0 => String::new(),
            _ => format!(
                "if let Some(slots) = slots.get_mut(..{}) {{ slots.copy_from_slice(&found[1..]); }}",
                slots.len()
            ),
        };
        let mut tables = String::new();
        for (index, table) in self.tables.iter().enumerate() {
            let _ = write!(
                tables,
                "static TABLE_{index}: [bool; 256] = js::unit_table(&{:?});",
                ranges(table)
            );
        }
        Some(format!(
            "fn {name}(text: &[u8], start: usize, is_sticky: bool, slots: &mut [usize]) -> \
             Option<(usize, usize)> {{
                {tables}
                let attempt = |at: usize| -> Option<{}> {{ {unset} {body} None }};
                {search}
                {save}
                Some((start, found[0]))
            }}\n",
            self.result
        ))
    }

    /// Code for whether `unit` is in a set.
    fn is_in(&mut self, unit: &str, units: &Units) -> String {
        const FEW: usize = 3;
        let inside = ranges(units);
        if inside.is_empty() {
            return "false".to_owned();
        }
        if inside == [(0, u8::MAX)] {
            return "true".to_owned();
        }
        let outside = ranges(&units.map(|has| !has));
        let (shown, is_negated) = if outside.len() < inside.len() {
            (outside, true)
        } else {
            (inside, false)
        };
        if shown.len() > FEW {
            let known = self.tables.iter().position(|it| it == units);
            let index = known.unwrap_or_else(|| {
                self.tables.push(*units);
                self.tables.len() - 1
            });
            return format!("TABLE_{index}[usize::from({unit})]");
        }
        let shown = shown.into_iter().map(|(from, to)| {
            if from == to {
                byte(from)
            } else {
                format!("{}..={}", byte(from), byte(to))
            }
        });
        let shown = shown.collect::<Vec<_>>().join(" | ");
        format!(
            "{}matches!({unit}, {shown})",
            if is_negated { "!" } else { "" }
        )
    }

    /// What has to come next for `node` and what follows it.
    fn first(&self, node: &Node, follow: &Follow) -> Follow {
        match node {
            Node::Set(set) => Follow {
                is_done: false,
                next: Some(self.sets[*set]),
            },
            Node::Sequence(nodes) => {
                let nodes = nodes.iter().rev();
                nodes.fold(follow.clone(), |follow, node| self.first(node, &follow))
            }
            Node::Either(nodes) => {
                let all = nodes.iter().map(|node| self.first(node, follow));
                all.reduce(|all, it| all.or(&it)).unwrap_or(Follow::UNKNOWN)
            }
            Node::Group(_, node) => self.first(node, follow),
            Node::Repeat { node, least, .. } => {
                let inside = self.first(node, &self.after_round(node, *least, follow));
                if *least == 0 {
                    inside.or(follow)
                } else {
                    inside
                }
            }
            Node::End if self.is_multiline => {
                let mut line_ends = [false; 256];
                (line_ends[0xa], line_ends[0xd]) = (true, true);
                Follow {
                    is_done: false,
                    next: Some(line_ends),
                }
            }
            Node::End => Follow {
                is_done: false,
                next: Some([false; 256]),
            },
            Node::Start | Node::Edge(_) | Node::Look(..) => follow.clone().unsure(),
            Node::Again(_) => Follow::UNKNOWN,
        }
    }

    /// What has to come after a round of a loop: another, or what follows the loop.
    fn after_round(&self, node: &Node, least: usize, follow: &Follow) -> Follow {
        // What `node` starts with, whatever comes after it.
        let again = self.first(node, follow).or(follow);
        if least > 1 { again.unsure() } else { again }
    }

    /// The first units of `node`, if it can't be empty.
    fn starts(&self, node: &Node) -> Option<Units> {
        let is_empty = node.can_be_empty();
        self.first(node, &Follow::UNKNOWN)
            .next
            .filter(|_| !is_empty)
    }

    /// Whether only the first way through `node` can lead to a match.
    fn has_one_way(&self, node: &Node, follow: &Follow) -> bool {
        if follow.is_done {
            return true;
        }
        match node {
            Node::Sequence(nodes) => {
                let mut follow = follow.clone();
                nodes.iter().rev().all(|node| {
                    let has_one = self.has_one_way(node, &follow);
                    follow = self.first(node, &follow);
                    has_one
                })
            }
            Node::Either(nodes) => {
                nodes.iter().all(|node| self.has_one_way(node, follow)) && self.exclude(nodes)
            }
            Node::Group(_, node) => self.has_one_way(node, follow),
            Node::Repeat {
                node, least, most, ..
            } => {
                let is_final = least == most || follow.excludes(self.starts(node).as_ref());
                is_final && self.has_one_round(node, *least, follow)
            }
            Node::Set(_)
            | Node::Start
            | Node::End
            | Node::Edge(_)
            | Node::Again(_)
            | Node::Look(..) => true,
        }
    }

    /// Whether only the first way through each round of a loop can lead to a match.
    fn has_one_round(&self, node: &Node, least: usize, follow: &Follow) -> bool {
        !node.can_be_empty() && self.has_one_way(node, &self.after_round(node, least, follow))
    }

    /// Whether no text starts with matches of two of the nodes.
    fn exclude(&self, nodes: &[Node]) -> bool {
        let starts: Vec<Vec<Units>> = nodes.iter().map(|node| self.prefix(node)).collect();
        starts.iter().enumerate().all(|(index, one)| {
            let mut others = starts[index + 1..].iter();
            others.all(|other| {
                let mut pairs = one.iter().zip(other);
                pairs.any(|(one, other)| are_apart(one, other))
            })
        })
    }

    /// The sets that the first units of `node` have to be in.
    fn prefix(&self, node: &Node) -> Vec<Units> {
        let mut prefix = Vec::new();
        self.add_prefix(node, &mut prefix);
        prefix
    }

    /// Adds those of `node`, and returns whether what follows it comes right after them.
    fn add_prefix(&self, node: &Node, prefix: &mut Vec<Units>) -> bool {
        match node {
            Node::Set(set) => {
                prefix.push(self.sets[*set]);
                true
            }
            Node::Sequence(nodes) => nodes.iter().all(|node| self.add_prefix(node, prefix)),
            Node::Group(_, node) => self.add_prefix(node, prefix),
            Node::Start | Node::Edge(_) | Node::Look(..) => true,
            _ => {
                prefix.extend(self.starts(node));
                false
            }
        }
    }

    /// A closure with the rest of a pattern, and code that calls it.
    fn share(&mut self, rest: &Rest, slots: &[usize]) -> (String, String) {
        if rest.code.len() <= SHORT {
            return (String::new(), rest.code.clone());
        }
        let id = self.id();
        let mut parameters = String::new();
        let mut arguments = String::new();
        for slot in slots {
            let _ = write!(parameters, ", s{slot}: usize");
            let _ = write!(arguments, ", s{slot}");
        }
        let closure = format!(
            "let rest_{id} = |at: usize{parameters}| -> Option<{}> {{ {} None }};",
            self.result, rest.code
        );
        let call =
            format!("if let Some(found) = rest_{id}(at{arguments}) {{ return Some(found); }}");
        (closure, call)
    }

    /// Code for `node` alone, which only goes the first way: the end and the slots, if it matches.
    fn alone(&mut self, node: &Node, follow: Follow) -> Option<String> {
        let slots = slots(node);
        let result = format!("[usize; {}]", 1 + slots.len());
        let outer = std::mem::replace(&mut self.result, result);
        let rest = Rest {
            code: format!("return Some({});", results("at", &slots, "s")),
            follow,
        };
        let body = self.node(node, &rest);
        let result = std::mem::replace(&mut self.result, outer);
        let body = body?.code;
        Some(format!("(|| -> Option<{result}> {{ {body} None }})()"))
    }

    /// Code for `node` and then `rest`. It gets to its end if they don't match.
    fn node(&mut self, node: &Node, rest: &Rest) -> Option<Rest> {
        if rest.code.len() > LONGEST {
            return None;
        }
        let code = match node {
            Node::Set(set) => {
                let units = self.sets[*set];
                let is_in = self.is_in("unit", &units);
                format!(
                    "if let Some(&unit) = text.get(at) && {is_in} {{ let at = at + 1; {} }}",
                    rest.code
                )
            }
            Node::Sequence(nodes) => return self.sequence(nodes, rest),
            Node::Either(nodes) => self.either(node, nodes, rest)?,
            Node::Group(group, node) => {
                let (from, to) = (2 * group - 2, 2 * group - 1);
                let id = self.id();
                let inside = Rest {
                    code: format!("let (s{from}, s{to}) = (from_{id}, at); {}", rest.code),
                    follow: rest.follow.clone(),
                };
                let inside = self.node(node, &inside)?;
                format!("let from_{id} = at; {}", inside.code)
            }
            Node::Repeat {
                node: inside,
                least,
                most,
                is_greedy,
                slots,
            } => {
                let slots: Vec<usize> = slots.clone().collect();
                if let Node::Set(set) = **inside {
                    self.repeated_set(set, *least, *most, *is_greedy, rest)
                } else {
                    self.repeated(inside, *least, *most, *is_greedy, &slots, rest)?
                }
            }
            Node::Start if self.is_multiline => format!(
                "if at == 0 || matches!(text[at - 1], b'\\n' | b'\\r') {{ {} }}",
                rest.code
            ),
            Node::Start => format!("if at == 0 {{ {} }}", rest.code),
            Node::End if self.is_multiline => format!(
                "if matches!(text.get(at), None | Some(b'\\n' | b'\\r')) {{ {} }}",
                rest.code
            ),
            Node::End => format!("if at == text.len() {{ {} }}", rest.code),
            Node::Edge(is_edge) => {
                let not = if *is_edge { "" } else { "!" };
                format!("if {not}js::is_at_edge(text, at) {{ {} }}", rest.code)
            }
            Node::Again(_) if self.ignores_case => return None,
            Node::Again(group) => {
                let (from, to) = (2 * group - 2, 2 * group - 1);
                format!(
                    "let again = if s{to} == usize::MAX {{ 0..0 }} else {{ s{from}..s{to} }};
                    if text[at..].starts_with(&text[again.clone()]) {{
                        let at = at + again.len(); {}
                    }}",
                    rest.code
                )
            }
            Node::Look(is_negated, node) => {
                let found = self.alone(node, Follow::DONE)?;
                if *is_negated {
                    format!("if {found}.is_none() {{ {} }}", rest.code)
                } else {
                    let slots = results("_", &slots(node), "s");
                    format!("if let Some({slots}) = {found} {{ {} }}", rest.code)
                }
            }
        };
        Some(Rest {
            code,
            follow: self.first(node, &rest.follow),
        })
    }

    fn sequence(&mut self, nodes: &[Node], rest: &Rest) -> Option<Rest> {
        let mut rest = rest.clone();
        let mut left = nodes;
        while let Some((last, before)) = left.split_last() {
            // Units that follow each other are compared together.
            let unit = |node: &Node| match node {
                Node::Set(set) => only(&self.sets[*set]),
                _ => None,
            };
            let mut text: Vec<u8> = left.iter().rev().map_while(unit).collect();
            if text.len() < 2 {
                rest = self.node(last, &rest)?;
                left = before;
                continue;
            }
            text.reverse();
            left = &left[..left.len() - text.len()];
            let mut next = [false; 256];
            next[usize::from(text[0])] = true;
            let length = text.len();
            let text: String = text
                .iter()
                .map(|unit| unit.escape_ascii().to_string())
                .collect();
            rest = Rest {
                code: format!(
                    "if text[at..].starts_with(b\"{text}\") {{ let at = at + {length}; {} }}",
                    rest.code
                ),
                follow: Follow {
                    is_done: false,
                    next: Some(next),
                },
            };
        }
        Some(rest)
    }

    fn either(&mut self, node: &Node, nodes: &[Node], rest: &Rest) -> Option<String> {
        if rest.code.len() > SHORT && self.has_one_way(node, &rest.follow) {
            return self.one_way(node, rest);
        }
        let (closure, call) = self.share(rest, &slots(node));
        let shared = Rest {
            code: call,
            follow: rest.follow.clone(),
        };
        let mut code = closure;
        for node in nodes {
            // The names that a way declares are its own.
            let way = self.node(node, &shared)?.code;
            let _ = write!(code, "{{ {way} }}");
        }
        Some(code)
    }

    /// Code for the alternatives `node`, of which the first that matches is the only one to try.
    fn one_way(&mut self, node: &Node, rest: &Rest) -> Option<String> {
        let Node::Either(nodes) = node else {
            return None;
        };
        // What follows is short in there.
        let slots = slots(node);
        let result = format!("[usize; {}]", 1 + slots.len());
        let outer = std::mem::replace(&mut self.result, result);
        let inside = Rest {
            code: format!("return Some({});", results("at", &slots, "s")),
            follow: rest.follow.clone(),
        };
        let mut body = String::new();
        for node in nodes {
            let way = self.node(node, &inside);
            let Some(way) = way else {
                self.result = outer;
                return None;
            };
            let _ = write!(body, "{{ {} }}", way.code);
        }
        let result = std::mem::replace(&mut self.result, outer);
        Some(format!(
            "if let Some({}) = (|| -> Option<{result}> {{ {body} None }})() {{ {} }}",
            results("at", &slots, "s"),
            rest.code
        ))
    }

    fn repeated_set(
        &mut self,
        set: SetId,
        least: usize,
        most: usize,
        is_greedy: bool,
        rest: &Rest,
    ) -> String {
        let units = self.sets[set];
        let is_final = rest.follow.excludes(Some(&units));
        // One that takes as few as it can takes as many where only that can match.
        let is_greedy = is_greedy || is_final;
        let most = if rest.follow.is_done && !is_greedy {
            least
        } else {
            most
        };
        let is_final = is_final || rest.follow.is_done;
        let id = self.id();
        if least == most {
            let is_in = self.is_in("*it", &units);
            return format!(
                "if let Some(units) = text.get(at..at + {least}) && units.iter().all(|it| {is_in}) {{
                    let at = at + {least}; {}
                }}",
                rest.code
            );
        }
        let is_in = self.is_in("text[end]", &units);
        let rest = &rest.code;
        let limit = if most == usize::MAX {
            "text.len()".to_owned()
        } else {
            format!("text.len().min(at + {most})")
        };
        if !is_greedy {
            let start = if least == 0 {
                String::new()
            } else {
                let is_in = self.is_in("*it", &units);
                format!(
                    "if let Some(units) = text.get(at..at + {least}) && units.iter().all(|it| {is_in})"
                )
            };
            return format!(
                "{start} {{
                    let limit = {limit};
                    let mut end = at + {least};
                    loop {{
                        {{ let at = end; {rest} }}
                        if end >= limit || !{is_in} {{ break; }}
                        end += 1;
                    }}
                }}"
            );
        }
        let count = if ranges(&units) == [(0, u8::MAX)] {
            format!("let end = {limit};")
        } else {
            format!(
                "let limit = {limit}; let mut end = at; while end < limit && {is_in} {{ end += 1; }}"
            )
        };
        let is_enough = match least {
            0 => String::new(),
            1 => "if end > at".to_owned(),
            _ => format!("if end - at >= {least}"),
        };
        if is_final {
            return format!("{count} {is_enough} {{ let at = end; {rest} }}");
        }
        format!(
            "{count} {is_enough} {{
                let least_{id} = at + {least};
                let mut end_{id} = end;
                loop {{
                    {{ let at = end_{id}; {rest} }}
                    if end_{id} == least_{id} {{ break; }}
                    end_{id} -= 1;
                }}
            }}"
        )
    }

    fn repeated(
        &mut self,
        node: &Node,
        least: usize,
        most: usize,
        is_greedy: bool,
        slots: &[usize],
        rest: &Rest,
    ) -> Option<String> {
        if most == 0 {
            return Some(rest.code.clone());
        }
        let follow = &rest.follow;
        let is_final = follow.excludes(self.starts(node).as_ref());
        let is_greedy = is_greedy || is_final;
        let most = if follow.is_done && !is_greedy && least > 0 {
            least
        } else {
            most
        };
        let is_one_way = least == most || is_greedy && (is_final || follow.is_done);
        if is_one_way && self.has_one_round(node, least, follow) {
            return self.rounds(node, least, most, slots, rest);
        }
        if most > MOST_ROUNDS {
            return None;
        }
        // Each round is inside the one before.
        let clear: String =
            slots
                .iter()
                .filter(|_| most > 1)
                .fold(String::new(), |mut out, slot| {
                    let _ = write!(out, "let s{slot} = usize::MAX;");
                    out
                });
        let (closure, call) = self.share(rest, slots);
        let after = Rest {
            code: call,
            follow: follow.clone(),
        };
        let mut all = after.clone();
        let between = self.after_round(node, 0, follow).unsure();
        for _ in least..most {
            let id = self.id();
            // A round that is optional has to match something.
            let mut inside = Rest {
                code: all.code,
                follow: between.clone(),
            };
            if node.can_be_empty() {
                inside.code = format!("if at != round_{id} {{ {} }}", inside.code);
            }
            let round = self.node(node, &inside)?.code;
            let round = format!("{{ let round_{id} = at; {clear} {round} }}");
            all.code = if is_greedy {
                format!("{round} {{ {} }}", after.code)
            } else {
                format!("{{ {} }} {round}", after.code)
            };
            all.follow = between.clone();
        }
        for _ in 0..least {
            let round = self.node(node, &all)?;
            all = Rest {
                code: format!("{clear} {}", round.code),
                follow: between.clone(),
            };
        }
        Some(format!("{closure} {}", all.code))
    }

    /// Code for a loop of which only the first way through each round, and as many rounds as there
    /// are, can lead to a match.
    fn rounds(
        &mut self,
        node: &Node,
        least: usize,
        most: usize,
        slots: &[usize],
        rest: &Rest,
    ) -> Option<String> {
        let id = self.id();
        let after = self.after_round(node, least, &rest.follow);
        let round = self.alone(node, after)?;
        let mut declared = String::new();
        let mut cleared = String::new();
        let mut kept = String::new();
        let mut last = String::new();
        for slot in slots {
            let _ = write!(declared, "let mut last_{id}_{slot} = s{slot};");
            let _ = write!(kept, "last_{id}_{slot} = s{slot};");
            let _ = write!(last, "let s{slot} = last_{id}_{slot};");
            if most > 1 {
                let _ = write!(cleared, "let s{slot} = usize::MAX;");
            }
        }
        let mut inside = self::slots(node);
        inside.dedup();
        let found = results("at", &inside, "s");
        let is_counted = most != usize::MAX || least > 0;
        let (counter, count) = if is_counted {
            (
                format!("let mut rounds_{id} = 0;"),
                format!("rounds_{id} += 1;"),
            )
        } else {
            (String::new(), String::new())
        };
        let head = if most == usize::MAX {
            "loop".to_owned()
        } else {
            format!("while rounds_{id} < {most}")
        };
        let is_enough = match least {
            0 => String::new(),
            _ => format!("if rounds_{id} >= {least}"),
        };
        Some(format!(
            "let mut end_{id} = at; {declared} {counter}
            {head} {{
                let at = end_{id};
                {cleared}
                let Some({found}) = {round} else {{ break; }};
                end_{id} = at; {kept} {count}
            }}
            {is_enough} {{ let at = end_{id}; {last} {} }}",
            rest.code
        ))
    }
}

/// The ranges of a set.
fn ranges(units: &Units) -> Vec<(u8, u8)> {
    let mut ranges: Vec<(u8, u8)> = Vec::new();
    for unit in (0..=u8::MAX).filter(|unit| units[usize::from(*unit)]) {
        match ranges.last_mut() {
            Some((_, to)) if *to + 1 == unit => *to = unit,
            _ => ranges.push((unit, unit)),
        }
    }
    ranges
}

/// A byte as code.
fn byte(unit: u8) -> String {
    if unit.is_ascii() {
        format!("b'{}'", unit.escape_ascii())
    } else {
        unit.to_string()
    }
}

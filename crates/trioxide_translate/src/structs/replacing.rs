//! Functions that `text.replace(/pattern/, (match, group) => …)` calls for each match. They become
//! closures that get the parts of the match as Strings, without function objects or lists of
//! arguments.

use oxc_ast::ast::{CallExpression, Expression, RegExpFlags, RegExpLiteral};
use oxc_ast_visit::Visit as _;

use super::{Callback, Direct, ListMethod, Slot, Ty, Walker};
use crate::analysis::Type;

/// The groups of a regular expression, and for each of them whether every match has it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Groups {
    always: Vec<bool>,
}

/// A group in the text of a pattern that hasn't ended.
#[derive(Default)]
struct Open {
    /// The number of its first group, which can be itself, and of the first one in it.
    own: usize,
    first: usize,
    has_alternatives: bool,
    is_look: bool,
}

impl Groups {
    pub fn of(pattern: &RegExpLiteral<'_>) -> Self {
        let has_nested_classes = pattern.regex.flags.contains(RegExpFlags::V);
        Self::in_text(&pattern.regex.pattern.text, has_nested_classes)
    }

    /// Those of a valid pattern. With the flag `v`, classes can be in others.
    fn in_text(source: &str, has_nested_classes: bool) -> Self {
        let text = source.as_bytes();
        let mut always = Vec::new();
        let mut around = vec![Open::default()];
        let mut classes = 0_usize;
        let mut index = 0;
        while let Some(unit) = text.get(index) {
            index += 1;
            let after = text.get(index..).unwrap_or_default();
            match unit {
                b'\\' => index += 1,
                b'[' if classes == 0 || has_nested_classes => classes += 1,
                b']' => classes = classes.saturating_sub(1),
                _ if classes > 0 => {}
                b'(' => {
                    let is_look = [&b"?="[..], b"?!", b"?<=", b"?<!"]
                        .iter()
                        .any(|start| after.starts_with(start));
                    let is_group = !after.starts_with(b"?") || after.starts_with(b"?<") && !is_look;
                    let own = always.len();
                    always.extend(is_group.then_some(true));
                    around.push(Open {
                        own,
                        first: always.len(),
                        has_alternatives: false,
                        is_look,
                    });
                }
                b'|' => {
                    if let Some(open) = around.last_mut() {
                        open.has_alternatives = true;
                    }
                }
                b')' => {
                    let Some(open) = around.pop() else {
                        continue;
                    };
                    let can_be_left_out = matches!(after.first(), Some(b'?' | b'*'))
                        || after.starts_with(b"{0")
                        || open.is_look;
                    if can_be_left_out {
                        always[open.own..].fill(false);
                    } else if open.has_alternatives {
                        always[open.first..].fill(false);
                    }
                }
                _ => {}
            }
        }
        if around.first().is_some_and(|it| it.has_alternatives) {
            always.fill(false);
        }
        Self { always }
    }

    /// How many arguments a function that replaces matches gets at most: the match, the groups,
    /// where the match starts and the whole text. If groups have names, there is another.
    pub fn arguments(&self) -> usize {
        self.always.len() + 3
    }

    /// The type of one of those.
    pub fn argument(&self, index: usize) -> Type {
        let after = index.checked_sub(1 + self.always.len());
        match (
            index.checked_sub(1).and_then(|it| self.always.get(it)),
            after,
        ) {
            (Some(false), _) => Type::OptionalString,
            (None, Some(0)) => Type::Number,
            (None, Some(2..)) => Type::Any,
            _ => Type::String,
        }
    }
}

/// The function written in a call `text.replace(/pattern/, …)`, and the groups of the pattern.
pub fn replacement<'e, 'a>(
    it: &'e CallExpression<'a>,
) -> Option<(Callback<'e, 'a>, &'e RegExpLiteral<'a>)> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let [pattern, function] = &it.arguments[..] else {
        return None;
    };
    let Expression::RegExpLiteral(pattern) = pattern.as_expression()? else {
        return None;
    };
    let flags = pattern.regex.flags;
    let is_known = match member.property.name.as_str() {
        "replace" => true,
        "replaceAll" => flags.contains(RegExpFlags::G),
        _ => false,
    };
    let callback = Callback {
        method: ListMethod::Replace,
        function: function.as_expression()?,
        initial: None,
    };
    let is_plain = is_known
        && callback.is_written()
        && !flags.contains(RegExpFlags::Y)
        && !it.optional
        && !member.optional
        && !matches!(member.object, Expression::Super(_));
    is_plain.then_some((callback, pattern))
}

impl<'a> Walker<'_, '_, 'a> {
    /// Goes through such a call if its function can be a closure. Returns whether it can.
    pub(super) fn walk_replacement(&mut self, it: &CallExpression<'a>) -> bool {
        let changes = self.context.changes;
        let Some((callback, pattern)) =
            replacement(it).filter(|_| !changes.patterns && !changes.strings)
        else {
            return false;
        };
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return false;
        };
        let function = (self.module, callback.function.node_id());
        let text = self.ty(&member.object);
        let is_text = text.is_string() || text == Ty::default();
        if !is_text || !self.direct(function).is_some_and(Direct::is_callback) {
            return false;
        }
        self.visit_expression(&member.object);
        let groups = Groups::of(pattern);
        let given: Vec<Ty> = (0..groups.arguments())
            .map(|index| match groups.argument(index) {
                Type::Number => Ty::NUMBER,
                Type::OptionalString => Ty::STRING.join(Ty::UNDEFINED),
                _ => Ty::STRING,
            })
            .collect();
        self.give(function.1, &given);
        self.enter_callback(callback.function, callback.method);
        if self.is_checking {
            // An object is converted to a String.
            let value = self.slot(Slot::Result(function));
            self.hand_out(value);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::Groups;

    fn always(source: &str) -> Vec<bool> {
        Groups::in_text(source, false).always
    }

    #[test]
    fn finds_the_groups_that_every_match_has() {
        assert_eq!(always("(a)(?:b(c))(?<name>d)+"), [true; 3]);
        assert_eq!(always("(a|(b))(c)?(?:(d))*"), [true, false, false, false]);
        assert_eq!(always("(a)|(b)"), [false; 2]);
        assert_eq!(always("(?=(a))(?<!b)(c){0,2}"), [false; 2]);
        assert_eq!(always(r"\(([(|)[]\]])[^](a)"), [true; 2]);
    }
}

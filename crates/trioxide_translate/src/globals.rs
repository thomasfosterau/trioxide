//! Calls of global functions, and of `test` of regular expressions, that Rust code makes directly.

use oxc_ast::{
    AstKind,
    ast::{CallExpression, Expression, IdentifierReference, RegExpFlags, RegExpLiteral},
};
use oxc_semantic::Scoping;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::analysis::{Analysis, Assigned, Collector, Type};

/// A global function that can't be another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalFunction {
    Number,
    String,
    ParseFloat,
    ParseInt,
    IsNan,
    IsFinite,
    IsInteger,
}

impl GlobalFunction {
    /// What it returns, whatever it is given.
    pub fn returns(self) -> Type {
        match self {
            Self::Number | Self::ParseFloat | Self::ParseInt => Type::Number,
            Self::String => Type::String,
            Self::IsNan | Self::IsFinite | Self::IsInteger => Type::Boolean,
        }
    }
}

/// A regular expression that `test` of a String doesn't change.
#[derive(Debug, Clone)]
pub struct Pattern {
    pub source: String,
    pub flags: String,
}

impl Pattern {
    fn of(it: &RegExpLiteral<'_>) -> Option<Self> {
        let is_stateless = !it.regex.flags.intersects(RegExpFlags::G | RegExpFlags::Y);
        is_stateless.then(|| Self::new(it))
    }

    /// One that `split` uses, which doesn't change with `g` either.
    pub fn splitting(it: &RegExpLiteral<'_>) -> Option<Self> {
        let is_sticky = it.regex.flags.contains(RegExpFlags::Y);
        (!is_sticky).then(|| Self::new(it))
    }

    fn new(it: &RegExpLiteral<'_>) -> Self {
        Self {
            source: it.regex.pattern.text.to_string(),
            flags: it.regex.flags.to_string(),
        }
    }
}

/// The constants that hold a regular expression, of which the module only calls `test`.
pub fn patterns(
    collector: &Collector<'_, '_>,
    is_constant: impl Fn(SymbolId) -> bool,
) -> FxHashMap<SymbolId, Pattern> {
    let mut patterns = FxHashMap::default();
    for (symbol, assigned) in &collector.assigned {
        if let [Assigned::Declarator(node)] = &assigned[..]
            && let AstKind::VariableDeclarator(it) = collector.nodes.kind(*node)
            && let Some(Expression::RegExpLiteral(literal)) = &it.init
            && !collector.scoping.symbol_is_mutated(*symbol)
            && is_constant(*symbol)
            && let Some(pattern) = Pattern::of(literal)
        {
            patterns.insert(*symbol, pattern);
        }
    }
    // What gets hold of the object could change it.
    let others: FxHashSet<SymbolId> = patterns
        .keys()
        .copied()
        .filter(|symbol| {
            let mut uses = collector.scoping.get_resolved_references(*symbol);
            !uses.all(|it| {
                let mut around = collector.nodes.ancestor_kinds(it.node_id());
                matches!(around.next(), Some(AstKind::StaticMemberExpression(member))
                    if member.property.name == "test" && !member.optional)
                    && matches!(around.next(), Some(AstKind::CallExpression(call))
                    if matches!(&call.callee, Expression::StaticMemberExpression(member)
                        if matches!(&member.object, Expression::Identifier(id)
                            if id.reference_id.get().is_some_and(|id| {
                                collector.scoping.get_reference(id).symbol_id() == Some(*symbol)
                            }))))
            })
        })
        .collect();
    patterns.retain(|symbol, _| !others.contains(symbol));
    patterns
}

fn is_unresolved(scoping: &Scoping, id: &IdentifierReference<'_>) -> bool {
    let reference = id.reference_id.get();
    reference.is_some_and(|it| scoping.get_reference(it).symbol_id().is_none())
}

impl Analysis {
    /// The function that a call calls, if it is a global one, which gets one argument. Only
    /// `parseInt` can have a second.
    pub fn global_call(
        &self,
        scoping: &Scoping,
        it: &CallExpression<'_>,
    ) -> Option<GlobalFunction> {
        if self.changes.globals
            || it.optional
            || !it.arguments.iter().all(|it| it.as_expression().is_some())
        {
            return None;
        }
        let function = match &it.callee {
            Expression::Identifier(id) if is_unresolved(scoping, id) => match id.name.as_str() {
                "Number" => GlobalFunction::Number,
                "String" => GlobalFunction::String,
                "parseFloat" => GlobalFunction::ParseFloat,
                "parseInt" => GlobalFunction::ParseInt,
                "isNaN" => GlobalFunction::IsNan,
                "isFinite" => GlobalFunction::IsFinite,
                _ => return None,
            },
            Expression::StaticMemberExpression(member) if !member.optional => {
                let Expression::Identifier(id) = &member.object else {
                    return None;
                };
                if id.name != "Number" || !is_unresolved(scoping, id) {
                    return None;
                }
                match member.property.name.as_str() {
                    "parseFloat" => GlobalFunction::ParseFloat,
                    "parseInt" => GlobalFunction::ParseInt,
                    "isNaN" => GlobalFunction::IsNan,
                    "isFinite" => GlobalFunction::IsFinite,
                    "isInteger" => GlobalFunction::IsInteger,
                    _ => return None,
                }
            }
            _ => return None,
        };
        let most = if function == GlobalFunction::ParseInt {
            2
        } else {
            1
        };
        (1..=most).contains(&it.arguments.len()).then_some(function)
    }

    /// The Number whose `toFixed` a call calls, and how many digits that is given.
    pub fn to_fixed<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<(&'e Expression<'a>, &'e Expression<'a>)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        if self.changes.globals
            || it.optional
            || member.optional
            || member.property.name != "toFixed"
            || it.arguments.len() != 1
        {
            return None;
        }
        let digits = it.arguments.first()?.as_expression()?;
        let is_number = |it| self.type_of(scoping, it) == Type::Number;
        (is_number(&member.object) && is_number(digits)).then_some((&member.object, digits))
    }

    /// The regular expression whose `test` a call calls, and what that is given.
    pub fn pattern_test<'e, 'a>(
        &self,
        scoping: &Scoping,
        it: &'e CallExpression<'a>,
    ) -> Option<(Pattern, &'e Expression<'a>)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        if self.changes.patterns
            || it.optional
            || member.optional
            || member.property.name != "test"
            || it.arguments.len() != 1
        {
            return None;
        }
        let pattern = match &member.object {
            Expression::RegExpLiteral(it) => Pattern::of(it)?,
            Expression::Identifier(id) => {
                let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
                self.patterns.get(&symbol)?.clone()
            }
            _ => return None,
        };
        Some((pattern, it.arguments.first()?.as_expression()?))
    }
}

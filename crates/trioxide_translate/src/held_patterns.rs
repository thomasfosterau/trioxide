//! Constants that hold a regular expression of which the program only uses methods and `lastIndex`.
//! Nothing sees its object then, so that it needs none.

use oxc_ast::{
    AstKind,
    ast::{
        AssignmentTarget, BindingPattern, CallExpression, Expression, RegExpFlags, RegExpLiteral,
        Statement, VariableDeclarator,
    },
};
use oxc_semantic::{AstNodes, Scoping};
use oxc_span::GetSpan as _;
use oxc_syntax::{
    node::NodeId, operator::AssignmentOperator, reference::ReferenceId, symbol::SymbolId,
};
use rustc_hash::FxHashMap;

use crate::{
    analysis::{Analysis, Assigned, Collector, Type},
    globals::Pattern,
    module::{ExportEntry, Module},
    regexps,
};

/// What such a constant holds.
#[derive(Debug, Clone)]
pub enum HeldPattern {
    /// What a literal at the top level of the module makes, once.
    Literal(Pattern),
    /// What one of several others holds. Only the function that has the constant uses it.
    Other,
}

/// The constants of a module that hold such expressions.
pub fn find(
    collector: &Collector<'_, '_>,
    is_constant: impl Fn(SymbolId) -> bool,
    is_number: impl Fn(&Expression<'_>) -> bool,
) -> FxHashMap<SymbolId, HeldPattern> {
    let mut held = FxHashMap::default();
    for (symbol, assigned) in &collector.assigned {
        if let [Assigned::Declarator(node)] = &assigned[..]
            && let AstKind::VariableDeclarator(it) = collector.nodes.kind(*node)
            && matches!(it.id, BindingPattern::BindingIdentifier(_))
            && let Some(init) = &it.init
            && !collector.scoping.symbol_is_mutated(*symbol)
            && is_constant(*symbol)
            && let Some(pattern) = started(collector, it, init, *symbol)
        {
            held.insert(*symbol, pattern);
        }
    }
    let uses = Uses {
        nodes: collector.nodes,
        scoping: collector.scoping,
    };
    // What isn't one takes others along: those it holds, and those that hold it.
    loop {
        let others: Vec<SymbolId> = held
            .iter()
            .filter(|(symbol, pattern)| {
                let is_known = match pattern {
                    HeldPattern::Literal(_) => true,
                    HeldPattern::Other => uses.sources(**symbol).is_some_and(|sources| {
                        sources.iter().all(|source| held.contains_key(source))
                    }),
                };
                !is_known
                    || !collector
                        .scoping
                        .get_resolved_references(**symbol)
                        .all(|it| uses.is_plain(it.node_id(), &held, &is_number))
            })
            .map(|(symbol, _)| *symbol)
            .collect();
        if others.is_empty() {
            return held;
        }
        for other in others {
            held.remove(&other);
        }
    }
}

/// What a constant may hold, going by its declaration.
fn started(
    collector: &Collector<'_, '_>,
    declarator: &VariableDeclarator<'_>,
    init: &Expression<'_>,
    symbol: SymbolId,
) -> Option<HeldPattern> {
    let nodes = collector.nodes;
    let declaration = nodes.parent_id(declarator.node_id.get());
    if !matches!(nodes.kind(declaration), AstKind::VariableDeclaration(it) if !it.kind.is_var()) {
        return None;
    }
    match init.without_parentheses() {
        Expression::RegExpLiteral(it) => {
            let is_outside = matches!(nodes.parent_kind(declaration), AstKind::Program(_));
            let pattern = Pattern::new(it);
            // One without a matcher could turn out not to be supported when it is made.
            let is_supported =
                || regexps::matcher("matches", &pattern.source, &pattern.flags).is_some();
            (is_outside && is_supported()).then_some(HeldPattern::Literal(pattern))
        }
        Expression::Identifier(_) | Expression::ConditionalExpression(_) => {
            let home = function_around(nodes, declarator.node_id.get());
            collector
                .scoping
                .get_resolved_references(symbol)
                .all(|it| function_around(nodes, it.node_id()) == home)
                .then_some(HeldPattern::Other)
        }
        _ => None,
    }
}

/// The function or class that a node is in.
fn function_around(nodes: &AstNodes<'_>, node: NodeId) -> Option<NodeId> {
    let mut around = nodes.ancestors(node);
    around
        .find(|it| {
            matches!(
                it.kind(),
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) | AstKind::Class(_)
            )
        })
        .map(oxc_semantic::AstNode::id)
}

/// The method of a regular expression that a call looks like, with what that gets.
pub fn method<'e, 'a>(
    it: &'e CallExpression<'a>,
) -> Option<(&'e Expression<'a>, &'e str, &'e Expression<'a>)> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let [text] = &it.arguments[..] else {
        return None;
    };
    let name = member.property.name.as_str();
    let is_plain = !it.optional && !member.optional && matches!(name, "test" | "exec");
    is_plain
        .then(|| Some((&member.object, name, text.as_expression()?)))
        .flatten()
}

struct Uses<'s, 'a> {
    nodes: &'s AstNodes<'a>,
    scoping: &'s Scoping,
}

impl Uses<'_, '_> {
    /// The variables one of which a constant starts with.
    fn sources(&self, symbol: SymbolId) -> Option<Vec<SymbolId>> {
        let AstKind::VariableDeclarator(it) =
            self.nodes.kind(self.scoping.symbol_declaration(symbol))
        else {
            return None;
        };
        let mut found = Vec::new();
        self.add_sources(it.init.as_ref()?, &mut found)
            .then_some(found)
    }

    fn add_sources(&self, it: &Expression<'_>, found: &mut Vec<SymbolId>) -> bool {
        match it.without_parentheses() {
            Expression::Identifier(id) => {
                let reference = id.reference_id.get();
                let symbol = reference.and_then(|it| self.scoping.get_reference(it).symbol_id());
                found.extend(symbol);
                symbol.is_some()
            }
            Expression::ConditionalExpression(it) => {
                self.add_sources(&it.consequent, found) && self.add_sources(&it.alternate, found)
            }
            _ => false,
        }
    }

    /// Whether a use of a constant needs no object.
    fn is_plain(
        &self,
        node: NodeId,
        held: &FxHashMap<SymbolId, HeldPattern>,
        is_number: impl Fn(&Expression<'_>) -> bool,
    ) -> bool {
        let span = self.nodes.kind(node).span();
        let parent = self.nodes.parent_id(node);
        match self.nodes.kind(parent) {
            AstKind::StaticMemberExpression(member) if !member.optional => {
                let around = self.nodes.parent_kind(parent);
                match member.property.name.as_str() {
                    "test" | "exec" => matches!(around, AstKind::CallExpression(it)
                        if it.callee.span() == member.span && method(it).is_some()),
                    "lastIndex" => match around {
                        AstKind::AssignmentExpression(it) if it.left.span() == member.span => {
                            it.operator == AssignmentOperator::Assign
                                && matches!(it.left, AssignmentTarget::StaticMemberExpression(_))
                                && is_number(&it.right)
                        }
                        around => is_read(around, member.span),
                    },
                    _ => false,
                }
            }
            AstKind::ParenthesizedExpression(_) => self.is_plain(parent, held, is_number),
            AstKind::ConditionalExpression(it) => {
                it.test.span() != span && self.is_plain(parent, held, is_number)
            }
            AstKind::VariableDeclarator(it) => {
                let BindingPattern::BindingIdentifier(id) = &it.id else {
                    return false;
                };
                let symbol = id.symbol_id.get();
                symbol.is_some_and(|it| matches!(held.get(&it), Some(HeldPattern::Other)))
            }
            _ => false,
        }
    }
}

/// Whether what is around a member only reads it. What isn't known here counts as a write.
fn is_read(around: AstKind<'_>, member: oxc_span::Span) -> bool {
    match around {
        AstKind::BinaryExpression(_)
        | AstKind::LogicalExpression(_)
        | AstKind::ConditionalExpression(_)
        | AstKind::ExpressionStatement(_)
        | AstKind::ReturnStatement(_)
        | AstKind::TemplateLiteral(_)
        | AstKind::ArrayExpression(_)
        | AstKind::IfStatement(_)
        | AstKind::SwitchStatement(_)
        | AstKind::SwitchCase(_)
        | AstKind::SequenceExpression(_)
        | AstKind::NewExpression(_)
        | AstKind::CallExpression(_)
        | AstKind::VariableDeclarator(_) => true,
        AstKind::ObjectProperty(it) => it.value.span() == member,
        AstKind::ComputedMemberExpression(it) => it.expression.span() == member,
        AstKind::AssignmentExpression(it) => it.right.span() == member,
        AstKind::UnaryExpression(it) => !it.operator.is_delete(),
        _ => false,
    }
}

/// Where a module passes a constant to a method of a String that can have the literal instead:
/// `text.replace(PATTERN, (match) => …)`. The compiler knows more to do with that.
pub fn passed<'m, 'a>(
    module: &'m Module<'a>,
    analysis: &Analysis,
) -> FxHashMap<ReferenceId, &'m RegExpLiteral<'a>> {
    let mut found = FxHashMap::default();
    if analysis.changes.patterns || analysis.changes.strings {
        return found;
    }
    let (nodes, scoping) = (&module.nodes, &module.scoping);
    for statement in &module.program.body {
        let Statement::VariableDeclaration(declaration) = statement else {
            continue;
        };
        for declarator in &declaration.declarations {
            let Some(Expression::RegExpLiteral(literal)) = &declarator.init else {
                continue;
            };
            let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                continue;
            };
            let Some(symbol) = id.symbol_id.get() else {
                continue;
            };
            let is_exported = module
                .exports
                .iter()
                .any(|(_, it)| matches!(it, ExportEntry::Local(it) if *it == symbol));
            let flags = literal.regex.flags;
            let is_constant = declaration.kind.is_lexical();
            let is_known = analysis
                .variables
                .get(&symbol)
                .is_some_and(|it| !it.is_checked);
            if !is_constant
                || !is_known
                || is_exported
                || scoping.symbol_is_mutated(symbol)
                || flags.contains(RegExpFlags::Y)
            {
                continue;
            }
            let uses: Vec<_> = scoping
                .get_resolved_reference_ids(symbol)
                .iter()
                .map(|it| {
                    let node = scoping.get_reference(*it).node_id();
                    (*it, use_of(nodes, scoping, analysis, node))
                })
                .collect();
            // With `g`, methods set `lastIndex` to 0, and only they may see that.
            let is_global = flags.contains(RegExpFlags::G);
            let are_plain = uses.iter().all(|(_, it)| match it {
                Use::Method { .. } => true,
                Use::Pattern => !is_global,
                Use::Other => false,
            });
            if are_plain {
                let known = uses
                    .iter()
                    .filter(|(_, it)| matches!(it, Use::Method { is_known: true }));
                found.extend(known.map(|(it, _)| (*it, &**literal)));
            }
        }
    }
    found
}

/// How a program uses a constant with a regular expression.
enum Use {
    /// A method of a String gets it. `is_known` is whether it does well with a literal, too.
    Method {
        is_known: bool,
    },
    /// It calls its `test` or `exec`.
    Pattern,
    Other,
}

fn use_of(nodes: &AstNodes<'_>, scoping: &Scoping, analysis: &Analysis, node: NodeId) -> Use {
    let span = nodes.kind(node).span();
    let parent = nodes.parent_id(node);
    match nodes.kind(parent) {
        AstKind::StaticMemberExpression(member) => {
            let is_called = matches!(nodes.parent_kind(parent), AstKind::CallExpression(it)
                if it.callee.span() == member.span && method(it).is_some());
            if is_called { Use::Pattern } else { Use::Other }
        }
        AstKind::CallExpression(call) => {
            let Expression::StaticMemberExpression(member) = &call.callee else {
                return Use::Other;
            };
            let is_plain = !call.optional
                && !member.optional
                && call.arguments.first().is_some_and(|it| it.span() == span)
                && analysis.type_of(scoping, &member.object) == Type::String;
            let count = call.arguments.len();
            let is_typed = || analysis.structs.types.contains_key(&call.node_id.get());
            match member.property.name.as_str() {
                "replace" if is_plain => Use::Method {
                    is_known: count == 2,
                },
                "split" | "match" if is_plain => Use::Method {
                    is_known: count == 1 && is_typed(),
                },
                "search" if is_plain => Use::Method { is_known: false },
                _ => Use::Other,
            }
        }
        _ => Use::Other,
    }
}

//! What the whole-program analysis proved about a module's values.
//!
//! The analysis has its own syntax tree of the same source, so its facts are found by what a
//! node is and where it is in the text. Nodes that the transforms made up, or that share their
//! place with another of their kind, have none.

use std::collections::hash_map::Entry;

use oxc_allocator::Allocator;
use oxc_ast::{AstKind, AstType};
use oxc_parser::Parser;
use oxc_semantic::{AstNodes, SemanticBuilder};
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_analysis::{AllocKind, Fact, Facts, Trust};
use trioxide_common::{NodeRef, SymbolRef};
use trioxide_types::Type as ValueType;

use crate::{
    SourceModule,
    analysis::{Elements, Type, optional},
    copies::is_copy,
    declared::Said,
    guesses::is_guess,
    integers::Range,
    structs::Primitive,
};

/// The values of a module that are proven to always be Numbers, Booleans or Strings.
#[derive(Debug, Default, Clone)]
pub struct Known {
    nodes: FxHashMap<NodeId, Type>,
    symbols: FxHashMap<SymbolId, Type>,
    /// The nodes that are integers in a range, and never `-0`.
    ranges: FxHashMap<NodeId, Range>,
    functions: FxHashMap<NodeId, NodeId>,
    objects: FxHashSet<NodeId>,
    /// The class of the module that each `new` makes an instance of.
    constructed: FxHashMap<NodeId, NodeId>,
}

impl Known {
    /// What `facts` prove about `module`, whose nodes after parsing and transforming are
    /// `nodes`. `facts` must come from an analysis of exactly this source.
    /// What the program's types say is only taken where nothing is proven.
    pub fn new(
        facts: &Facts,
        module: &SourceModule<'_>,
        nodes: &AstNodes<'_>,
        said: &Said,
    ) -> Self {
        let mut known = Self::proven(facts, module, nodes);
        if !said.values.is_empty() {
            for node in nodes.iter() {
                let is_value = matches!(
                    node.kind(),
                    AstKind::IdentifierReference(_)
                        | AstKind::StaticMemberExpression(_)
                        | AstKind::ComputedMemberExpression(_)
                        | AstKind::CallExpression(_)
                        | AstKind::ChainExpression(_)
                        | AstKind::AwaitExpression(_)
                        | AstKind::LogicalExpression(_)
                );
                if is_value && let Some(ty) = said.values.get(&node.kind().span()) {
                    known.nodes.entry(node.id()).or_insert(optional(*ty));
                }
            }
        }
        known
    }

    fn proven(facts: &Facts, module: &SourceModule<'_>, nodes: &AstNodes<'_>) -> Self {
        let mut known = Self::default();
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, module.source, module.source_type).parse();
        if parsed.fatal_error || !parsed.diagnostics.is_empty() {
            return known;
        }
        // These settings give nodes the ids that the analysis gave them.
        let semantic = SemanticBuilder::new()
            .with_enum_eval(true)
            .with_build_nodes(true)
            .build(&parsed.program)
            .semantic;
        let own = by_place(nodes);
        let analysed = by_place(semantic.nodes());
        let has_copies = own.keys().any(|(copy, _)| *copy > 0);
        let copied: FxHashSet<Place> = own
            .keys()
            .filter(|(copy, _)| *copy > 0)
            .map(|(_, place)| *place)
            .collect();
        let same = |node: NodeRef| {
            if node.module != module.id {
                return None;
            }
            let kind = semantic.nodes().kind(node.node);
            let place = (kind.ty(), kind.span());
            // It could be any of the copies.
            if has_copies && copied.contains(&place) {
                return None;
            }
            *own.get(&(0, place))?
        };
        // What is proven of all calls of a function is of those of each copy.
        for (&(_, place), &id) in &own {
            let (Some(id), Some(Some(other))) = (id, analysed.get(&(0, place))) else {
                continue;
            };
            let node = NodeRef {
                module: module.id,
                node: *other,
            };
            let fact = facts.ty(node);
            if let Some(ty) = proven(&fact) {
                known.nodes.insert(id, ty);
            }
            if let Some(range) = proven_range(&fact) {
                known.ranges.insert(id, range);
            }
            if fact.trust == Trust::Proven {
                match fact.value {
                    ValueType::Function(_, Some(callee)) => {
                        if let Some(function) = same(*callee) {
                            known.functions.insert(id, function);
                        }
                    }
                    ValueType::Instance(_) | ValueType::Object(_) | ValueType::Array(_) => {
                        known.objects.insert(id);
                    }
                    _ => {}
                }
                // A `new` of several classes isn't an allocation of any one.
                if let ValueType::Instance(class) = fact.value
                    && matches!(nodes.kind(id), AstKind::NewExpression(_))
                    && facts
                        .allocation(node)
                        .is_some_and(|it| it.kind == AllocKind::Instance(*class))
                    && let Some(class) = same(*class)
                {
                    known.constructed.insert(id, class);
                }
            }
            if let AstKind::BindingIdentifier(own) = nodes.kind(id)
                && let AstKind::BindingIdentifier(other) = semantic.nodes().kind(*other)
                && let (Some(own), Some(symbol)) = (own.symbol_id.get(), other.symbol_id.get())
                && let Some(ty) = proven(&facts.symbol_ty(SymbolRef {
                    module: module.id,
                    symbol,
                }))
            {
                known.symbols.insert(own, ty);
            }
        }
        known
    }

    /// Forgets what is a String, for programs that change the methods of Strings: the facts take
    /// those to be the language's.
    pub fn forget_strings(&mut self) {
        self.nodes.retain(|_, ty| ty.defined() != Type::String);
        self.symbols.retain(|_, ty| ty.defined() != Type::String);
    }

    /// The type of what a node evaluates to. For the target of a compound assignment or an
    /// update, that is the value it has before.
    pub fn node(&self, node: NodeId) -> Type {
        self.nodes.get(&node).copied().unwrap_or(Type::Any)
    }

    /// The integers that a node evaluates to. For the target of a compound assignment or an
    /// update, those are the values it has before.
    pub fn range(&self, node: NodeId) -> Option<Range> {
        self.ranges.get(&node).copied()
    }

    /// The type of primitive that a node evaluates to, and whether it can be `undefined` too.
    pub fn primitive(&self, node: NodeId) -> Option<(Primitive, bool)> {
        let ty = self.node(node);
        let primitive = match ty.defined() {
            Type::Number => Primitive::Number,
            Type::Boolean => Primitive::Boolean,
            Type::String => Primitive::String,
            _ => return None,
        };
        Some((primitive, ty.is_optional()))
    }

    /// The function of the module that a node evaluates to.
    pub fn function(&self, node: NodeId) -> Option<NodeId> {
        self.functions.get(&node).copied()
    }

    /// The class of the module whose constructor a `new` runs.
    pub fn constructed(&self, new: NodeId) -> Option<NodeId> {
        self.constructed.get(&new).copied()
    }

    /// Whether a node always evaluates to an object.
    pub fn is_object(&self, node: NodeId) -> bool {
        self.objects.contains(&node)
    }

    /// The type of everything a variable is ever given.
    pub fn symbol(&self, symbol: SymbolId) -> Type {
        self.symbols.get(&symbol).copied().unwrap_or(Type::Any)
    }
}

/// The kind of a node and where it is in the text.
type Place = (AstType, Span);

/// The nodes by the number of the copy that they are in, or 0, and their place. There is `None` where
/// several share those. Whole classes and functions are [copied](crate::copies), and
/// [blocks](crate::guesses).
fn by_place(nodes: &AstNodes<'_>) -> FxHashMap<(usize, Place), Option<NodeId>> {
    let mut places = FxHashMap::default();
    let mut copies = 0;
    let mut copy_of: FxHashMap<NodeId, usize> = FxHashMap::default();
    for node in nodes.iter() {
        let parent = nodes.parent_id(node.id());
        // Nodes come after the one they are in.
        let mut copy = copy_of.get(&parent).copied().unwrap_or(0);
        let is_copied = match node.kind() {
            AstKind::BlockStatement(it) => is_guess(it),
            _ if !matches!(nodes.kind(parent), AstKind::Program(_)) => false,
            AstKind::Class(it) => it.id.as_ref().is_some_and(|it| is_copy(&it.name)),
            AstKind::Function(it) => it.id.as_ref().is_some_and(|it| is_copy(&it.name)),
            AstKind::VariableDeclaration(it) => {
                let first = it.declarations.first();
                let name = first.and_then(|it| it.id.get_binding_identifier());
                name.is_some_and(|it| is_copy(&it.name))
            }
            _ => false,
        };
        if is_copied {
            copies += 1;
            copy = copies;
        }
        if copy > 0 {
            copy_of.insert(node.id(), copy);
        }
        let place = (node.kind().ty(), node.kind().span());
        match places.entry((copy, place)) {
            Entry::Vacant(entry) => {
                entry.insert(Some(node.id()));
            }
            Entry::Occupied(mut entry) => {
                entry.insert(None);
            }
        }
    }
    places
}

fn proven_range(fact: &Fact<&ValueType>) -> Option<Range> {
    match fact.value {
        ValueType::Number(it)
            if fact.trust == Trust::Proven && it.int && it.non_nan && it.non_neg_zero =>
        {
            Range::between(it.range.min, it.range.max)
        }
        _ => None,
    }
}

/// Declared types can be wrong at run time, so only proven ones count.
fn proven(fact: &Fact<&ValueType>) -> Option<Type> {
    if fact.trust != Trust::Proven {
        return None;
    }
    match fact.value {
        ValueType::Number(_) => Some(Type::Number),
        ValueType::Boolean => Some(Type::Boolean),
        ValueType::String => Some(Type::String),
        ValueType::TypedArray(kind) => Some(Type::Numbers(Elements::One(*kind))),
        ValueType::Union(members) if members.contains(&ValueType::Undefined) => {
            let mut others = members.iter().filter(|it| **it != ValueType::Undefined);
            let (Some(other), None) = (others.next(), others.next()) else {
                return None;
            };
            let other = Fact {
                value: other,
                trust: fact.trust,
            };
            proven(&other).map(Type::or_undefined)
        }
        _ => None,
    }
}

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
use rustc_hash::FxHashMap;
use trioxide_analysis::{Fact, Facts, Trust};
use trioxide_common::{NodeRef, SymbolRef};
use trioxide_types::Type as ValueType;

use crate::{SourceModule, analysis::Type};

/// The values of a module that are proven to always be Numbers, or always Booleans.
#[derive(Debug, Default)]
pub struct Known {
    nodes: FxHashMap<NodeId, Type>,
    symbols: FxHashMap<SymbolId, Type>,
}

impl Known {
    /// What `facts` prove about `module`, whose nodes after parsing and transforming are
    /// `nodes`. `facts` must come from an analysis of exactly this source.
    pub fn new(facts: &Facts, module: &SourceModule<'_>, nodes: &AstNodes<'_>) -> Self {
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
        let analysed = by_place(semantic.nodes());
        for (place, id) in by_place(nodes) {
            let (Some(id), Some(Some(other))) = (id, analysed.get(&place)) else {
                continue;
            };
            let node = NodeRef {
                module: module.id,
                node: *other,
            };
            if let Some(ty) = proven(&facts.ty(node)) {
                known.nodes.insert(id, ty);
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

    /// The type of what a node evaluates to. For the target of a compound assignment or an
    /// update, that is the value it has before.
    pub fn node(&self, node: NodeId) -> Type {
        self.nodes.get(&node).copied().unwrap_or(Type::Any)
    }

    /// The type of everything a variable is ever given.
    pub fn symbol(&self, symbol: SymbolId) -> Type {
        self.symbols.get(&symbol).copied().unwrap_or(Type::Any)
    }
}

/// The nodes by their kind and place, or `None` where several share those.
fn by_place(nodes: &AstNodes<'_>) -> FxHashMap<(AstType, Span), Option<NodeId>> {
    let mut places = FxHashMap::default();
    for node in nodes.iter() {
        match places.entry((node.kind().ty(), node.kind().span())) {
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

/// Declared types can be wrong at run time, so only proven ones count.
fn proven(fact: &Fact<&ValueType>) -> Option<Type> {
    if fact.trust != Trust::Proven {
        return None;
    }
    match fact.value {
        ValueType::Number(_) => Some(Type::Number),
        ValueType::Boolean => Some(Type::Boolean),
        _ => None,
    }
}

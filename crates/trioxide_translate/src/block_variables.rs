//! `var`s that might as well be `let`s.

use oxc_semantic::{AstNodes, Scoping, SymbolFlags};
use oxc_syntax::symbol::SymbolId;
use trioxide_analysis::is_block_variable;

/// Gives those variables the flags of a `let`.
pub fn find(scoping: &mut Scoping, nodes: &AstNodes<'_>) {
    let found: Vec<SymbolId> = scoping
        .symbol_ids()
        .filter(|symbol| is_block_variable(scoping, nodes, *symbol))
        .collect();
    for symbol in found {
        let flags = scoping.symbol_flags_mut(symbol);
        flags.remove(SymbolFlags::FunctionScopedVariable);
        flags.insert(SymbolFlags::BlockScopedVariable);
    }
}

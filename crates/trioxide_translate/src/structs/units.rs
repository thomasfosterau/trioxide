//! Which statements and methods have to be gone through again.
//!
//! The types of all variables, fields and results are found by going through the program until
//! nothing changes. Most of it doesn't depend on what still changes after the first few times. So
//! this notes which slots each statement at the top of a module and each method read. Those of
//! which none has changed are left out, until nothing changes. As types can also depend on other
//! things, it only ends once going through everything changes nothing either.

use oxc_ast::ast::Program;
use oxc_ast_visit::Visit as _;
use oxc_syntax::node::NodeId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Slot, Walker};

/// A statement or method, by its module.
type Unit = (usize, NodeId);

#[derive(Debug, Default)]
pub struct Units {
    numbers: FxHashMap<Unit, usize>,
    /// Whether something that a unit read has changed since.
    is_stale: Vec<bool>,
    readers: FxHashMap<Slot, Vec<usize>>,
    read: FxHashSet<(usize, Slot)>,
    /// The one that is gone through.
    current: Option<usize>,
}

impl Units {
    pub(super) fn note_read(&mut self, slot: Slot) {
        if let Some(unit) = self.current
            && self.read.insert((unit, slot))
        {
            self.readers.entry(slot).or_default().push(unit);
        }
    }

    pub(super) fn note_change(&mut self, slot: Slot) {
        for unit in self.readers.get(&slot).into_iter().flatten() {
            self.is_stale[*unit] = true;
        }
    }
}

/// How far finding the types is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Extent {
    /// Everything is gone through.
    #[default]
    All,
    /// Only what read something that has changed.
    Stale,
}

impl<'a> Walker<'_, '_, 'a> {
    /// Goes through the statements of a module.
    pub(super) fn walk_program(&mut self, program: &Program<'a>) {
        for statement in &program.body {
            self.walk_unit(statement.node_id(), |walker| {
                walker.visit_statement(statement);
            });
        }
    }

    /// Goes through a statement or method, unless that would change nothing.
    pub(super) fn walk_unit(&mut self, node: NodeId, walk: impl FnOnce(&mut Self)) {
        if self.is_checking {
            return walk(self);
        }
        let units = self.units.get_mut();
        let next = units.is_stale.len();
        let unit = *units.numbers.entry((self.module, node)).or_insert(next);
        if unit == next {
            units.is_stale.push(true);
        }
        if self.extent == Extent::Stale && !units.is_stale[unit] {
            return;
        }
        units.is_stale[unit] = false;
        let outer = units.current.replace(unit);
        walk(self);
        self.units.get_mut().current = outer;
    }
}

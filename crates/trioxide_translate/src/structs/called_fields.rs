//! Fields that only hold a function which the program calls through them.
//!
//! `increment = () => { this.count++; }` is a method in all but name. A function that uses its
//! instance and is in a field of that is part of a cycle, which only the collector can free. So if
//! nothing does anything with it other than calls such as `counter.increment()`, neither the field
//! nor the function are there: the calls pass the instance to the code.

use rustc_hash::{FxHashMap, FxHashSet};

use super::{Assigned, Form, Slot, Walker};
use crate::analysis::{Direct, FunctionPlace};

/// Such a field.
#[derive(Debug, Clone, Copy)]
pub(super) struct CalledField {
    /// The first of the classes that share its struct.
    pub root: usize,
    pub field: usize,
    /// The kind that only this function is of.
    pub kind: usize,
}

impl Walker<'_, '_, '_> {
    /// Finds these fields of the classes `roots`.
    pub(super) fn called_fields(&self, roots: &[usize]) -> Vec<CalledField> {
        let functions = self.only_functions();
        let uses = self.function_uses();
        let mut found = Vec::new();
        for &root in roots {
            if self.opened.contains(&root)
                || self.written.contains(&root)
                || self.shown.contains(&root)
                || self.boxable.contains(&root)
            {
                continue;
            }
            for field in 0..self.context.families.fields(root).len() {
                let ty = self.slot(Slot::Field(root, field));
                let kind = ty.only().filter(|_| !ty.undefined && !ty.null);
                let kind = kind.map(|it| self.kind(it));
                if let Some(kind) = kind
                    && let Some(&function) = functions.get(&kind)
                    && uses.get(&kind) == Some(&1)
                    && self.is_method_in((root, field), kind, function)
                {
                    found.push(CalledField { root, field, kind });
                }
            }
        }
        let kinds: FxHashSet<usize> = found.iter().map(|it| it.kind).collect();
        let mut others = FxHashSet::default();
        for ((module, node), ty) in &self.types {
            if let Some(kind) = ty.class.map(|it| self.kind(it))
                && kinds.contains(&kind)
                && functions[&kind] != (*module, *node)
                && !self.callees.contains(&(*module, *node))
            {
                others.insert(kind);
            }
        }
        others.extend(self.foreign().into_iter().map(|it| it.1));
        found.retain(|it| !others.contains(&it.kind));
        found
    }

    /// The kinds of functions that only one function is of.
    fn only_functions(&self) -> FxHashMap<usize, FunctionPlace> {
        let mut all: FxHashMap<usize, Vec<FunctionPlace>> = FxHashMap::default();
        for (place, literal) in &self.literals.by_node {
            let kind = self.kind(literal + self.context.candidates.len());
            all.entry(kind).or_default().push(*place);
        }
        let only = all
            .into_iter()
            .filter_map(|(kind, places)| match places[..] {
                [place] if self.form(kind) == Form::Function => Some((kind, place)),
                _ => None,
            });
        only.collect()
    }

    /// How many fields, variables and so on can hold functions of each kind.
    fn function_uses(&self) -> FxHashMap<usize, usize> {
        let mut uses = FxHashMap::default();
        let count = self.context.candidates.len();
        for ty in self.slots.values() {
            if let Some(class) = ty.class.filter(|it| *it >= count) {
                *uses.entry(self.kind(class)).or_default() += 1;
            }
        }
        uses
    }

    /// Whether a field gets `function` when an instance is made, and that takes nothing but the
    /// instance from the code around it.
    fn is_method_in(&self, place: (usize, usize), kind: usize, function: FunctionPlace) -> bool {
        let (root, field) = place;
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let (key, _) = families.fields(root)[field];
        // No instance is without it.
        let gives = |class: usize| {
            let mut fields = candidates[class].fields.iter();
            fields.any(|it| it.key == key && it.is_definite)
        };
        let mut constructed = self.constructed.iter().copied();
        let is_definite = constructed
            .by_ref()
            .filter(|it| families.root(*it) == root)
            .all(|it| families.line(it).any(gives));
        let mut values = self.values.iter();
        let is_simple = |it: &Direct| !it.is_async() && !it.uses_this;
        is_definite
            && function.0 == candidates[root].module
            && !self.is_opened(kind)
            && self.direct(function).is_some_and(is_simple)
            && (self.context.modules[function.0].takes_only_this)(function.1)
            && values.all(|(module, of, index, value)| {
                (*of, *index) != place
                    || *module == function.0
                        && matches!(value, Assigned::Value(it) if it.node_id() == function.1)
            })
    }
}

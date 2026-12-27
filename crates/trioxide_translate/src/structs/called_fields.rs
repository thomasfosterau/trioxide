//! Fields that only hold a function which the program calls through them.
//!
//! `increment = () => { this.count++; }` is a method in all but name. A function that uses its
//! instance and is in a field of that is part of a cycle, which only the collector can free. So if
//! nothing does anything with it other than calls such as `counter.increment()`, neither the field
//! nor the function are there: the calls pass the instance to the code.
//!
//! The same goes for the functions of an object like `{ get: () => count, reset() { count = 0; } }`.
//! The object holds what all of them capture, and the calls pass that.

use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Assigned, Form, Passed, Slot, Walker};
use crate::analysis::FunctionPlace;

/// Such a field.
#[derive(Debug, Clone, Copy)]
pub(super) struct CalledField {
    /// The first of the classes that share its struct, or the kind of object.
    pub of: usize,
    pub field: usize,
    /// The kind that only this function is of.
    pub kind: usize,
    pub function: NodeId,
    pub passed: Passed,
    /// The literal that makes the object, if the function captures something else than the
    /// constant that holds that.
    pub holder: Option<NodeId>,
}

impl Walker<'_, '_, '_> {
    /// Finds these fields of the classes `roots` and of objects.
    ///
    /// Also returns the constants that hold such an object which only its functions can use before
    /// it is there, with the literal.
    pub(super) fn called_fields(
        &self,
        roots: &[usize],
    ) -> (Vec<CalledField>, Vec<(usize, SymbolId, NodeId)>) {
        let functions = self.only_functions();
        let uses = self.function_uses();
        let mut found = Vec::new();
        let mut itselves = Vec::new();
        let only = |of: usize, field: usize| {
            let ty = self.slot(Slot::Field(of, field));
            let kind = ty.only().filter(|_| !ty.undefined && !ty.null);
            let kind = kind.map(|it| self.kind(it))?;
            let function = *functions.get(&kind)?;
            let is_it = uses.get(&kind) == Some(&1)
                && !self.is_opened(kind)
                && self.only_gets((of, field), function);
            is_it.then_some((kind, function))
        };
        for &root in roots {
            if self.opened.contains(&root)
                || self.written.contains(&root)
                || self.shown.contains(&root)
                || self.boxable.contains(&root)
            {
                continue;
            }
            for field in 0..self.context.families.fields(root).len() {
                if let Some((kind, function)) = only(root, field)
                    && self.is_method_in((root, field), function)
                {
                    found.push(CalledField {
                        of: root,
                        field,
                        kind,
                        function: function.1,
                        passed: Passed::Instance,
                        holder: None,
                    });
                }
            }
        }
        for &of in &self.evaluated {
            let Some(names) = self.names(of).filter(|_| self.is_made_once(of)) else {
                continue;
            };
            let mut made = self.objects.iter().filter(|it| self.kind(it.kind) == of);
            let Some((module, literal)) = made.next().map(|it| (it.module, it.node)) else {
                continue;
            };
            let names = names
                .iter()
                .filter_map(|&field| Some((field, only(of, field)?)));
            let names: Vec<_> = names.collect();
            let context = &self.context.modules[module];
            let functions: Vec<_> = names.iter().map(|(_, (_, it))| it.1).collect();
            let itself = context.itselves.get(&literal);
            let uses_itself = |it: &NodeId| itself.is_some_and(|(_, uses)| uses.contains(it));
            let has_itself =
                itself.is_some_and(|(_, it)| it.iter().all(|it| functions.contains(it)));
            if let Some((symbol, _)) = itself.filter(|_| has_itself) {
                itselves.push((module, *symbol, literal, of));
            }
            let captures = |it: &NodeId| (context.captures)(*it) || !has_itself && uses_itself(it);
            let is_passed = functions.iter().any(|it| captures(it) || uses_itself(it));
            for (field, (kind, function)) in names {
                found.push(CalledField {
                    of,
                    field,
                    kind,
                    function: function.1,
                    passed: if is_passed {
                        Passed::Object
                    } else {
                        Passed::Nothing
                    },
                    holder: captures(&function.1).then_some(literal),
                });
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
        let is_other = |it: &CalledField| others.contains(&it.kind);
        // A function that stays an object needs the constant that holds its object.
        let mut given_up = FxHashSet::default();
        itselves.retain(|&(module, _, literal, of)| {
            let uses = self.context.modules[module].itselves.get(&literal);
            let uses = uses.map_or(&[][..], |(_, it)| it);
            let mut others = found.iter().filter(|it| is_other(it));
            let is_needed = others.any(|it| it.of == of && uses.contains(&it.function));
            !(is_needed && given_up.insert(of))
        });
        found.retain(|it| !is_other(it) && !given_up.contains(&it.of));
        let itselves = itselves.into_iter();
        let itselves = itselves.map(|(module, symbol, literal, _)| (module, symbol, literal));
        (found, itselves.collect())
    }

    /// The kinds of functions that only one function is of.
    pub(super) fn only_functions(&self) -> FxHashMap<usize, FunctionPlace> {
        let mut all: FxHashMap<usize, Vec<FunctionPlace>> = FxHashMap::default();
        for (place, literal) in &self.literals.by_node {
            let kind = self.kind(literal + self.context.candidates.len());
            all.entry(kind).or_default().push(*place);
        }
        for settler in self.literals.settlers.values() {
            // They settle a promise, whatever else is of the kind.
            for literal in [settler.resolve, settler.reject] {
                all.remove(&self.kind(literal + self.context.candidates.len()));
            }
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

    /// Whether only one literal makes objects of a kind, and only code that knows the kind gets
    /// them.
    fn is_made_once(&self, kind: usize) -> bool {
        let is_kind = |of: &usize| self.kind(*of) == kind;
        let mut made = self.objects.iter().filter(|it| is_kind(&it.kind));
        let mut parsed = self.parsed.iter().chain(&self.firsts);
        let first: Option<(usize, NodeId)> = made.next().map(|it| (it.module, it.node));
        self.form(kind) == Form::Object
            && first.is_some_and(|first| made.all(|it| (it.module, it.node) == first))
            && !parsed.any(is_kind)
            && !self.is_opened(kind)
            && !self.is_adopting(kind)
            && !self.written.iter().any(is_kind)
            && !self.shown.iter().any(is_kind)
            && !self.searched.iter().any(|it| is_kind(&it.2))
            && self.late_property(kind).is_none()
    }

    /// Whether `function` is the only value that anything gives a field.
    fn only_gets(&self, (of, field): (usize, usize), function: FunctionPlace) -> bool {
        let count = self.context.candidates.len();
        self.values.iter().all(|(module, other, index, value)| {
            let is_same = *other == of || *other >= count && self.kind(*other) == of;
            !(is_same && *index == field)
                || *module == function.0
                    && matches!(value, Assigned::Value(it) if it.node_id() == function.1)
        })
    }

    /// Whether every instance gets `function` in a field before anything can read that, and it
    /// takes nothing but the instance from the code around it.
    fn is_method_in(&self, (root, field): (usize, usize), function: FunctionPlace) -> bool {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let (key, _) = families.fields(root)[field];
        let gives = |class: usize| {
            let mut fields = candidates[class].fields.iter();
            fields.any(|it| it.key == key && it.is_definite)
        };
        let mut constructed = self.constructed.iter().copied();
        let is_definite = constructed
            .by_ref()
            .filter(|it| families.root(*it) == root)
            .all(|it| families.line(it).any(gives));
        is_definite
            && function.0 == candidates[root].module
            && self.direct(function).is_some_and(|it| !it.uses_this)
            && (self.context.modules[function.0].takes_only_this)(function.1)
    }
}

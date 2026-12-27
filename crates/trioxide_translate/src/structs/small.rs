//! Finds the structs whose instances are passed and stored by value.
//!
//! An object of a few Numbers, Booleans and the like that nothing changes can't be told apart from a copy
//! of it, unless the program compares it with another. So it needs no place of its own on the
//! heap, and Rust can keep its fields in registers.

use oxc_ast::ast::{Class, Expression, Function, PrivateFieldExpression, StaticMemberExpression};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Candidate, ELEMENTS, Form, INDEXES, Key, Primitive, Slot, Turn, Ty, Walker};

/// How many words such a struct has at most. Copying more costs as much as counting.
const MOST: usize = 6;

/// How much there is to copy of an instance.
#[derive(Debug, Clone, Copy, Default)]
struct Size {
    /// Its fields, with those of the instances in it.
    words: usize,
    /// The fields that a copy has to count. With one, that is as much as for a place on the heap.
    counts: usize,
}

impl<'a> Walker<'_, '_, 'a> {
    /// Notes that something finds out whether two values are the same.
    pub(super) fn note_compared(&mut self, left: Ty, right: Ty) {
        if left.class.is_some() && right.class.is_some() {
            self.compared.extend(left.class);
            self.compared.extend(right.class);
        }
    }

    /// Has the arrays be tuples that hold a few elements for good, like the pair that a function
    /// returns, if the program only reads those by their indexes.
    pub(super) fn turn_pairs(&mut self) {
        let first = self.context.candidates.len();
        let mut counts: FxHashMap<usize, Option<usize>> = FxHashMap::default();
        for literal in first..self.dropped.len() {
            let kind = self.kind(literal);
            if self.dropped[literal] || self.form(kind) != Form::List {
                continue;
            }
            let count = match self.literals.turns[literal - first] {
                Some(Turn::Tuple(count)) if count <= INDEXES.len() => Some(count),
                _ => None,
            };
            let known = counts.entry(kind).or_insert(count);
            if *known != count {
                *known = None;
            }
        }
        let is_in = |all: &[usize], kind: usize| all.iter().any(|it| self.kind(*it) == kind);
        let has = |all: &FxHashSet<usize>, kind: usize| all.iter().any(|it| self.kind(*it) == kind);
        let mut found: Vec<usize> = counts
            .into_iter()
            .filter(|(_, count)| count.is_some())
            .map(|(kind, _)| kind)
            .filter(|kind| {
                has(&self.indexed, *kind)
                    && !has(&self.listed, *kind)
                    && !self.changed.contains(&(*kind, ELEMENTS))
                    && !self.is_opened(*kind)
                    && !is_in(&self.written, *kind)
                    && !is_in(&self.shown, *kind)
                    && !is_in(&self.parsed, *kind)
            })
            .collect();
        found.sort_unstable();
        for kind in found {
            self.turn(kind);
        }
    }

    /// Those of the families and kinds of literals whose instances can be values.
    pub(super) fn small(&self, roots: &[usize]) -> FxHashSet<usize> {
        let kinds = roots.iter().chain(&self.evaluated).copied();
        let mut left: Vec<(usize, Vec<Slot>)> = kinds
            .filter_map(|kind| Some((kind, self.plain_fields(kind)?)))
            .collect();
        if left.is_empty() {
            return FxHashSet::default();
        }
        let others = self.told_apart();
        left.retain(|(kind, _)| !others.contains(kind));
        let mut sizes: FxHashMap<usize, Size> = FxHashMap::default();
        let moved = self.moved_in_lists();
        // Those in others come first.
        loop {
            let count = left.len();
            left.retain(|(kind, slots)| {
                let size = self.size_of(slots, &sizes);
                let size = size.filter(|it| it.counts == 0 || !moved.contains(kind));
                size.is_none_or(|size| sizes.insert(*kind, size).is_some())
            });
            if left.len() == count {
                return sizes.into_keys().collect();
            }
        }
    }

    /// The families and kinds of what the program moves about in lists, as a heap does, or from
    /// one list to another. Each move copies an element and its text then, which costs more than
    /// counting one.
    fn moved_in_lists(&self) -> FxHashSet<usize> {
        let families = &self.context.families;
        let elements = self
            .moved
            .iter()
            .map(|list| Slot::Element(self.kind(*list)));
        let held = elements.filter_map(|it| self.slot(it).class);
        held.map(|it| families.root(self.kind(it))).collect()
    }

    /// How large a struct with these fields is, if that is small.
    fn size_of(&self, slots: &[Slot], sizes: &FxHashMap<usize, Size>) -> Option<Size> {
        let mut whole = Size::default();
        for slot in slots {
            let ty = self.slot(*slot);
            let size = match ty.class {
                Some(class) if !ty.has_others() => {
                    let class = self.context.families.root(self.kind(class));
                    let own = sizes.get(&class)?;
                    Size {
                        words: own.words + usize::from(ty.undefined || ty.null),
                        counts: own.counts,
                    }
                }
                Some(_) => return None,
                None => Size {
                    words: 1,
                    counts: usize::from(
                        ty.primitive() == Some(Primitive::String) && !self.is_text(*slot),
                    ),
                },
            };
            whole.words += size.words;
            whole.counts += size.counts;
        }
        (whole.words <= MOST && whole.counts <= 1).then_some(whole)
    }

    /// The families and kinds whose instances aren't only their fields: something changes them,
    /// compares them, or has them where a value of its own type can't be.
    fn told_apart(&self) -> FxHashSet<usize> {
        let families = &self.context.families;
        let root = |kind: usize| families.root(self.kind(kind));
        let mut others: FxHashSet<usize> = FxHashSet::default();
        others.extend(self.compared.iter().map(|it| root(*it)));
        // Those of classes have the changes that constructors make too.
        let changed = self.changed.iter().map(|it| self.kind(it.0));
        others.extend(changed.filter(|it| *it >= self.context.candidates.len()));
        for all in [&self.written, &self.shown, &self.parsed, &self.firsts] {
            others.extend(all.iter().map(|it| root(*it)));
        }
        others.extend(self.reassigned.iter().map(|it| root(it.0)));
        others.extend(self.searched.iter().map(|it| root(it.2)));
        others.extend(self.receivers.iter().map(|it| root(it.1)));
        others.extend(self.handed_out.iter().map(|it| root(*it)));
        others.extend(self.class_values.iter().map(|it| root(it.2)));
        others.extend(self.frozen.iter().map(|it| root(*it)));
        others.extend(self.json_calls.keys().map(|it| root(*it)));
        for (slot, ty) in &self.slots {
            let Some(class) = ty.class else {
                continue;
            };
            let is_shared = match slot {
                Slot::Variable((module, symbol)) => {
                    (self.context.modules[*module].is_shared)(*symbol)
                }
                // A `Map` compares its keys.
                Slot::Key(_) => true,
                _ => false,
            };
            if is_shared || ty.has_others() || ty.is_mixed {
                others.insert(root(class));
            }
        }
        for ty in self.types.values() {
            if let Some(class) = ty.class
                && (ty.has_others() || ty.is_mixed)
            {
                others.insert(root(class));
            }
        }
        others
    }

    /// The fields of a struct, if only its literals or constructor make an instance, and those
    /// hold nothing that can change or that refers to more than a text.
    fn plain_fields(&self, kind: usize) -> Option<Vec<Slot>> {
        if self.is_opened(kind) || self.boxable.contains(&kind) {
            return None;
        }
        let slots: Vec<Slot> = match self.form(kind) {
            Form::Object | Form::Tuple => {
                let names = self.names(kind)?.into_iter();
                names.map(|name| Slot::Field(kind, name)).collect()
            }
            Form::Class if self.is_simple_class(kind) => {
                let fields = 0..self.context.families.fields(kind).len();
                fields.map(|field| Slot::Field(kind, field)).collect()
            }
            _ => return None,
        };
        let is_plain = |slot: &Slot| {
            let ty = self.slot(*slot);
            ty.primitive().is_some()
                // An option that nothing gives.
                || ty == Ty::UNDEFINED
                || ty == Ty::default()
                || ty.class.is_some_and(|class| {
                    matches!(self.form(class), Form::Object | Form::Tuple | Form::Class)
                })
        };
        ((1..=MOST).contains(&slots.len()) && slots.iter().all(is_plain)).then_some(slots)
    }

    /// Whether a class extends nothing and is extended by none, and nobody but its constructor
    /// has or changes an instance before it is done, or after that.
    fn is_simple_class(&self, root: usize) -> bool {
        let families = &self.context.families;
        let [class] = families.members(root)[..] else {
            return false;
        };
        let candidate = &self.context.candidates[class];
        let shares_this = &self.context.modules[candidate.module].shares_this;
        let keys = families.fields(root).iter();
        candidate.class.is_some_and(|it| it.heritage.is_none())
            && candidate.native.is_none()
            && candidate.keeps.is_none()
            && !candidate.is_emitter
            && !candidate.sets_prototype
            && !self.boxes.changed.contains(&root)
            && keys
                .map(|(key, _)| key)
                .all(|key| matches!(key, Key::Public(_) | Key::Private(_)))
            && !candidate.frames().any(shares_this)
            && self.keeps_this(candidate, root)
    }

    /// Whether the constructor and the initialisers of fields use `this` only for its fields.
    fn keeps_this(&self, candidate: &Candidate<'a>, root: usize) -> bool {
        let mut uses = ThisUses {
            walker: self,
            root,
            has_getters: candidate
                .methods
                .iter()
                .any(|(key, _)| matches!(key, Key::PrivateGetter(_))),
            is_kept: true,
        };
        if let Some(constructor) = candidate.constructor {
            uses.visit_formal_parameters(&constructor.params);
            if let Some(body) = &constructor.body {
                uses.visit_function_body(body);
            }
        }
        for (_, _, initializer) in candidate.initializers() {
            uses.visit_expression(initializer);
        }
        uses.is_kept
    }
}

/// Looks for uses of `this` other than as the object of one of its fields.
struct ThisUses<'w, 'v, 'c, 'a> {
    walker: &'w Walker<'v, 'c, 'a>,
    root: usize,
    /// Whether `this.#name` can call a function.
    has_getters: bool,
    is_kept: bool,
}

impl<'a> ThisUses<'_, '_, '_, 'a> {
    fn has(&self, key: Key<'a>) -> bool {
        self.walker.context.families.slot(self.root, key).is_some()
    }
}

impl<'a> Visit<'a> for ThisUses<'_, '_, '_, 'a> {
    fn visit_this_expression(&mut self, _: &oxc_ast::ast::ThisExpression) {
        self.is_kept = false;
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        let is_field = matches!(it.object, Expression::ThisExpression(_))
            && self.has(Key::Public(it.property.name.as_str()));
        if !is_field {
            walk::walk_static_member_expression(self, it);
        }
    }

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        if self.has_getters || !matches!(it.object, Expression::ThisExpression(_)) {
            walk::walk_private_field_expression(self, it);
        }
    }

    // These have a `this` of their own.
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_class(&mut self, _: &Class<'a>) {}
}

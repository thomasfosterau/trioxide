//! Classes that extend each other.
//!
//! A class and all that extend it, directly or not, are one struct: it has the fields of all of
//! them, and says which class an instance is of. A variable that holds instances of several of
//! them has the type of the closest class that they all extend.
//!
//! Classes that extend nothing in common can still meet in a variable, as those that implement an
//! interface do. They become a family too, as if they all extended a class without properties.

use oxc_ast::ast::{Argument, Expression, Function, Statement};
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;

use super::{Candidate, Key, ModuleContext, emitters};

/// Which candidates extend which.
#[derive(Default)]
pub struct Families<'a> {
    parents: Vec<Option<usize>>,
    /// For each candidate the one it extends, directly or not, that extends nothing.
    roots: Vec<usize>,
    /// For each such one itself and all that extend it, each after the one it extends. The class
    /// that stands for what others have in common isn't among them.
    members: Vec<Vec<usize>>,
    /// For each such one the fields of them all.
    fields: Vec<Vec<(Key<'a>, &'a str)>>,
}

/// A method that a call may run, for instances of `classes`.
pub struct Target<'a> {
    pub classes: Vec<usize>,
    /// The class that has it.
    pub owner: usize,
    pub function: &'a Function<'a>,
}

/// Leaves out the candidates that extend something else than a candidate or don't fit the one
/// they extend, and finds the families of the others.
pub fn find<'a>(
    found: Vec<Candidate<'a>>,
    modules: &[ModuleContext<'_, 'a>],
) -> (Vec<Candidate<'a>>, Families<'a>) {
    let mut open = found;
    let mut candidates: Vec<Candidate<'a>> = Vec::new();
    let mut families = Families::default();
    let mut by_symbol = FxHashMap::default();
    loop {
        let count = open.len();
        let mut waiting = Vec::new();
        for mut candidate in open {
            let parent = match candidate.extends {
                None => None,
                Some(symbol) => {
                    let Some(&parent) = by_symbol.get(&symbol) else {
                        waiting.push(candidate);
                        continue;
                    };
                    Some(parent)
                }
            };
            let module = &modules[candidate.module];
            let inherits = parent.is_some_and(|it| families.native(&candidates, it).is_some());
            let has_definite = candidate.find_definite(
                parent.map(|it| &candidates[it]),
                inherits || candidate.native.is_some(),
                &module.private_id,
                module.scoping,
            );
            candidate.add_assigned(|key| {
                let mut ancestors = parent.into_iter().flat_map(|it| families.line(it));
                ancestors
                    .any(|it| candidates[it].has_code(key) || candidates[it].field(key).is_some())
            });
            if has_definite
                && candidate.has_plain_keys()
                && (candidate.native.is_none() || candidate.fits_errors(&[]))
                && (!candidate.is_emitter || candidate.fits_emitter(true))
                && candidate
                    .keeps
                    .is_none_or(|it| candidate.fits_kept(it, true))
                && parent.is_none_or(|it| families.fits(&candidates, it, &candidate))
            {
                let index = candidates.len();
                by_symbol.insert((candidate.module, candidate.symbol), index);
                families.add(index, parent, &candidate);
                candidates.push(candidate);
            }
        }
        open = waiting;
        if open.len() == count {
            return (candidates, families);
        }
    }
}

impl<'a> Families<'a> {
    fn add(&mut self, index: usize, parent: Option<usize>, candidate: &Candidate<'a>) {
        let root = parent.map_or(index, |parent| self.roots[parent]);
        self.parents.push(parent);
        self.roots.push(root);
        self.members.push(Vec::new());
        self.fields.push(Vec::new());
        self.members[root].push(index);
        for field in &candidate.fields {
            if self.slot(root, field.key).is_none() {
                self.fields[root].push((field.key, field.name));
            }
        }
    }

    /// Whether a class can extend `parent`: a property is a field in both or a method in both.
    fn fits(&self, all: &[Candidate<'a>], parent: usize, candidate: &Candidate<'a>) -> bool {
        if self.native(all, parent).is_some() {
            let line: Vec<&Candidate<'a>> = self.line(parent).map(|it| &all[it]).collect();
            if !candidate.fits_errors(&line) {
                return false;
            }
        }
        if self.emitter(all, parent).is_some() && !candidate.fits_emitter(false) {
            return false;
        }
        let form = self.keeper(all, parent).and_then(|it| all[it].keeps);
        if form.is_some_and(|it| !candidate.fits_kept(it, false)) {
            return false;
        }
        self.line(parent).all(|ancestor| {
            let ancestor = &all[ancestor];
            let own = candidate.fields.iter();
            let has_own_fields = own.clone().all(|field| {
                // One without a value would become `undefined` again.
                let is_reset = field.is_declared && field.initializer.is_none();
                !(ancestor.has_code(field.key) || is_reset && ancestor.field(field.key).is_some())
            });
            let mut methods = candidate.methods.iter();
            has_own_fields
                && methods.all(|(key, _)| {
                    let property = key.property();
                    ancestor.field(property).is_none()
                        && inherits_kind(ancestor, candidate, property)
                })
        })
    }

    /// Gives a class a field that it doesn't declare.
    pub(super) fn grow(&mut self, all: &mut [Candidate<'a>], class: usize, name: &'a str) {
        let key = Key::Public(name);
        if self.line(class).any(|it| all[it].field(key).is_some()) {
            return;
        }
        for it in self.below(class) {
            all[it].fields.retain(|field| field.key != key);
        }
        all[class].add_field(key, name);
        let root = self.root(class);
        if self.slot(root, key).is_none() {
            self.fields[root].push((key, name));
        }
    }

    /// Makes one family of those of two classes. Returns whether that needed a candidate that
    /// stands for what they have in common.
    pub(super) fn unite(&mut self, all: &mut Vec<Candidate<'a>>, a: usize, b: usize) -> bool {
        let (a, b) = (self.root(a), self.root(b));
        if a == b {
            return false;
        }
        let is_base = |root: usize| all[root].class.is_none();
        let (base, others) = match (is_base(a), is_base(b)) {
            (true, _) => (a, vec![b]),
            (_, true) => (b, vec![a]),
            _ => (all.len(), vec![a, b]),
        };
        let is_new = base == all.len();
        if is_new {
            all.push(Candidate::base(&all[a]));
            self.parents.push(None);
            self.roots.push(base);
            self.members.push(Vec::new());
            self.fields.push(Vec::new());
        }
        for root in others {
            let was_base = all[root].class.is_none();
            for member in std::mem::take(&mut self.members[root]) {
                self.roots[member] = base;
                if self.parents[member].is_none_or(|parent| was_base && parent == root) {
                    self.parents[member] = Some(base);
                }
                self.members[base].push(member);
            }
            self.roots[root] = base;
            for (key, name) in std::mem::take(&mut self.fields[root]) {
                if self.slot(base, key).is_none() {
                    self.fields[base].push((key, name));
                }
            }
        }
        is_new
    }

    /// The class that extends nothing, of the family of `class`. Kinds of literals have none.
    pub fn root(&self, class: usize) -> usize {
        self.roots.get(class).copied().unwrap_or(class)
    }

    pub fn parent(&self, class: usize) -> Option<usize> {
        self.parents.get(class).copied().flatten()
    }

    /// The classes of the family that `root` stands for.
    pub fn members(&self, root: usize) -> &[usize] {
        &self.members[root]
    }

    /// The fields of the family that `root` stands for.
    pub(super) fn fields(&self, root: usize) -> &[(Key<'a>, &'a str)] {
        &self.fields[root]
    }

    /// A class and those it extends, the closest first.
    pub fn line(&self, class: usize) -> impl Iterator<Item = usize> {
        std::iter::successors(Some(class), |class| self.parent(*class))
    }

    /// The members of the family that are `class` or extend it.
    pub fn below(&self, class: usize) -> impl Iterator<Item = usize> {
        let members = self.members[self.root(class)].iter().copied();
        members.filter(move |member| self.line(*member).any(|it| it == class))
    }

    /// The closest class that both of two extend, or are.
    pub fn shared(&self, a: usize, b: usize) -> Option<usize> {
        self.line(a).find(|a| self.line(b).any(|b| *a == b))
    }

    /// Where a field is among those of its family.
    pub(super) fn slot(&self, root: usize, key: Key<'_>) -> Option<usize> {
        self.fields[root]
            .iter()
            .position(|(other, _)| *other == key)
    }

    /// The name of a private field in the struct. Classes can have several of the same name.
    pub(super) fn private_field(&self, root: usize, slot: usize) -> String {
        let (before, name) = (&self.fields[root][..slot], self.fields[root][slot].1);
        let same = before
            .iter()
            .filter(|(key, it)| matches!(key, Key::Private(_)) && *it == name);
        format!("#{name}{}", "#".repeat(same.count()))
    }

    /// Where the field `key` of the instances of `class` is, and whether some of them may lack
    /// it.
    pub(super) fn field(
        &self,
        all: &[Candidate<'a>],
        class: usize,
        key: Key<'_>,
    ) -> Option<(usize, bool)> {
        if matches!(key, Key::Public(name) if emitters::STATE.contains(&name))
            && self.emitter(all, class).is_some()
        {
            // The instance only has these once it has an object.
            return None;
        }
        let slot = self.slot(self.root(class), key)?;
        let has_field = |class: usize| all[class].field(key).is_some();
        if self.line(class).any(has_field) {
            return Some((slot, false));
        }
        let mut below = self.below(class);
        if below.all(|it| self.line(it).any(has_field)) {
            return Some((slot, false));
        }
        // Reading a private one that isn't there throws.
        let is_field = !matches!(key, Key::Private(_))
            && self.below(class).any(has_field)
            && self.line(class).all(|it| !all[it].has_code(key))
            && self.below(class).all(|it| !all[it].has_code(key));
        is_field.then_some((slot, true))
    }

    /// The method `key` of an instance of exactly `class`.
    pub(super) fn method(
        &self,
        all: &[Candidate<'a>],
        class: usize,
        key: Key<'_>,
    ) -> Option<(usize, &'a Function<'a>)> {
        self.line(class)
            .find_map(|owner| Some((owner, all[owner].method(key)?)))
    }

    /// The constructor that `new` of a class runs with its arguments.
    pub fn constructor(
        &self,
        all: &[Candidate<'a>],
        class: usize,
    ) -> Option<(usize, &'a Function<'a>)> {
        self.line(class)
            .find_map(|owner| Some((owner, all[owner].constructor?)))
    }
}

/// Whether what `candidate` calls `property` replaces the same in a class it extends, or nothing.
/// A getter hides an inherited setter too, and a method both.
fn inherits_kind(ancestor: &Candidate<'_>, candidate: &Candidate<'_>, property: Key<'_>) -> bool {
    let methods = ancestor.methods.iter().map(|(key, _)| *key);
    let mut replaced = methods.filter(|key| key.property() == property);
    replaced.all(|key| candidate.method(key).is_some())
}

/// The first `super(…)` among the statements of a constructor and where it is, with its arguments.
pub fn super_call<'a>(
    constructor: &'a Function<'a>,
) -> Option<(usize, NodeId, &'a [Argument<'a>])> {
    let mut statements = constructor.body.as_ref()?.statements.iter().enumerate();
    statements.find_map(|(index, statement)| match statement {
        Statement::ExpressionStatement(statement) => match &statement.expression {
            Expression::CallExpression(it) if matches!(it.callee, Expression::Super(_)) => {
                Some((index, it.node_id.get(), &it.arguments[..]))
            }
            _ => None,
        },
        _ => None,
    })
}

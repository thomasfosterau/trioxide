//! The object literals that [guesses](crate::guesses) are about, which are known by the names of
//! their properties.
//!
//! All literals with those names make objects of one kind. That stays a struct though code that
//! nothing is known of gets the objects, as the copies of functions for them use them as such.

use oxc_ast::ast::{Expression, ObjectExpression};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Literals, ModuleContext, Part, Ty, Walker, parts};
use crate::declared::{declared_object, object_names};

/// The names of the properties of such objects, as variables have them.
#[derive(Debug, Default, Clone)]
pub struct Wanted(FxHashSet<String>);

impl Wanted {
    pub(super) fn find(modules: &[ModuleContext<'_, '_>]) -> Self {
        let symbols = modules.iter().flat_map(|it| it.scoping.symbol_names());
        Self(symbols.filter_map(declared_object).map(str::to_owned).collect())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The names of the properties of the objects that a literal makes, if they are these.
    pub(super) fn names(&self, it: &ObjectExpression<'_>) -> Option<&str> {
        if self.is_empty() {
            return None;
        }
        self.0.get(&names_of(it)?).map(String::as_str)
    }
}

/// The names of the properties of the objects that a literal makes. It can only spread variables
/// that hold such objects.
pub fn names_of(it: &ObjectExpression<'_>) -> Option<String> {
    let mut names: Vec<&str> = Vec::new();
    for part in parts(it)? {
        match part {
            Part::Property(name, _) => names.push(name),
            Part::Spread(Expression::Identifier(id)) => {
                names.extend(declared_object(&id.name)?.split('.'));
            }
            Part::Spread(_) | Part::Computed(..) => return None,
        }
    }
    object_names(names)
}

impl Literals<'_> {
    /// Notes the last literal, if a guess is about its objects.
    pub(super) fn note_wanted(&mut self, it: &ObjectExpression<'_>) {
        let Some(names) = self.wanted.names(it).map(str::to_owned) else {
            return;
        };
        let literal = self.forms.len() - 1;
        self.guessed.insert(literal);
        self.by_names.entry(names).or_default().push(literal);
    }
}

impl Walker<'_, '_, '_> {
    /// Has all literals with the same names that a guess is about make objects of one kind.
    pub(super) fn join_wanted(&self) {
        let first = self.context.candidates.len();
        for all in self.literals.by_names.values() {
            let mut left = all.iter().map(|it| first + it);
            let mut left = left.by_ref().filter(|it| !self.dropped[*it]);
            if let Some(one) = left.next() {
                for other in left {
                    self.either(Ty::instance(one), Ty::instance(other));
                }
            }
        }
    }

    /// The kind of the objects whose properties have these names, if they are structs.
    pub(super) fn object_named(&self, names: &str) -> Option<usize> {
        let first = self.context.candidates.len();
        let mut all = self.literals.by_names.get(names)?.iter();
        let one = all.find(|it| !self.dropped[first + **it])?;
        Some(self.kind(first + one))
    }

    /// Whether a literal spreads something of type `ty` that this knows nothing of, in the copy of
    /// a function where a guess is wrong. What the other copy makes at the same place can still be
    /// a struct, so only this literal can't.
    pub(super) fn spreads_unknown(&self, literal: usize, ty: Ty) -> bool {
        let first = self.context.candidates.len();
        let kind = self.kind(first + literal);
        let mut guessed = self.literals.guessed.iter();
        ty.only().is_none()
            && !self.is_guessed(literal)
            && guessed.any(|it| !self.dropped[first + it] && self.kind(first + it) == kind)
    }

    /// Whether a guess is about the objects of a literal.
    pub(super) fn is_guessed(&self, literal: usize) -> bool {
        self.literals.guessed.contains(&literal)
    }
}

/// Adds the modules that such literals and variables link to `linked`.
pub(super) fn link(modules: &[ModuleContext<'_, '_>], wanted: &Wanted, linked: &mut [Vec<usize>]) {
    if wanted.is_empty() {
        return;
    }
    let mut homes: FxHashMap<String, usize> = FxHashMap::default();
    for (place, module) in modules.iter().enumerate() {
        let variables = module.scoping.symbol_names().filter_map(declared_object);
        let variables = variables.map(str::to_owned);
        let literals = module.nodes.iter().filter_map(|it| match it.kind() {
            oxc_ast::AstKind::ObjectExpression(it) => wanted.names(it).map(str::to_owned),
            _ => None,
        });
        for names in variables.chain(literals) {
            let home = *homes.entry(names).or_insert(place);
            if home != place {
                linked[home].push(place);
                linked[place].push(home);
            }
        }
    }
}

//! What objects have to be because of the private names that code uses on them.
//!
//! `it.#name` throws unless `it` is an instance of the class that declares `#name`. So where
//! nothing is known of `it`, the instance can be taken out of the object that stands for it, or
//! there is an error.
//!
//! The same goes for what `new` makes of a value that can only be one of certain classes.

use oxc_ast::ast::{
    AssignmentExpression, AssignmentTarget, Expression, NewExpression, PrivateFieldExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::{node::NodeId, operator::AssignmentOperator};
use rustc_hash::FxHashMap;

use super::{Candidate, Key, ModuleContext, StructId, Ty, Walker};

/// What the lowering needs to take an instance out of any value.
#[derive(Debug, Clone)]
pub struct Claim {
    pub of: StructId,
    /// The numbers of the classes that have the name, if others share the struct.
    pub classes: Option<Vec<usize>>,
    /// The private name, unless this is a `new`.
    pub name: Option<NodeId>,
    /// Whether the use only assigns to it.
    pub is_write: bool,
}

/// A use of a private name of a candidate.
#[derive(Debug, Clone, Copy)]
pub(super) struct Use {
    pub class: usize,
    name: Option<NodeId>,
    is_write: bool,
    /// Whether `?.` precedes the name, which doesn't throw for `undefined`.
    is_optional: bool,
}

impl Use {
    /// The type that the object has to have.
    pub fn ty(self) -> Ty {
        Ty {
            undefined: self.is_optional,
            ..Ty::instance(self.class)
        }
    }
}

/// The uses of private names of candidates, by the module and node of the object.
#[derive(Debug, Default)]
pub struct Uses(FxHashMap<(usize, NodeId), Use>);

impl Uses {
    pub(super) fn find(modules: &[ModuleContext<'_, '_>], candidates: &[Candidate<'_>]) -> Self {
        let mut owners = FxHashMap::default();
        for (class, candidate) in candidates.iter().enumerate() {
            let methods = candidate.methods.iter().map(|(key, _)| key.property());
            for key in methods.chain(candidate.fields.iter().map(|it| it.key)) {
                if let Key::Private(id) = key {
                    owners.insert(id, class);
                }
            }
        }
        let mut all = Self::default();
        for (place, module) in modules.iter().enumerate() {
            let mut finder = Finder {
                module: place,
                private_id: &*module.private_id,
                owners: &owners,
                found: &mut all.0,
            };
            finder.visit_program(module.program);
        }
        all
    }
}

struct Finder<'f> {
    module: usize,
    private_id: super::PrivateIds<'f>,
    /// The candidates that declare each private name.
    owners: &'f FxHashMap<usize, usize>,
    found: &'f mut FxHashMap<(usize, NodeId), Use>,
}

impl Finder<'_> {
    fn add(&mut self, it: &PrivateFieldExpression<'_>, is_write: bool) {
        let is_known = matches!(
            it.object,
            Expression::ThisExpression(_) | Expression::Super(_)
        );
        if is_known {
            return;
        }
        let name = it.field.node_id.get();
        let owner = (self.private_id)(name).and_then(|id| self.owners.get(&id));
        if let Some(&class) = owner {
            let place = (self.module, it.object.node_id());
            self.found.entry(place).or_insert(Use {
                class,
                name: Some(name),
                is_write,
                is_optional: it.optional,
            });
        }
    }
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if it.operator == AssignmentOperator::Assign
            && let AssignmentTarget::PrivateFieldExpression(it) = &it.left
        {
            self.add(it, true);
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        self.add(it, false);
        walk::walk_private_field_expression(self, it);
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// The class that an expression has to give an instance of because code uses a private name
    /// on it, if nothing else says that. `ty` is what is known of it otherwise.
    pub(super) fn claimed(&self, expression: &Expression<'a>, ty: Ty) -> Option<Use> {
        let node = expression.node_id();
        let named = self.context.claims.0.get(&(self.module, node)).copied();
        let claim = named.or_else(|| self.claimed_new(expression))?;
        let families = &self.context.families;
        let is_known = match ty.only() {
            Some(class) if class < self.context.candidates.len() => {
                families.line(class).any(|it| it == claim.class)
            }
            Some(_) => true,
            None => ty == Ty::default() && !self.settled.contains(&(self.module, node)),
        };
        let is_open = !self.dropped[claim.class] && !self.is_boxable(claim.class);
        (is_open && !is_known && self.unclaimed != Some(node)).then_some(claim)
    }

    /// The class whose instances `new` makes, if it gets that as a value.
    fn claimed_new(&self, expression: &Expression<'a>) -> Option<Use> {
        let Expression::NewExpression(it) = expression else {
            return None;
        };
        if self.constructed(it).is_some() {
            return None;
        }
        Some(Use {
            class: self.own_ty(&it.callee).makes?,
            name: None,
            is_write: false,
            is_optional: false,
        })
    }

    /// Whether nothing is known so far to give a value to what `new` constructs, as in
    /// `new (makers.get(name)!)()` before what adds to `makers`.
    pub(super) fn constructs_nothing(&self, it: &NewExpression<'a>) -> bool {
        let callee = self.own_ty(&it.callee);
        (callee.is_nullish() || callee == Ty::default())
            && !self.settled.contains(&(self.module, it.node_id.get()))
    }

    /// Notes the object of a private name if nothing is known to give it a value.
    pub(super) fn note_valueless(&mut self, object: &Expression<'a>) {
        if self.own_ty(object) == Ty::default() {
            self.valueless.insert((self.module, object.node_id()));
        }
    }

    /// Takes those that still have no value for what they have to be, and returns whether there
    /// are any.
    pub(super) fn settle_claims(&mut self) -> bool {
        let valueless = std::mem::take(&mut self.valueless);
        let count = self.settled.len();
        self.settled.extend(valueless);
        self.settled.len() > count
    }

    /// Goes through an expression that has to give an instance of a class.
    pub(super) fn walk_claimed(&mut self, expression: &Expression<'a>, claim: Use) {
        let node = expression.node_id();
        let outer = self.unclaimed.replace(node);
        self.visit_expression(expression);
        self.unclaimed = outer;
        if self.is_checking {
            self.hand_out(Ty::instance(claim.class));
            self.claims.push((self.module, node, claim));
        }
    }

    /// What the lowering needs of a use, if anything makes instances of the class.
    pub(super) fn claim(&self, it: Use, of: StructId, number: impl Fn(usize) -> usize) -> Claim {
        let families = &self.context.families;
        let count = families.members(families.root(it.class)).len();
        let classes: Vec<usize> = families.below(it.class).collect();
        let is_shared = classes.len() < count;
        Claim {
            of,
            classes: is_shared.then(|| classes.into_iter().map(number).collect()),
            name: it.name,
            is_write: it.is_write,
        }
    }
}

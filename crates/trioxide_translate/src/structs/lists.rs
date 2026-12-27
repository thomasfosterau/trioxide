//! Lists that also go where any value can be.
//!
//! Code that doesn't know the kind of a list gets an array that stands for it, so the list keeps
//! its type for all other code. What code does with arrays that it knows nothing of counts for
//! each such list: those that it may give an element of another type stay ordinary arrays, and so
//! do all if the program freezes some that it doesn't know.

use oxc_ast::ast::{CallExpression, Expression, SimpleAssignmentTarget, StaticMemberExpression};
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashSet;

use super::{Assigned, ELEMENTS, Form, Kinds, Slot, Ty, Walker};

/// What code does with arrays of which it doesn't know the kind of list.
#[derive(Debug, Default)]
pub(super) struct UnknownLists {
    /// Whether it changes some.
    are_changed: bool,
    /// Whether that may leave holes.
    have_holes: bool,
    /// Whether it freezes or seals some.
    are_restricted: bool,
    /// What it gives them.
    given: Vec<Ty>,
    /// The callees of calls whose arguments are among those.
    called: FxHashSet<(usize, NodeId)>,
}

impl UnknownLists {
    fn give(&mut self, ty: Ty) {
        if !self.given.contains(&ty) {
            self.given.push(ty);
        }
    }

    pub(super) fn add_all(&mut self, others: &Self) {
        self.are_changed |= others.are_changed;
        self.have_holes |= others.have_holes;
        self.are_restricted |= others.are_restricted;
        for ty in &others.given {
            self.give(*ty);
        }
    }

    /// The same for an assignment of which nothing is known.
    pub(super) fn note_target(&mut self, it: &SimpleAssignmentTarget<'_>) {
        match it {
            SimpleAssignmentTarget::StaticMemberExpression(it) if it.property.name == "length" => {
                self.are_changed = true;
                self.have_holes = true;
            }
            SimpleAssignmentTarget::ComputedMemberExpression(it)
                if !matches!(it.expression, Expression::StringLiteral(_)) =>
            {
                self.are_changed = true;
                self.have_holes = true;
                self.give(Ty::OTHER);
            }
            _ => {}
        }
    }

    /// The same for a use of a member that may be a method of an array.
    pub(super) fn note_member(&mut self, name: &str) {
        self.are_changed |= is_changing(name);
        self.are_restricted |= is_restricting(name);
        if is_adding(name) {
            self.give(Ty::OTHER);
        }
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// Whether instances of a kind of list can be arrays for other code.
    pub(super) fn can_open_list(&self, list: usize) -> bool {
        let kind = self.kind(list);
        let candidates = self.context.candidates.iter().enumerate();
        let mut keepers = candidates.filter(|(_, it)| it.keeps == Some(Form::List));
        // Such an array is an instance of the class.
        !keepers.any(|(class, _)| {
            let kept = self.kept_kind(class);
            kept.is_some_and(|(it, _)| self.kind(it) == kind)
        })
    }

    /// Goes through what code that doesn't know a kind of list could do with it.
    pub(super) fn expose_list(&mut self, kind: usize) {
        let slot = Slot::Element(kind);
        if self.unknown_lists.are_changed {
            self.has_changed |= self.changed.insert((kind, ELEMENTS));
        }
        if self.unknown_lists.have_holes {
            self.join(slot, Ty::UNDEFINED);
        }
        if self.is_checking {
            let ty = self.slot(slot);
            self.hand_out(ty);
            if self.unknown_lists.are_changed {
                self.module = self.literals.modules[kind - self.context.candidates.len()];
                self.element_value(kind, Assigned::Known(super::opened::any_of(ty)));
            }
        }
    }

    /// Whether arrays that stand for these lists can do all that the program may do with them.
    pub(super) fn can_list_stay(&self, kind: usize) -> bool {
        let element = self.canonical(self.slot(Slot::Element(kind)));
        let fits = |ty: &Ty| {
            let ty = self.canonical(*ty);
            (ty.class.is_none() || ty.class == element.class) && element.join(ty) == element
        };
        // Those of any values gain little from being lists.
        !element.others.has(Kinds::UNKNOWN)
            && !self.unknown_lists.are_restricted
            && !self.matches.iter().any(|it| self.kind(*it) == kind)
            && self.unknown_lists.given.iter().all(fits)
    }

    fn is_unknown_list(&self, it: &Expression<'a>) -> bool {
        self.is_unknown_object(it) && self.ty(it).others.has(Kinds::FACE)
    }

    /// Whether this can be a list whose kind is known. If its object isn't gone through as one, its
    /// array is used.
    fn is_known_list(&self, it: &Expression<'a>) -> bool {
        let class = self.ty(it).class;
        class.is_some_and(|it| self.form(it) == Form::List)
    }

    /// Notes what a call may give an array that this doesn't know.
    pub(super) fn note_list_call(&mut self, it: &CallExpression<'a>) {
        if !self.is_checking {
            return;
        }
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return;
        };
        let first = match member.property.name.as_str() {
            "push" | "unshift" | "fill" => 0,
            "splice" => 2,
            _ => return,
        };
        // Nothing else knows `list.push?.(element)`.
        let is_unknown = self.is_unknown_list(&member.object)
            || it.optional && self.is_known_list(&member.object);
        if !is_unknown || it.arguments.iter().any(oxc_ast::ast::Argument::is_spread) {
            return;
        }
        let is_fill = member.property.name == "fill";
        let count = if is_fill { 1 } else { usize::MAX };
        for argument in it.arguments.iter().skip(first).take(count) {
            if let Some(argument) = argument.as_expression() {
                let ty = self.ty(argument);
                self.unknown_lists.give(ty);
            }
        }
        let callee = (self.module, member.node_id.get());
        self.unknown_lists.called.insert(callee);
    }

    /// Notes a use of a member of what may be such an array.
    pub(super) fn note_list_member(&mut self, it: &StaticMemberExpression<'a>) {
        let name = it.property.name.as_str();
        let is_list = || self.is_unknown_list(&it.object) || self.is_known_list(&it.object);
        if !is_changing(name) || !is_list() {
            return;
        }
        self.has_changed |= !std::mem::replace(&mut self.unknown_lists.are_changed, true);
        let place = (self.module, it.node_id.get());
        if self.is_checking && is_adding(name) && !self.unknown_lists.called.contains(&place) {
            self.unknown_lists.give(Ty::OTHER);
        }
    }

    /// Notes an assignment to what may be an element or the length of such an array.
    pub(super) fn note_element_target(&mut self, it: &SimpleAssignmentTarget<'a>, given: Ty) {
        let is_element = match it {
            SimpleAssignmentTarget::StaticMemberExpression(it) => {
                if it.property.name != "length" || !self.is_unknown_list(&it.object) {
                    return;
                }
                false
            }
            SimpleAssignmentTarget::ComputedMemberExpression(it) => {
                if !self.may_be_index(it) {
                    return;
                }
                true
            }
            _ => return,
        };
        self.note_holes();
        if is_element && self.is_checking {
            self.unknown_lists.give(given);
        }
    }

    /// Notes that `delete` removes something.
    pub(super) fn note_element_deleted(&mut self, it: &Expression<'a>) {
        if let Expression::ComputedMemberExpression(it) = it
            && self.may_be_index(it)
        {
            self.note_holes();
        }
    }

    /// Whether `object[key]` can be an element of an array that this doesn't know.
    fn may_be_index(&self, it: &oxc_ast::ast::ComputedMemberExpression<'a>) -> bool {
        let is_named = matches!(it.expression, Expression::StringLiteral(_))
            || matches!(
                self.reached(it),
                Some(trioxide_types::Written::Named(_) | trioxide_types::Written::Dictionary(_))
            );
        !is_named && self.ty(&it.expression) != Ty::default() && self.is_unknown_list(&it.object)
    }

    fn note_holes(&mut self) {
        let lists = &mut self.unknown_lists;
        self.has_changed |= !(lists.are_changed && lists.have_holes);
        lists.are_changed = true;
        lists.have_holes = true;
    }

    /// Notes that a function of `Object` makes properties of `object` read-only, or says which it
    /// has. Returns whether that is possible, which it isn't for a list.
    pub(super) fn note_restricted(&mut self, function: &str, object: &Expression<'a>) -> bool {
        if is_restricting(function) && self.is_unknown_list(object) {
            self.unknown_lists.are_restricted = true;
        }
        let class = self.ty(object).class;
        let list = class.filter(|it| self.form(*it) == Form::List);
        self.drop_class(list);
        list.is_none()
    }
}

/// Whether this is the name of a method that changes its array.
fn is_changing(name: &str) -> bool {
    is_adding(name) || matches!(name, "copyWithin" | "pop" | "reverse" | "shift" | "sort")
}

/// Whether that gives the array elements that it didn't have.
fn is_adding(name: &str) -> bool {
    matches!(name, "fill" | "push" | "splice" | "unshift")
}

/// Whether this is the name of a function that keeps an object from changing.
fn is_restricting(name: &str) -> bool {
    matches!(name, "freeze" | "preventExtensions" | "seal")
}

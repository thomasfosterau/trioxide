//! Promises that programs keep in variables, fields and lists, or return.
//!
//! An async function makes a promise for each call, like a literal makes an object. All promises
//! that end up in the same place are of one kind. If the program only awaits them, and compares
//! them, then they need no objects: a `js::Promised` has what the function returned. The one field
//! of the kind stands for that.

use oxc_ast::ast::{CallExpression, Expression, IdentifierReference};
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;

use super::{
    Assigned, Form, FunctionPlace, Kinds, Literals, Slot, StructId, Structs, Ty, Walker,
    given_to_all,
};
use crate::analysis::{Direct, Type};

/// Which field stands for what the promises are for.
const RESULT: usize = 0;

/// A call of a function of `Promise` whose promise may need no object.
#[derive(Clone, Copy)]
pub enum MadePromise<'e, 'a> {
    /// `Promise.all(list)`, unless the list is written there.
    All(&'e Expression<'a>),
    /// `Promise.resolve(value)`.
    Resolved(Option<&'e Expression<'a>>),
}

impl<'e, 'a> MadePromise<'e, 'a> {
    /// The same with the `Promise`. If that is a variable, then this is no such thing.
    pub fn of(it: &'e CallExpression<'a>) -> Option<(&'e IdentifierReference<'a>, Self)> {
        if let Some((promise, list)) = given_to_all(it) {
            return Some((promise, Self::All(list)));
        }
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let Expression::Identifier(promise) = &member.object else {
            return None;
        };
        let is_resolve = !it.optional
            && !member.optional
            && promise.name == "Promise"
            && member.property.name == "resolve";
        let value = match &it.arguments[..] {
            [] => None,
            [value] => Some(value.as_expression()?),
            _ => return None,
        };
        is_resolve.then_some((promise, Self::Resolved(value)))
    }
}

impl<'a> Literals<'a> {
    /// Numbers the promise that a call of a function of `Promise` makes, and the list that it is
    /// for.
    pub(super) fn add_made_promise(&mut self, it: &CallExpression<'a>) {
        let node = it.node_id.get();
        let Some((_, made)) = MadePromise::of(it) else {
            return;
        };
        if matches!(made, MadePromise::All(_)) {
            self.add(node, Form::List);
        }
        let place = (self.module, node);
        self.made_promises.insert(place, self.forms.len());
        self.add_part(Form::Promise);
    }

    /// Numbers the promises of the module's functions, unless they are.
    pub(super) fn add_promises(&mut self, direct: &FxHashMap<NodeId, Direct>) {
        let makers = direct
            .iter()
            .filter(|(_, it)| it.gives_promise() || it.forwards().is_some());
        let mut makers: Vec<NodeId> = makers.map(|(id, _)| *id).collect();
        makers.sort_unstable();
        for function in makers {
            let place = (self.module, function);
            if !self.promises.contains_key(&place) {
                self.promises.insert(place, self.forms.len());
                self.add_part(Form::Promise);
                if let Some(literal) = self.by_node.get(&place) {
                    self.promise_of.insert(*literal, self.forms.len() - 1);
                }
            }
        }
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// The kind of the promises that a literal stands for, if they need no objects.
    pub(super) fn promise_kind(&self, literal: Option<&usize>) -> Option<usize> {
        let promise = literal? + self.context.candidates.len();
        (!self.dropped[promise]).then(|| self.kind(promise))
    }

    /// The same for those that a kind of function returns.
    fn promise_from(&self, kind: usize) -> Option<usize> {
        let function = self.kind(kind) - self.context.candidates.len();
        self.promise_kind(self.literals.promise_of.get(&function))
    }

    /// The kind of the promise that a call makes.
    pub(super) fn promise_of(&self, it: &CallExpression<'a>) -> Option<usize> {
        if let Some(function) = self.async_function(it) {
            return self.promise_kind(self.literals.promises.get(&function));
        }
        let kind = self
            .called_kind(it)
            .filter(|_| self.methods(it).is_none() && self.function(it).is_none())?;
        self.promise_from(kind).filter(|_| self.settles(kind))
    }

    /// The only function that a call can run, if that returns promises.
    fn async_function(&self, it: &CallExpression<'a>) -> Option<FunctionPlace> {
        let functions = self.async_functions(it)?;
        match functions[..] {
            [function] if !self.is_dispatched(it) => Some(function),
            _ => None,
        }
    }

    /// Goes through a call that makes a promise of a kind.
    pub(super) fn walk_promise(&mut self, it: &CallExpression<'a>, kind: usize) {
        if let Some(function) = self.async_function(it) {
            self.give_promise(kind, function);
        }
        if self.is_checking {
            self.evaluated.push(kind);
            self.promised.push(((self.module, it.node_id.get()), kind));
        }
    }

    /// Notes what a function returns that makes promises of a kind.
    fn give_promise(&mut self, kind: usize, function: FunctionPlace) {
        let result = Self::awaited_result(self.slot(Slot::Result(function)));
        if self.is_checking && result.class.is_some_and(|it| self.has_then(it)) {
            self.drop_class(result.class);
        }
        let slot = Slot::Field(self.kind(kind), RESULT);
        self.join(slot, result);
        self.check_fits(result, slot, true);
        if self.is_checking {
            let (kind, value) = (self.kind(kind), Assigned::Result(function.1));
            self.values.push((function.0, kind, RESULT, value));
            self.evaluated.push(kind);
        }
    }

    /// The same for a function that is a value, of a kind that returns promises.
    pub(super) fn give_promise_of(&mut self, kind: usize, function: FunctionPlace) {
        let own = self.promise_kind(self.literals.promises.get(&function));
        if let (Some(own), Some(all)) = (own, self.promise_from(kind)) {
            // All that a call can make are of one kind.
            self.either(Ty::instance(own), Ty::instance(all));
            self.give_promise(self.kind(own), function);
        }
    }

    /// The kind of the promise that a call of a function of `Promise` makes, and what that is for,
    /// if it needs no object. Both are nothing if the types of what it gets aren't known yet.
    fn made_promise(&self, it: &CallExpression<'a>) -> Option<(Option<usize>, Ty)> {
        let (promise, made) = MadePromise::of(it)?;
        let place = (self.module, it.node_id.get());
        let kind = self.promise_kind(self.literals.made_promises.get(&place))?;
        if self.context.changes.promises || self.symbol(promise).is_some() {
            return None;
        }
        let given = match made {
            MadePromise::All(list) => self.ty(list),
            MadePromise::Resolved(value) => value.map_or(Ty::UNDEFINED, |it| self.ty(it)),
        };
        if given == Ty::default() {
            return Some((None, given));
        }
        let result = match made {
            MadePromise::All(_) => {
                let is_list = !given.undefined && !given.null;
                let list = given
                    .only()
                    .filter(|it| is_list && self.form(*it) == Form::List)?;
                let element = self.slot(Slot::Element(list));
                if element == Ty::default() {
                    return Some((None, element));
                }
                if element.null {
                    return None;
                }
                self.awaited_promise(element)?;
                let list = self.made(it.node_id.get());
                list.map_or(Ty::OTHER, Ty::instance)
            }
            MadePromise::Resolved(_) => {
                let is_plain = !given.others.has(Kinds::UNKNOWN) && !given.is_mixed;
                let is_known = given.class.is_none_or(|it| !self.has_then(it));
                (is_plain && is_known).then_some(given)?
            }
        };
        Some((Some(kind), result))
    }

    /// The type of such a call.
    pub(super) fn ty_of_made_promise(&self, it: &CallExpression<'a>) -> Option<Ty> {
        let (kind, _) = self.made_promise(it)?;
        Some(kind.map_or(Ty::default(), Ty::instance))
    }

    /// Goes through such a call, if this is one.
    pub(super) fn walk_made_promise(&mut self, it: &CallExpression<'a>) -> bool {
        let Some((Some(kind), result)) = self.made_promise(it) else {
            return false;
        };
        let slot = Slot::Field(kind, RESULT);
        match MadePromise::of(it) {
            Some((_, MadePromise::All(given))) => {
                let list = self.ty(given).only();
                let element =
                    list.and_then(|it| self.awaited_promise(self.slot(Slot::Element(it))));
                let element = element.unwrap_or(Ty::OTHER);
                self.walk(given);
                self.listed.extend(list);
                if let Some(made) = self.made(it.node_id.get()) {
                    self.join(Slot::Element(made), element);
                    let made = self.kind(made);
                    self.check_fits(element, Slot::Element(made), true);
                    if self.is_checking {
                        self.check_items(made);
                    }
                } else if self.is_checking {
                    self.hand_out(element);
                }
                self.join(slot, result);
                self.check_fits(result, slot, true);
                self.value(kind, RESULT, Assigned::Known(Type::Any));
            }
            Some((_, MadePromise::Resolved(Some(value)))) => self.flow(value, slot),
            _ => {
                self.join(slot, Ty::UNDEFINED);
                self.value(kind, RESULT, Assigned::Undefined);
            }
        }
        if self.is_checking {
            let kind = self.kind(kind);
            self.evaluated.push(kind);
            self.promised.push(((self.module, it.node_id.get()), kind));
        }
        true
    }

    /// What awaiting something gives that is a promise for a value of type `ty`.
    pub(super) fn awaited_result(mut ty: Ty) -> Ty {
        if ty.others.has(Kinds::UNKNOWN) {
            // Awaiting it can give something else.
            ty.others = Kinds::ANY;
        }
        ty
    }

    /// What awaiting something of type `ty` gives, if that is a promise of a kind or nullish.
    pub(super) fn awaited_promise(&self, ty: Ty) -> Option<Ty> {
        let kind = ty.only().filter(|it| self.form(*it) == Form::Promise)?;
        let result = self.slot(Slot::Field(self.kind(kind), RESULT));
        if !ty.undefined && !ty.null || result == Ty::default() {
            return Some(result);
        }
        Some(match result.only() {
            Some(_) => Ty {
                undefined: result.undefined || ty.undefined,
                null: result.null || ty.null,
                ..result
            },
            None => Ty {
                class: result.class,
                ..Ty::OTHER
            },
        })
    }

    /// Goes through something that is awaited, of which that is known.
    pub(super) fn walk_promised(&mut self, it: &Expression<'a>, result: Ty) {
        self.walk(it);
        if self.is_checking && result.class.is_some() && self.kept(result).is_none() {
            // It is one of several things, or nothing.
            self.drop_class(self.ty(it).class);
        }
    }

    /// Has the promises that nothing settles be for nothing.
    pub(super) fn fill_promises(&mut self) {
        let first = self.context.candidates.len();
        for literal in first..self.dropped.len() {
            let slot = Slot::Field(self.kind(literal), RESULT);
            if self.form(literal) == Form::Promise
                && !self.dropped[literal]
                && self.slot(slot) == Ty::default()
            {
                self.join(slot, Ty::UNDEFINED);
            }
        }
    }

    /// Adds to `found` which calls make promises that need no object.
    pub(super) fn finish_promises(
        &self,
        ids: &FxHashMap<usize, StructId>,
        found: &mut [(Structs, super::FieldValues<'a>)],
    ) {
        for ((module, call), kind) in &self.promised {
            if let Some(id) = ids.get(&self.kind(*kind)) {
                found[*module].0.promises.insert(*call, *id);
            }
        }
    }
}

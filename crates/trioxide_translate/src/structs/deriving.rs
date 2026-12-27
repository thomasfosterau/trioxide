//! `promise.then(…)`, `catch(…)` and `finally(…)` of promises that need no object.
//!
//! What such a call returns is a promise of a kind of its own, for what the function returns. The
//! function is a value of a kind like all others, wherever it is written.

use oxc_ast::ast::{CallExpression, Expression};
use oxc_ast_visit::Visit as _;
use rustc_hash::FxHashMap;

use super::{
    Assigned, FieldValues, Form, InstanceType, Kinds, Literals, Slot, StructId, Structs, Ty,
    Walker,
    functions::{THIS, parameter_field},
};
use crate::analysis::Type;

/// Which field of a kind of promise stands for what those are for, and which of a kind of function
/// for what that returns.
const RESULT: usize = 0;

/// The methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deriving {
    Then,
    Catch,
    Finally,
}

/// The parts of such a call.
#[derive(Clone, Copy)]
pub struct Derives<'e, 'a> {
    pub method: Deriving,
    pub promise: &'e Expression<'a>,
    /// What handles the value of the promise, or runs anyway.
    pub on_fulfilled: Option<&'e Expression<'a>>,
    pub on_rejected: Option<&'e Expression<'a>>,
}

impl<'e, 'a> Derives<'e, 'a> {
    /// The parts, if this can be such a call.
    pub fn of(it: &'e CallExpression<'a>) -> Option<Self> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        if it.optional || member.optional || matches!(member.object, Expression::Super(_)) {
            return None;
        }
        let method = match member.property.name.as_str() {
            "then" => Deriving::Then,
            "catch" => Deriving::Catch,
            "finally" => Deriving::Finally,
            _ => return None,
        };
        let (first, second) = match &it.arguments[..] {
            [first] => (first.as_expression()?, None),
            [first, second] if method == Deriving::Then => {
                (first.as_expression()?, Some(second.as_expression()?))
            }
            _ => return None,
        };
        let (on_fulfilled, on_rejected) = match method {
            Deriving::Catch => (None, Some(first)),
            _ => (Some(first), second),
        };
        Some(Self {
            method,
            promise: &member.object,
            on_fulfilled,
            on_rejected,
        })
    }

    fn functions(self) -> impl Iterator<Item = &'e Expression<'a>> {
        self.on_fulfilled.into_iter().chain(self.on_rejected)
    }
}

/// The kinds of the promises and functions of such a call in the walk, or their structs.
#[derive(Debug, Clone, Copy)]
pub struct Derived<T = StructId> {
    pub from: T,
    pub to: T,
    pub on_fulfilled: Option<Handler<T>>,
    pub on_rejected: Option<Handler<T>>,
}

/// What such a call gets as a function.
#[derive(Debug, Clone, Copy)]
pub enum Handler<T> {
    /// A function of a kind.
    Known(T),
    /// Any value.
    Any,
}

impl<T: Copy> Handler<T> {
    fn map<U>(self, of: impl Fn(T) -> U) -> Handler<U> {
        match self {
            Self::Known(it) => Handler::Known(of(it)),
            Self::Any => Handler::Any,
        }
    }

    pub fn known(self) -> Option<T> {
        match self {
            Self::Known(it) => Some(it),
            Self::Any => None,
        }
    }
}

impl<T: Copy> Derived<T> {
    fn map<U>(self, of: impl Fn(T) -> U) -> Derived<U> {
        Derived {
            from: of(self.from),
            to: of(self.to),
            on_fulfilled: self.on_fulfilled.map(|it| it.map(&of)),
            on_rejected: self.on_rejected.map(|it| it.map(&of)),
        }
    }
}

/// What is known of such a call.
enum Known {
    /// The types of its parts aren't known yet.
    Nothing,
    Kinds(Derived<usize>),
}

/// A field that gets what another one has: the module, and the kinds with their fields.
pub(super) type Passing = (usize, (usize, usize), (usize, usize));

impl<'a> Literals<'a> {
    /// Numbers the promise that such a call returns.
    pub(super) fn add_derived(&mut self, it: &CallExpression<'a>) {
        if Derives::of(it).is_some() {
            let place = (self.module, it.node_id.get());
            self.derived.insert(place, self.forms.len());
            self.add_part(Form::Promise);
        }
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// The kinds of the parts of such a call, if none of them needs an object.
    fn derived(&self, it: &CallExpression<'a>) -> Option<Known> {
        let parts = Derives::of(it)?;
        let place = (self.module, it.node_id.get());
        let to = self.promise_kind(self.literals.derived.get(&place))?;
        if self.context.changes.promises {
            return None;
        }
        let promise = self.ty(parts.promise);
        let handler = |it: Option<&Expression<'a>>| {
            let Some(it) = it else {
                return Some(None);
            };
            let ty = self.ty(it);
            if ty == Ty::default() {
                return None;
            }
            let is_function = !ty.undefined && !ty.null;
            let kind = ty
                .only()
                .filter(|it| is_function && self.form(*it) == Form::Function);
            Some(Some(
                kind.map_or(Handler::Any, |it| Handler::Known(self.kind(it))),
            ))
        };
        if promise == Ty::default() {
            return Some(Known::Nothing);
        }
        let from = promise.only().filter(|_| self.is_promise(promise))?;
        let (Some(on_fulfilled), Some(on_rejected)) =
            (handler(parts.on_fulfilled), handler(parts.on_rejected))
        else {
            return Some(Known::Nothing);
        };
        let derived = Derived {
            from: self.kind(from),
            to,
            on_fulfilled,
            on_rejected,
        };
        let is_last = parts.method == Deriving::Finally;
        let functions = derived.on_fulfilled.into_iter().chain(derived.on_rejected);
        for function in functions {
            let Some(kind) = function.known() else {
                if is_last {
                    return None;
                }
                continue;
            };
            let returned = self.returned_by(kind);
            let is_known = if self.settles(kind) {
                true
            } else if is_last {
                // It would wait for anything that can be a promise.
                let is_plain = returned.class.is_none() && !returned.others.has(Kinds::UNKNOWN);
                let is_nullish = returned.undefined || returned.null;
                is_plain || !is_nullish && self.is_promise(returned)
            } else {
                // Nor can it be sometimes a promise.
                let class = returned.class;
                class.is_none_or(|it| self.form(it) != Form::Promise) || self.is_promise(returned)
            };
            if !is_known {
                return None;
            }
        }
        Some(Known::Kinds(derived))
    }

    /// Whether something is always a promise of a kind or nullish.
    fn is_promise(&self, ty: Ty) -> bool {
        ty.only().is_some_and(|it| self.form(it) == Form::Promise)
    }

    /// The type of such a call.
    pub(super) fn ty_of_derived(&self, it: &CallExpression<'a>) -> Option<Ty> {
        Some(match self.derived(it)? {
            Known::Nothing => Ty::default(),
            Known::Kinds(derived) => Ty::instance(derived.to),
        })
    }

    /// Goes through such a call, if this is one.
    pub(super) fn walk_derived(&mut self, it: &CallExpression<'a>) -> bool {
        let (Some(parts), Some(known)) = (Derives::of(it), self.derived(it)) else {
            return false;
        };
        let derived = match known {
            Known::Kinds(derived) => derived,
            Known::Nothing if self.is_checking => return false,
            Known::Nothing => {
                self.walk(parts.promise);
                parts.functions().for_each(|it| self.walk(it));
                return true;
            }
        };
        self.walk(parts.promise);
        let handlers = derived.on_fulfilled.into_iter().chain(derived.on_rejected);
        for (function, handler) in parts.functions().zip(handlers) {
            match handler {
                Handler::Known(_) => self.walk(function),
                Handler::Any => self.visit_expression(function),
            }
        }
        let result = (derived.from, RESULT);
        let to = (derived.to, RESULT);
        if let Some(function) = derived.on_fulfilled {
            let given = (parts.method == Deriving::Then).then_some(result);
            match function {
                Handler::Known(function) => {
                    self.pass_outcome(function, given.ok_or(Ty::UNDEFINED));
                }
                Handler::Any if self.is_checking => {
                    self.hand_out(self.slot(Slot::Field(self.kind(derived.from), RESULT)));
                }
                Handler::Any => {}
            }
        }
        if let Some(Handler::Known(function)) = derived.on_rejected {
            self.pass_outcome(function, Err(Ty::OTHER));
        }
        if parts.method == Deriving::Finally {
            self.pass_field(result, to);
        } else {
            for function in derived.on_fulfilled.into_iter().chain(derived.on_rejected) {
                let Handler::Known(function) = function else {
                    let slot = Slot::Field(self.kind(to.0), RESULT);
                    self.join(slot, Ty::OTHER);
                    self.value(self.kind(to.0), RESULT, Assigned::Known(Type::Any));
                    continue;
                };
                let returned = self.returned_by(function);
                let promise = returned
                    .class
                    .filter(|_| !self.settles(function) && self.is_promise(returned));
                self.pass_field((promise.unwrap_or(function), RESULT), to);
                if promise.is_some() && (returned.undefined || returned.null) {
                    let ty = self.awaited_promise(returned).unwrap_or(Ty::OTHER);
                    let slot = Slot::Field(self.kind(to.0), RESULT);
                    self.join(slot, ty);
                    self.check_fits(ty, slot, true);
                    if ty.class.is_none() {
                        self.value(self.kind(to.0), RESULT, Assigned::Known(Type::Any));
                    }
                }
            }
            if parts.method == Deriving::Catch {
                self.pass_field(result, to);
            }
        }
        if self.is_checking {
            let derived = derived.map(|it| self.kind(it));
            self.evaluated.push(derived.to);
            self.derived
                .push(((self.module, it.node_id.get()), derived));
        }
        true
    }

    /// Goes through the call of a function that gets `given`: what is in a field of a kind, or
    /// something of a type.
    fn pass_outcome(&mut self, function: usize, given: Result<(usize, usize), Ty>) {
        self.note_known_kind(function);
        self.note_kind_called(function);
        if self.uses_this(function) {
            self.join(Slot::Field(self.kind(function), THIS), Ty::OTHER);
        }
        for index in 0..self.parameter_count(self.kind(function)) {
            match given {
                Ok(from) if index == 0 => {
                    self.pass_field(from, (function, parameter_field(index)));
                }
                Err(ty) if index == 0 => self.pass_known(function, index, ty),
                _ => self.pass_known(function, index, Ty::UNDEFINED),
            }
        }
    }

    /// What is in a field of a kind goes to one of another kind, unless it is a promise that this
    /// waits for.
    pub(super) fn pass_field(&mut self, from: (usize, usize), to: (usize, usize)) {
        let given = self.slot(Slot::Field(self.kind(from.0), from.1));
        let given = Self::awaited_result(given);
        if self.is_checking && given.class.is_some_and(|it| self.has_then(it)) {
            self.drop_class(given.class);
        }
        let slot = Slot::Field(self.kind(to.0), to.1);
        self.join(slot, given);
        self.check_fits(given, slot, true);
        if self.is_checking {
            self.passing.push((self.module, from, to));
        }
    }

    /// Adds these calls to `found`, and what goes from one field to another. The promises that
    /// functions wait for hold them.
    pub(super) fn finish_derived(
        &self,
        ids: &FxHashMap<usize, StructId>,
        all: &mut [super::Struct],
        found: &mut [(Structs, FieldValues<'a>)],
    ) {
        let id = |kind: usize| ids[&self.kind(kind)];
        for ((module, node), derived) in &self.derived {
            let derived = derived.map(id);
            let functions = derived.on_fulfilled.into_iter().chain(derived.on_rejected);
            for function in functions.filter_map(Handler::known) {
                all[function.0].is_captured = true;
            }
            found[*module].0.derived.insert(*node, derived);
        }
        for &(module, from, to) in &self.passing {
            let given = Assigned::Field(id(from.0), from.1);
            found[module].1.push((id(to.0), to.1, given));
        }
    }
}

/// The promise without an object that a kind of function returns, if it does.
pub fn returns_promise(all: &[super::Struct], of: StructId) -> Option<InstanceType> {
    match all[of.0].fields[RESULT].ty {
        Type::Instance(ty) if all[ty.of.0].form == Form::Promise => Some(ty),
        _ => None,
    }
}

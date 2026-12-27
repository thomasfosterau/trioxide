//! `new Promise((resolve, reject) => …)` where the promise and the functions that settle it need no
//! objects.
//!
//! Each such expression makes three things: a promise, and two functions that programs often keep
//! somewhere until they know what the promise is for, as queues and batching loaders do. So the
//! functions are of kinds like all others that are values. What the program calls `resolve` with is
//! what the promise is for.

use oxc_ast::ast::NewExpression;
use rustc_hash::FxHashMap;

use super::{
    Assigned, FieldValues, Form, Literals, Slot, StructId, Structs, Ty, Walker, executor,
    functions::parameter_field,
};
use crate::analysis::{Direct, Type};

/// Which field of a kind of promise stands for what those are for, and which of a kind of function
/// for what that returns.
const RESULT: usize = 0;

/// What a `new Promise(…)` makes: literals and their kinds in the walk, or structs.
#[derive(Debug, Clone, Copy)]
pub struct Settler<T = StructId> {
    pub promise: T,
    pub resolve: T,
    pub reject: T,
}

impl<T: Copy> Settler<T> {
    fn all(self) -> [T; 3] {
        [self.promise, self.resolve, self.reject]
    }

    fn map<U>(self, of: impl Fn(T) -> U) -> Settler<U> {
        Settler {
            promise: of(self.promise),
            resolve: of(self.resolve),
            reject: of(self.reject),
        }
    }
}

impl<'a> Literals<'a> {
    /// Numbers what a `new Promise(…)` makes.
    pub(super) fn add_settler(&mut self, it: &NewExpression<'a>) {
        if executor(it).is_none() {
            return;
        }
        let [promise, resolve, reject] =
            [Form::Promise, Form::Function, Form::Function].map(|form| {
                self.add_part(form);
                if form == Form::Function
                    && let Some(last) = self.counts.last_mut()
                {
                    *last = 1;
                }
                self.forms.len() - 1
            });
        let settler = Settler {
            promise,
            resolve,
            reject,
        };
        self.settlers
            .insert((self.module, it.node_id.get()), settler);
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// The literals for what a `new Promise(…)` makes, if its function needs no object.
    fn settler_literals(&self, it: &NewExpression<'a>) -> Option<Settler<usize>> {
        let (promise, callback) = executor(it)?;
        let place = (self.module, it.node_id.get());
        let settler = self.literals.settlers.get(&place)?;
        let function = self.direct((self.module, callback.function.node_id()));
        let is_known = function.is_some_and(Direct::is_callback)
            && self.symbol(promise).is_none()
            && !self.context.changes.promises;
        let first = self.context.candidates.len();
        is_known.then(|| settler.map(|it| first + it))
    }

    /// Their kinds, if none of these needs an object.
    pub(super) fn settler(&self, it: &NewExpression<'a>) -> Option<Settler<usize>> {
        let settler = self.settler_literals(it)?;
        let is_known = settler.all().iter().all(|it| !self.dropped[*it]);
        is_known.then(|| settler.map(|it| self.kind(it)))
    }

    /// Whether the program has promises without objects. Functions that wait for one are part of
    /// what it leads to, with all that they hold.
    pub(super) fn has_promises(&self) -> bool {
        !self.promised.is_empty() || !self.settlers.is_empty()
    }

    /// Goes through a `new Promise(…)`, if these need no objects.
    pub(super) fn walk_settler(&mut self, it: &NewExpression<'a>) -> bool {
        let Some(settler) = self.settler(it) else {
            if self.is_checking
                && let Some(literals) = self.settler_literals(it)
            {
                // Then none of them can do without.
                for literal in literals.all() {
                    self.has_dropped |= !std::mem::replace(&mut self.dropped[literal], true);
                }
            }
            return false;
        };
        let Some((_, callback)) = executor(it) else {
            return false;
        };
        let functions = [settler.resolve, settler.reject];
        self.give(callback.function.node_id(), &functions.map(Ty::instance));
        self.enter_callback(callback.function, callback.method);
        for function in functions {
            let kind = self.kind(function);
            let returns = Slot::Field(kind, RESULT);
            self.join(returns, Ty::UNDEFINED);
            self.check_fits(Ty::UNDEFINED, returns, true);
            self.value(kind, RESULT, Assigned::Undefined);
        }
        let reason = Slot::Field(self.kind(settler.reject), parameter_field(0));
        self.join(reason, Ty::OTHER);
        self.value(
            self.kind(settler.reject),
            parameter_field(0),
            Assigned::Known(Type::Any),
        );
        let given = Slot::Field(self.kind(settler.resolve), parameter_field(0));
        let given = Self::awaited_result(self.slot(given));
        if self.is_checking && given.class.is_some_and(|it| self.has_then(it)) {
            self.drop_class(given.class);
        }
        let result = Slot::Field(self.kind(settler.promise), RESULT);
        self.join(result, given);
        self.check_fits(given, result, true);
        if self.is_checking {
            let settler = settler.map(|it| self.kind(it));
            self.evaluated.extend(settler.all());
            self.settlers
                .push(((self.module, it.node_id.get()), settler));
        }
        true
    }

    /// Adds these to `found`.
    pub(super) fn finish_settlers(
        &self,
        ids: &FxHashMap<usize, StructId>,
        found: &mut [(Structs, FieldValues<'a>)],
    ) {
        for ((module, node), settler) in &self.settlers {
            let settler = settler.map(|it| ids[&self.kind(it)]);
            let (structs, values) = &mut found[*module];
            structs.settlers.insert(*node, settler);
            let given = Assigned::Field(settler.resolve, parameter_field(0));
            values.push((settler.promise, RESULT, given));
        }
    }
}

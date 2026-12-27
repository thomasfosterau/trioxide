//! Functions that the program knows nothing of, where it only calls what it is given.
//!
//! A parameter that is [only called](super::ModuleContext::only_called) can get functions of a
//! kind and, from other code, any value. The latter become functions of the kind, whose code calls
//! the value. What isn't callable becomes `null` or `undefined`, for which a call throws the same
//! error. Such a function returns any value, and is passed all arguments that a call has.

use oxc_ast::ast::{Argument, CallExpression, Expression};

use super::{Assigned, Form, Kinds, Slot, Ty, Variable, Walker, functions::parameter_field};
use crate::analysis::Type;

/// Which field stands for what the functions return.
const RETURNS: usize = 0;

impl<'a> Walker<'_, '_, 'a> {
    /// The kind of function that a parameter holds which other values go to too, if those become
    /// functions of the kind.
    pub(super) fn foreign_kind(&self, slot: Slot, ty: Ty) -> Option<usize> {
        let Slot::Variable(variable) = slot else {
            return None;
        };
        let kind = ty.class.filter(|_| ty.has_others())?;
        (self.form(kind) == Form::Function
            && self.is_only_called(variable)
            && !self.narrowed.inexact.contains(&variable))
        .then_some(kind)
    }

    fn is_only_called(&self, (module, symbol): Variable) -> bool {
        self.context.modules[module].only_called.contains(&symbol)
    }

    /// The type of what a slot holds that values of a type go to.
    pub(super) fn converted(&self, slot: Slot, ty: Ty) -> Ty {
        if self.foreign_kind(slot, ty).is_none() {
            return ty;
        }
        Ty {
            undefined: true,
            null: true,
            makes: None,
            others: Kinds::NONE,
            ..ty
        }
    }

    /// Notes a parameter that such values go to.
    pub(super) fn note_foreign(&mut self, slot: Slot, ty: Ty) {
        if let Slot::Variable(variable) = slot
            && self.foreign_kind(slot, ty).is_some()
        {
            self.foreign.insert(variable);
        }
    }

    /// The parameters that hold such functions, with their kinds.
    pub(super) fn foreign(&self) -> Vec<(Variable, usize)> {
        let found = self.foreign.iter().filter_map(|variable| {
            let slot = Slot::Variable(*variable);
            Some((*variable, self.foreign_kind(slot, self.unconverted(slot))?))
        });
        found.collect()
    }

    /// Notes that `expression`, the function of a kind, is used as a value. If something unknown
    /// may have become that function, it has to stay what it is.
    pub(super) fn keep_foreign(&mut self, expression: &Expression<'a>) {
        if self.is_checking
            && let Expression::Identifier(id) = expression.get_inner_expression()
            && let Some(variable) = self.symbol(id)
            && self.foreign().iter().any(|it| it.0 == variable)
        {
            if self.is_idle(expression) {
                self.idle.parameters.push(variable);
            } else {
                self.inexact.insert(variable);
            }
        }
    }

    /// Whether this is an argument of a call that nothing is known to run.
    pub(super) fn is_idle(&self, expression: &Expression<'a>) -> bool {
        let node = (self.module, expression.node_id());
        self.idle.arguments.contains(&node)
    }

    /// Notes the arguments of a call on something that has no value yet.
    pub(super) fn note_idle(&mut self, it: &CallExpression<'a>) {
        if self.is_checking
            && let Expression::StaticMemberExpression(member) = &it.callee
            && self.ty(&member.object) == Ty::default()
        {
            let arguments = it.arguments.iter().filter_map(Argument::as_expression);
            let nodes = arguments.map(|it| (self.module, it.node_id()));
            self.idle.arguments.extend(nodes);
        }
    }

    /// Goes through what the functions do that the program knows nothing of: return any value, and
    /// anything with their arguments.
    pub(super) fn walk_foreign(&mut self) {
        let mut kinds: Vec<usize> = self.foreign().into_iter().map(|it| it.1).collect();
        kinds.sort_unstable();
        kinds.dedup();
        for kind in kinds {
            self.join(Slot::Field(kind, RETURNS), Ty::OTHER);
            let kind = self.kind(kind);
            self.value(kind, RETURNS, Assigned::Known(Type::Any));
            if self.is_checking {
                for index in 0..self.parameter_count(kind) {
                    self.hand_out(self.slot(Slot::Field(kind, parameter_field(index))));
                }
            }
        }
    }

    /// A call of a kind of function. One of a parameter that can hold others passes those exactly
    /// its arguments, as they can count them.
    pub(super) fn count_arguments(&mut self, it: &CallExpression<'a>, kind: usize) {
        let Expression::Identifier(id) = &it.callee else {
            return;
        };
        if !self.symbol(id).is_some_and(|it| self.is_only_called(it)) {
            return;
        }
        let kind = self.kind(kind);
        let mut foreign = self.foreign();
        foreign.retain(|it| it.1 == kind);
        if foreign.is_empty() {
            return;
        }
        let count = it.arguments.len();
        if count > self.parameter_count(kind) {
            self.counts.borrow_mut()[kind - self.context.candidates.len()] = count;
            self.has_changed = true;
        } else if self.is_checking && count < self.parameter_count(kind) {
            self.inexact.extend(foreign.into_iter().map(|it| it.0));
        }
    }
}

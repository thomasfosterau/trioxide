//! Calls of async functions that are awaited where they are, which need no promise.

use oxc_ast::ast::{AwaitExpression, CallExpression, Expression};

use crate::analysis::Direct;

use super::{Form, FunctionPlace, Key, Slot, Ty, Walker};

impl<'a> Walker<'_, '_, 'a> {
    /// What the promise is for that a call makes, if it calls async functions directly.
    pub(super) fn async_result(&self, it: &CallExpression<'a>) -> Option<Ty> {
        let functions = self.async_functions(it)?;
        let results = functions.iter().map(|it| self.slot(Slot::Result(*it)));
        Some(results.fold(Ty::default(), |all, ty| self.either(all, ty)))
    }

    /// The functions that a call can run, if any of them is async.
    fn async_functions(&self, it: &CallExpression<'a>) -> Option<Vec<FunctionPlace>> {
        let functions = match self.methods(it) {
            Some(targets) => {
                let places = targets.iter().map(|it| self.place(it.owner, it.function));
                places.collect()
            }
            None => vec![self.function(it)?.0],
        };
        let mut all = functions.iter();
        all.any(|it| self.is_async(*it)).then_some(functions)
    }

    fn is_async(&self, function: FunctionPlace) -> bool {
        self.direct(function).is_some_and(Direct::is_async)
    }

    /// The call of async functions that an `await` is of, and what it gives.
    pub(super) fn awaited<'e>(
        &self,
        it: &'e AwaitExpression<'a>,
    ) -> Option<(&'e CallExpression<'a>, Ty)> {
        let Expression::CallExpression(call) = it.argument.get_inner_expression() else {
            return None;
        };
        Some((call, self.async_result(call)?))
    }

    /// Goes through such a call.
    pub(super) fn walk_awaited(&mut self, it: &CallExpression<'a>, result: Ty) {
        if self.is_checking {
            if result.class.is_some_and(|class| self.has_then(class)) {
                self.drop_class(result.class);
            }
            let functions = self.async_functions(it).unwrap_or_default();
            // Some would need a promise, and others not.
            if !functions.iter().all(|it| self.is_async(*it))
                && let Some(property) = self.property(&it.callee)
            {
                self.drop_class(self.ty(property.object).class);
            }
            if result.class.is_some() {
                self.types.insert((self.module, it.node_id.get()), result);
            }
        }
        self.walk_call(it);
    }

    /// Whether instances may have a method `then`, which makes a promise wait for it.
    fn has_then(&self, class: usize) -> bool {
        let candidates = &self.context.candidates;
        if let Some(candidate) = candidates.get(class) {
            let families = &self.context.families;
            let key = Key::Public("then");
            let mut line = families.line(class).chain(families.below(class));
            return candidate.has_code(key)
                || line
                    .any(|it| candidates[it].field(key).is_some() || candidates[it].has_code(key));
        }
        let is_then = |name: &usize| self.literals.names[*name] == "then";
        self.form(class) == Form::Record
            || self
                .names(class)
                .is_some_and(|names| names.iter().any(is_then))
    }
}

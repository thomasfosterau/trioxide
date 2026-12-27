//! Calls of async functions that are awaited where they are, which need no promise.
//!
//! In `await Promise.all([f(a), g(b)])` that goes for each of the calls, and the array literal
//! stands for the array that this gives.

use oxc_ast::ast::{
    ArrayExpression, ArrayExpressionElement, AwaitExpression, CallExpression, Expression,
    IdentifierReference,
};

use oxc_syntax::node::NodeId;

use crate::analysis::Direct;

use super::{Form, FunctionPlace, INDEXES, Key, Kinds, Slot, Ty, Walker};

/// The `Promise` and the literal of an `await Promise.all([…])`. If that is a variable, then this is
/// no such thing.
pub fn awaited_all<'e, 'a>(
    it: &'e AwaitExpression<'a>,
) -> Option<(&'e IdentifierReference<'a>, &'e ArrayExpression<'a>)> {
    let Expression::CallExpression(call) = it.argument.get_inner_expression() else {
        return None;
    };
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    let Expression::Identifier(promise) = &member.object else {
        return None;
    };
    let is_all = !call.optional
        && !member.optional
        && promise.name == "Promise"
        && member.property.name == "all";
    let [argument] = &call.arguments[..] else {
        return None;
    };
    let Expression::ArrayExpression(elements) = argument.as_expression()? else {
        return None;
    };
    let is_plain = |it: &ArrayExpressionElement<'_>| it.as_expression().is_some();
    let has_plain = !elements.elements.is_empty() && elements.elements.iter().all(is_plain);
    (is_all && has_plain).then_some((promise, elements))
}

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

    /// The literal of an `await Promise.all([…])`.
    pub(super) fn awaited_all<'e>(
        &self,
        it: &'e AwaitExpression<'a>,
    ) -> Option<&'e ArrayExpression<'a>> {
        let is_known = self.is_together(it.node_id.get());
        awaited_all(it)
            .filter(|_| is_known)
            .map(|(_, elements)| elements)
    }

    /// Whether this is such an `await`, or a call in its literal.
    fn is_together(&self, node: NodeId) -> bool {
        self.here().together.contains(&node)
    }

    /// What the promise is for that a call makes, if such an `await` is all that sees it.
    pub(super) fn joined_result(&self, it: &CallExpression<'a>) -> Option<Ty> {
        if !self.is_together(it.node_id.get()) || self.is_dispatched(it) {
            return None;
        }
        self.async_result(it)
    }

    /// Whether what a call of a method runs depends on the instance.
    fn is_dispatched(&self, it: &CallExpression<'a>) -> bool {
        let Some(targets) = self.methods(it) else {
            return false;
        };
        let lacks = |property| self.lacking(property, it.optional).is_some();
        targets.len() != 1 || self.property(&it.callee).is_some_and(lacks)
    }

    /// The value of `element`, of type `ty`, goes where any can be. If that is what its promise is
    /// for, the expression itself has another.
    pub(super) fn hand_out_of(&mut self, element: &Expression<'a>, ty: Ty) {
        let is_joined = matches!(element, Expression::CallExpression(it)
            if self.joined_result(it).is_some());
        if is_joined {
            self.hand_out(ty);
        } else {
            self.use_as_value(element, ty);
        }
    }

    /// Goes through that literal.
    pub(super) fn walk_awaited_all(&mut self, it: &ArrayExpression<'a>) {
        let list = self.made(it.node_id.get());
        for (index, element) in it.elements.iter().enumerate() {
            let Some(element) = element.as_expression() else {
                continue;
            };
            let mut ty = self.ty(element);
            if ty.others.has(Kinds::UNKNOWN) {
                // Awaiting it can give something else.
                ty.others = Kinds::ANY;
            }
            if self.is_checking && ty.class.is_some_and(|class| self.has_then(class)) {
                self.drop_class(ty.class);
            }
            let Some(list) = list else {
                if self.is_checking && ty.class.is_some() {
                    self.hand_out_of(element, ty);
                }
                self.walk(element);
                continue;
            };
            let list = self.kind(list);
            let slot = match self.form(list) {
                Form::Tuple => Slot::Field(list, self.literals.by_name[INDEXES[index]]),
                _ => Slot::Element(list),
            };
            self.flow_as(element, slot, ty);
        }
        let Some(list) = list.map(|list| self.kind(list)) else {
            return;
        };
        if self.form(list) == Form::Tuple {
            self.finish_tuple(list, it.elements.len());
        } else if self.is_checking {
            self.check_items(list);
        }
        if self.is_checking {
            let ty = Ty::instance(list);
            self.types.insert((self.module, it.node_id.get()), ty);
        }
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

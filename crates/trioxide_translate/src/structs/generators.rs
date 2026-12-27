//! What generators yield. If the program shows for each call of a generator function what goes through
//! the generator, then that needs no object, and instances get there as they are.

use oxc_ast::ast::{Expression, ForOfStatement};
use oxc_ast_visit::Visit as _;
use oxc_syntax::node::NodeId;

use super::{Assigned, LoopVariables, Slot, Ty, Walker, implied_call, item_slot, loop_elements};
use crate::analysis::{Direct, FunctionPlace};

impl<'a> Walker<'_, '_, 'a> {
    /// What the generator yields that a loop or `yield*` goes through, if `it` gives one that needs
    /// no object. Its call is noted then, for [`Self::note_generator`]. `is_async` is whether that
    /// is a `for await`, which goes through async generators.
    fn generated(&mut self, it: &Expression<'a>, is_async: bool) -> Option<Slot> {
        let (call, function) = self.direct_generator(it, is_async)?;
        self.generating.insert((self.module, call));
        Some(Slot::Yield(function))
    }

    /// The generator function that going through what `it` gives calls and that then needs to make
    /// no object, with the call.
    pub(super) fn direct_generator(
        &self,
        it: &Expression<'a>,
        is_async: bool,
    ) -> Option<(NodeId, FunctionPlace)> {
        let called = match self.called_generator(it) {
            Some(called) => called,
            None => (implied_call(it), self.implied_generator(it, is_async)?),
        };
        let is_generator = |it: &Direct| it.is_generator() && it.is_async_generator() == is_async;
        let is_direct = self.direct(called.1).is_some_and(is_generator);
        (is_direct && !self.context.changes.generators).then_some(called)
    }

    /// The function that `it` calls, if it can call no other, with the call.
    fn called_generator(&self, it: &Expression<'a>) -> Option<(NodeId, FunctionPlace)> {
        let Expression::CallExpression(call) = it.get_inner_expression() else {
            return None;
        };
        let node = call.node_id.get();
        if call.optional {
            return None;
        }
        if let Some(targets) = self.methods(call) {
            let property = self.property(&call.callee)?;
            let [target] = &targets[..] else {
                return None;
            };
            let place = self.place(target.owner, target.function);
            let count = call.arguments.len();
            let takes = self.direct(place).is_some_and(|it| it.takes(count));
            let is_known = self.lacking(property, false).is_none();
            return (is_known && takes).then_some((node, place));
        }
        self.function(call).map(|(function, _)| (node, function))
    }

    /// The only method that going through the instance which `it` gives can call.
    fn implied_generator(&self, it: &Expression<'a>, is_async: bool) -> Option<FunctionPlace> {
        let ty = self.ty(it);
        let (property, targets) = self.iterator_methods(it, is_async)?;
        match &targets[..] {
            [target] if !ty.undefined && !ty.null && self.lacking(property, false).is_none() => {
                Some(self.place(target.owner, target.function))
            }
            _ => None,
        }
    }

    /// Notes a call. Unless something goes through its generator right away, that needs an object,
    /// whose values can be used in any way.
    pub(super) fn note_generator(&mut self, call: NodeId, function: FunctionPlace) {
        if self.direct(function).is_some_and(Direct::is_generator)
            && !self.generating.contains(&(self.module, call))
        {
            self.join(Slot::Yield(function), Ty::OTHER);
        }
    }

    /// What the generator that this is in yields, if it is one that can be called directly.
    fn yielded(&self) -> Option<Slot> {
        Some(Slot::Yield((self.module, self.function?)))
    }

    /// Goes through `yield value`.
    pub(super) fn walk_yielded(&mut self, value: Option<&Expression<'a>>) {
        match (self.yielded(), value) {
            (Some(slot), Some(value)) => {
                self.flow(value, slot);
                self.check_awaited(slot);
            }
            (Some(slot), None) => self.join(slot, Ty::UNDEFINED),
            (None, Some(value)) => self.visit_expression(value),
            (None, None) => {}
        }
    }

    /// Async generators await what they yield, which `slot` holds.
    fn check_awaited(&mut self, slot: Slot) {
        let class = self.slot(slot).class;
        if self.is_async_generator
            && self.is_checking
            && class.is_some_and(|class| self.has_then(class))
        {
            self.drop_class(class);
        }
    }

    /// Goes through `yield* values`.
    pub(super) fn walk_delegated(&mut self, values: &Expression<'a>) {
        // An async one prefers async iterators.
        let is_async = self.is_async_generator;
        let inner = self.generated(values, is_async);
        let own = self.yielded();
        if inner.is_none()
            && let Some((kind, object, items)) = self.iterated(values)
            && let Some(item) = item_slot(kind, items)
        {
            let item = self.slot(item);
            self.walk_keeper(object);
            if let Some(own) = own {
                self.join(own, item);
                self.check_fits(item, own, true);
                self.check_awaited(own);
            } else {
                self.check_fits_in(item, Ty::OTHER);
            }
            return;
        }
        // Both yield to the same loop, so what they yield is of one type.
        if let (Some(own), Some(inner)) = (own, inner) {
            self.join(own, self.slot(inner));
        } else if let Some(own) = own {
            // Before anything is known of what has the method, that can still be such a generator.
            if !self.is_unresolved(values) {
                self.join(own, Ty::OTHER);
            } else if self.is_checking {
                self.drop_class(self.slot(own).class);
            }
        }
        if let Some(inner) = inner {
            self.join(inner, own.map_or(Ty::OTHER, |it| self.slot(it)));
        }
        self.visit_iterable(values, is_async);
    }

    /// Whether nothing is known so far of the value of `it`, or of the object whose method it calls.
    fn is_unresolved(&self, it: &Expression<'a>) -> bool {
        let it = it.get_inner_expression();
        let is_called = |it: &Expression<'a>| match it {
            Expression::CallExpression(call) => self
                .property(&call.callee)
                .is_some_and(|it| self.ty(it.object) == Ty::default()),
            _ => false,
        };
        self.ty(it) == Ty::default() || is_called(it)
    }

    /// Goes through a loop over what a generator yields that needs no object. Returns whether it is
    /// one.
    pub(super) fn walk_generated(&mut self, it: &ForOfStatement<'a>) -> bool {
        let Some(yielded) = self.generated(&it.right, it.r#await) else {
            return false;
        };
        let item = self.slot(yielded);
        if let Some(LoopVariables::Item(symbol)) = LoopVariables::of_any(it) {
            let variable = Slot::Variable((self.module, symbol));
            if self.is_tracked((self.module, symbol)) {
                self.join(variable, item);
            }
            self.check_fits(item, variable, true);
        } else if let Some(taken) = loop_elements(&it.left)
            && (item == Ty::default() || self.array_kind(item).is_some())
        {
            self.give_elements(&taken, item);
        } else {
            // It takes instances apart as objects.
            self.join(yielded, Ty::OTHER);
            return false;
        }
        self.guarded(|this| {
            this.visit_iterable(&it.right, it.r#await);
            this.visit_statement(&it.body);
        });
        true
    }

    /// Goes through `from`, whose items a list gets, if that is a generator that needs no object.
    /// Returns whether it is one.
    pub(super) fn walk_generated_items(&mut self, from: &Expression<'a>, list: usize) -> bool {
        let Some(yielded) = self.generated(from, false) else {
            return false;
        };
        let item = self.slot(yielded);
        let to = Slot::Element(self.kind(list));
        self.join(to, item);
        self.element_value(list, Assigned::Known(item.item_type()));
        self.visit_iterable(from, false);
        self.check_fits(item, to, true);
        if self.is_checking && item == Ty::default() {
            self.unknown.push(self.kind(list));
        }
        true
    }

    /// Whether going through the value of `it` gives the characters of a String.
    pub(super) fn gives_characters(&self, it: &Expression<'a>) -> bool {
        self.ty(it).is_string() && !self.context.changes.strings
    }

    /// Goes through `from`, if that is a String whose characters go to `to`.
    pub(super) fn walk_characters(&mut self, from: &Expression<'a>, to: Slot) -> bool {
        if !self.gives_characters(from) {
            return false;
        }
        self.visit_expression(from);
        self.join(to, Ty::STRING);
        self.check_fits(Ty::STRING, to, true);
        if self.is_checking {
            self.characters.push((self.module, from.node_id()));
        }
        true
    }

    /// Goes through a loop that gets values of which nothing is known. `ty` is the type of what it
    /// goes through.
    pub(super) fn walk_loop(
        &mut self,
        it: &ForOfStatement<'a>,
        ty: Ty,
        variables: Option<LoopVariables>,
    ) {
        // A `for await` awaits what it gets.
        let variables = variables.or_else(|| LoopVariables::of_any(it));
        let symbols = variables.iter().flat_map(LoopVariables::symbols).flatten();
        let module = self.module;
        for symbol in symbols.map(|symbol| (module, symbol)) {
            if ty.is_string()
                && !it.r#await
                && !self.context.changes.strings
                && matches!(variables, Some(LoopVariables::Item(_)))
            {
                self.join(Slot::Variable(symbol), Ty::STRING);
            } else if ty.class.is_some() || ty.has_others() {
                self.join(Slot::Variable(symbol), Ty::OTHER);
            } else if self.is_checking {
                self.drop_class(self.slot(Slot::Variable(symbol)).class);
            }
        }
        self.guarded(|this| {
            this.visit_for_statement_left(&it.left);
            this.visit_iterable(&it.right, it.r#await);
            this.visit_statement(&it.body);
        });
    }
}

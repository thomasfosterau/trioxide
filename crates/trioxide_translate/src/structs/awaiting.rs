//! Calls of async functions that are awaited where they are, which need no promise.
//!
//! In `await Promise.all([f(a), g(b)])` that goes for each of the calls, and the array literal
//! stands for the array that this gives. In `await Promise.all(list.map((it) => f(it)))` it goes for
//! the calls of the arrow function, and the call of `map` stands for the array. An async arrow
//! function there is called without a promise, too.
//!
//! An async function that returns a promise waits for it in the same way, one job later. So all of
//! this goes for `return f(a)` and `return Promise.all(…)` in one, too.

use oxc_ast::{
    AstKind,
    ast::{
        ArrayExpression, ArrayExpressionElement, ArrowFunctionBody, ArrowFunctionExpression,
        AwaitExpression, BindingPattern, CallExpression, Expression, IdentifierReference,
        VariableDeclarator,
    },
};
use oxc_semantic::{AstNodes, Scoping};
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::analysis::Direct;

use super::{
    Assigned, Callback, FieldValues, Form, FunctionPlace, INDEXES, Key, Kinds, ListMethod, Slot,
    StructId, Structs, Ty, Walker,
};

/// The `Promise` and the literal of a `Promise.all([…])`. If that is a variable, then this is no
/// such thing.
pub fn all_of<'e, 'a>(
    it: &'e CallExpression<'a>,
) -> Option<(&'e IdentifierReference<'a>, &'e ArrayExpression<'a>)> {
    let (promise, argument) = given_to_all(it)?;
    let Expression::ArrayExpression(elements) = argument else {
        return None;
    };
    let is_plain = |it: &ArrayExpressionElement<'_>| it.as_expression().is_some();
    let has_plain = !elements.elements.is_empty() && elements.elements.iter().all(is_plain);
    has_plain.then_some((promise, elements))
}

/// The same for an `await` of one.
pub fn awaited_all<'e, 'a>(
    it: &'e AwaitExpression<'a>,
) -> Option<(&'e IdentifierReference<'a>, &'e ArrayExpression<'a>)> {
    all_of(awaited_call(it)?)
}

/// The call that an `await` is of.
pub fn awaited_call<'e, 'a>(it: &'e AwaitExpression<'a>) -> Option<&'e CallExpression<'a>> {
    match it.argument.get_inner_expression() {
        Expression::CallExpression(call) => Some(call),
        _ => None,
    }
}

/// The parts of a `Promise.all(list.map((it) => f(it)))`, or one with an async function.
pub struct MappedAll<'e, 'a> {
    /// The `Promise`. If that is a variable, then this is no such thing.
    pub promise: &'e IdentifierReference<'a>,
    /// `list.map(…)`.
    pub map: &'e CallExpression<'a>,
    /// What makes the promises: `f(it)`, or the async function.
    pub maker: Maker<'e, 'a>,
}

/// What is called to make each promise.
#[derive(Clone, Copy)]
pub enum Maker<'e, 'a> {
    Call(&'e CallExpression<'a>),
    Function(&'e ArrowFunctionExpression<'a>),
}

impl<'e, 'a> Maker<'e, 'a> {
    /// That of the function that `map` gets.
    pub fn of(function: &'e Expression<'a>) -> Option<Self> {
        match function {
            Expression::ArrowFunctionExpression(it) if it.r#async => Some(Self::Function(it)),
            _ => mapped_call(function).map(Self::Call),
        }
    }

    pub fn node_id(self) -> NodeId {
        match self {
            Self::Call(it) => it.node_id.get(),
            Self::Function(it) => it.node_id.get(),
        }
    }
}

impl<'e, 'a> MappedAll<'e, 'a> {
    pub fn of(it: &'e CallExpression<'a>) -> Option<Self> {
        let (promise, argument) = given_to_all(it)?;
        let Expression::CallExpression(map) = argument else {
            return None;
        };
        let callback = Callback::of(map).filter(|it| it.method == ListMethod::Map)?;
        let maker = Maker::of(callback.function)?;
        Some(Self {
            promise,
            map,
            maker,
        })
    }
}

/// The call in an arrow function like `(it) => f(it)`.
fn mapped_call<'e, 'a>(function: &'e Expression<'a>) -> Option<&'e CallExpression<'a>> {
    let Expression::ArrowFunctionExpression(function) = function else {
        return None;
    };
    let body = match &function.body {
        ArrowFunctionBody::FunctionBody(_) => return None,
        body => body.to_expression(),
    };
    match body {
        Expression::CallExpression(call) if !function.r#async => Some(call),
        _ => None,
    }
}

/// The constants that hold the promise of a call which only `await`s and awaited `Promise.all([…])`s
/// use, with the calls. `together` has the latter, and gets those calls. The constant then needs no
/// check that it has a value, and no function captures it.
pub fn held(
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    together: &mut FxHashSet<NodeId>,
    late: &FxHashSet<NodeId>,
) -> FxHashMap<SymbolId, NodeId> {
    let mut found = FxHashMap::default();
    for node in nodes.iter() {
        let AstKind::VariableDeclarator(it) = node.kind() else {
            continue;
        };
        if let (BindingPattern::BindingIdentifier(id), Some(Expression::CallExpression(call))) =
            (&it.id, &it.init)
            && let Some(symbol) = id.symbol_id.get()
            && is_only_awaited(scoping, nodes, (together, late), it, symbol)
        {
            found.insert(symbol, call.node_id.get());
        }
    }
    together.extend(found.values().copied());
    found
}

fn is_only_awaited(
    scoping: &Scoping,
    nodes: &AstNodes<'_>,
    (together, late): (&FxHashSet<NodeId>, &FxHashSet<NodeId>),
    it: &VariableDeclarator<'_>,
    symbol: SymbolId,
) -> bool {
    let id = it.node_id.get();
    let declaration = nodes.parent_id(id);
    let is_plain = matches!(nodes.kind(declaration), AstKind::VariableDeclaration(it)
        if it.kind.is_lexical() && !it.kind.is_using());
    // Another case of a `switch` could use it without a value.
    let is_in_code = matches!(
        nodes.parent_kind(declaration),
        AstKind::Program(_) | AstKind::FunctionBody(_) | AstKind::BlockStatement(_)
    );
    if !is_plain || !is_in_code || scoping.symbol_is_mutated(symbol) {
        return false;
    }
    let function = |node: NodeId| {
        let mut around = nodes.ancestor_ids(node);
        around.find(|it| {
            let kind = nodes.kind(*it);
            kind.is_function_like() || matches!(kind, AstKind::Class(_))
        })
    };
    let own = function(id);
    let is_awaited = |node: NodeId| match nodes.parent_kind(node) {
        AstKind::AwaitExpression(_) => true,
        AstKind::ArrayExpression(all) => {
            let of = |node: &NodeId| match nodes.kind(*node) {
                AstKind::AwaitExpression(it) if together.contains(node) => awaited_all(it),
                AstKind::CallExpression(it) if late.contains(node) => all_of(it),
                _ => None,
            };
            nodes
                .ancestor_ids(node)
                .take(4)
                .any(|node| of(&node).is_some_and(|(_, it)| it.node_id.get() == all.node_id.get()))
        }
        _ => false,
    };
    let mut uses = scoping.get_resolved_references(symbol).peekable();
    uses.peek().is_some()
        && uses.all(|it| {
            let node = it.node_id();
            // The code after it, as it is in the same function.
            node > id
                && !nodes.ancestor_ids(node).any(|it| it == id)
                && function(node) == own
                && is_awaited(node)
        })
}

/// The `Promise` and the only argument of a `Promise.all(…)`. If that is a variable, then this is no
/// such thing.
pub fn given_to_all<'e, 'a>(
    call: &'e CallExpression<'a>,
) -> Option<(&'e IdentifierReference<'a>, &'e Expression<'a>)> {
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
    is_all.then_some((promise, argument.as_expression()?))
}

impl<'a> Walker<'_, '_, 'a> {
    /// What the promise is for that a call makes, if it calls async functions directly.
    pub(super) fn async_result(&self, it: &CallExpression<'a>) -> Option<Ty> {
        let Some(functions) = self.async_functions(it) else {
            let kind = self
                .called_kind(it)
                .filter(|_| self.function(it).is_none())?;
            return self.settles(kind).then(|| self.returned_by(kind));
        };
        let results = functions.iter().map(|it| self.slot(Slot::Result(*it)));
        Some(results.fold(Ty::default(), |all, ty| self.either(all, ty)))
    }

    /// The functions that a call can run, if any of them is async.
    pub(super) fn async_functions(&self, it: &CallExpression<'a>) -> Option<Vec<FunctionPlace>> {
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
        self.direct(function).is_some_and(Direct::gives_promise)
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

    /// The call of `map` in an `await Promise.all(list.map((it) => f(it)))`.
    pub(super) fn mapped_all<'e>(
        &self,
        it: &'e AwaitExpression<'a>,
    ) -> Option<&'e CallExpression<'a>> {
        let is_known = self.is_together(it.node_id.get());
        let all = awaited_call(it).and_then(MappedAll::of);
        all.filter(|_| is_known).map(|it| it.map)
    }

    /// The literal of a `Promise.all([…])` that an async function returns.
    pub(super) fn late_all<'e>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<&'e ArrayExpression<'a>> {
        let is_known = self.here().late.contains(&it.node_id.get());
        let all = all_of(it).filter(|_| is_known);
        all.map(|(_, elements)| elements)
    }

    /// The call of `map` in a `Promise.all(list.map((it) => f(it)))` that an async function returns.
    pub(super) fn late_mapped_all<'e>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<&'e CallExpression<'a>> {
        let is_known = self.here().late.contains(&it.node_id.get());
        MappedAll::of(it).filter(|_| is_known).map(|it| it.map)
    }

    /// Goes through the call in such an expression, whose node is `id`, and says so if the list and
    /// the function are known.
    pub(super) fn walk_mapped_all(&mut self, id: NodeId, it: &CallExpression<'a>) {
        let Some(all) = MappedAll::of(it) else {
            return;
        };
        let given = given_to_all(it).map(|it| it.1);
        if self.is_checking {
            let is_list = matches!(self.list_call(all.map), Some((_, ListMethod::Map)));
            let is_direct = match all.maker {
                Maker::Call(call) => self.joined_result(call).is_some(),
                Maker::Function(it) => self.is_async((self.module, it.node_id.get())),
            };
            if is_list && is_direct {
                self.mapped.push((self.module, id));
            }
        }
        if let Some(given) = given {
            self.walk(given);
        }
    }

    /// What a list gets of a function that returns `value`, if that makes promises for an
    /// `await Promise.all(list.map(…))`.
    pub(super) fn awaited_from(&mut self, function: &Expression<'a>, mut value: Ty) -> Ty {
        let maker = Maker::of(function).filter(|it| self.is_together(it.node_id()));
        if maker.is_none() {
            return value;
        }
        if value.others.has(Kinds::UNKNOWN) {
            // Awaiting it can give something else.
            value.others = Kinds::ANY;
        }
        if self.is_checking && value.class.is_some_and(|class| self.has_then(class)) {
            self.drop_class(value.class);
        }
        value
    }

    /// The type of what the promise is for that a [constant](held) holds, if this reads one.
    pub(super) fn held_result(&self, it: &Expression<'a>) -> Option<Ty> {
        let Expression::Identifier(id) = it.get_inner_expression() else {
            return None;
        };
        let (_, symbol) = self.symbol(id)?;
        let here = self.here();
        let AstKind::CallExpression(call) = here.nodes.kind(*here.held.get(&symbol)?) else {
            return None;
        };
        let mut result = self.joined_result(call)?;
        if result.others.has(Kinds::UNKNOWN) {
            // Awaiting it can give something else.
            result.others = Kinds::ANY;
        }
        Some(result)
    }

    /// Whether this is such an `await`, or a call in its literal.
    fn is_together(&self, node: NodeId) -> bool {
        self.here().together.contains(&node)
    }

    /// What the promise is for that a call makes, if such an `await` is all that sees it.
    pub(super) fn joined_result(&self, it: &CallExpression<'a>) -> Option<Ty> {
        let is_joined = self.is_together(it.node_id.get()) && !self.is_dispatched(it);
        if !is_joined && !self.is_forwarded(it.node_id.get()) {
            return None;
        }
        self.async_result(it)
    }

    /// Whether a function whose kind [settles](Self::settles) returns the promise of this call.
    fn is_forwarded(&self, call: NodeId) -> bool {
        let function = self.literals.forwards.get(&(self.module, call));
        let kind = function.and_then(|it| self.made(*it));
        kind.is_some_and(|it| self.settles(it))
    }

    /// Something sees the promise that a call makes, if it does. If that has to be an object, then
    /// what it is for is any value.
    pub(super) fn make_promise(&mut self, it: &CallExpression<'a>) {
        if let Some(kind) = self.promise_of(it) {
            self.walk_promise(it, kind);
        } else if self.is_checking
            && let Some(result) = self.async_result(it)
        {
            self.hand_out(result);
        }
    }

    /// Adds to `found` what is known of kinds of functions that return promises.
    pub(super) fn finish_settling(
        &self,
        ids: &FxHashMap<usize, StructId>,
        found: &mut [(Structs, FieldValues<'a>)],
    ) {
        for ((module, call), kind) in &self.settling {
            if let Some(id) = ids.get(&self.kind(*kind)) {
                found[*module].0.settling.insert(*call, *id);
            }
        }
        for (place, function) in &self.literals.forwards {
            let structs = &mut found[place.0].0;
            let kind = self.made_in(place.0, *function);
            let is_known =
                structs.settling.contains_key(&place.1) || self.passed_on.contains(place);
            if is_known && kind.is_some_and(|it| self.settles(it)) {
                structs.forwarded.insert(place.1);
            }
        }
        for (module, context) in self.context.modules.iter().enumerate() {
            for (function, direct) in context.direct {
                let is_known = || {
                    let kind = self.made_in(module, *function);
                    found[module].0.functions.contains(function)
                        && kind.is_some_and(|it| self.settles(it))
                };
                if direct.is_value() && direct.passes().is_some() && !is_known() {
                    found[module].0.plain.insert(*function);
                }
            }
        }
    }

    /// Whether what a call of a method runs depends on the instance.
    pub(super) fn is_dispatched(&self, it: &CallExpression<'a>) -> bool {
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
        if is_joined || self.held_result(element).is_some() {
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
            let promised = self.awaited_promise(ty);
            ty = promised.unwrap_or(ty);
            if ty.others.has(Kinds::UNKNOWN) {
                // Awaiting it can give something else.
                ty.others = Kinds::ANY;
            }
            if self.is_checking && ty.class.is_some_and(|class| self.has_then(class)) {
                self.drop_class(ty.class);
            }
            let Some(list) = list else {
                if self.is_checking && promised.is_some() {
                    self.hand_out(ty);
                } else if self.is_checking && ty.class.is_some() {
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
            if promised.is_some() {
                self.walk(element);
                self.join(slot, ty);
                self.check_fits(ty, slot, true);
                let value = Assigned::Known(ty.item_type());
                match slot {
                    Slot::Field(list, field) => self.value(list, field, value),
                    _ => self.element_value(list, value),
                }
                continue;
            }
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
    pub(super) fn has_then(&self, class: usize) -> bool {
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
        matches!(self.form(class), Form::Record | Form::Promise)
            || self
                .names(class)
                .is_some_and(|names| names.iter().any(is_then))
    }
}

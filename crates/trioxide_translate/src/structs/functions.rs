//! Functions that programs keep in variables, fields and lists, or pass to other functions.
//!
//! A function expression makes something new like a literal does, and all those that end up in the
//! same place are of one kind. If the program only calls them, and compares them with each other,
//! then they need no objects: the struct of a kind has the code and what that captured, and its
//! fields stand for what calls pass and get. The first is what they return, the second is `this`,
//! and the others are their parameters.
//!
//! `this` is the object in calls such as `object.method()`. A kind with a function that uses it is
//! only one if that is always the same kind of object literal.

use oxc_ast::{
    AstKind,
    ast::{Argument, CallExpression, Expression},
};

use oxc_ast_visit::Visit as _;
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;

use super::{Assigned, Callback, Form, Kinds, ListMethod, Literals, Results, Slot, Ty, Walker};
use crate::analysis::{Direct, Type};

/// Which field stands for what the functions return.
const RETURNS: usize = 0;

/// Which field stands for `this`. It is only of a type if a function of the kind uses it.
pub const THIS: usize = 1;

/// Which field stands for the parameter at `index`.
pub fn parameter_field(index: usize) -> usize {
    index + 2
}

/// What `this` is in code that the walk goes through, if that is in a function of a kind.
#[derive(Debug, Clone, Copy)]
pub(super) enum Receiver {
    /// No call says what it is yet.
    Unknown,
    /// A kind of object literal.
    Kind(usize),
}

impl Literals<'_> {
    /// Numbers the functions of the module that could be values without objects, unless they are.
    pub(super) fn add_functions(&mut self, direct: &FxHashMap<NodeId, Direct>) {
        let functions = direct.iter().filter(|(_, it)| it.is_value());
        let functions = functions.filter(|(id, _)| {
            let place = (self.module, **id);
            !self.by_node.contains_key(&place)
        });
        let functions =
            functions.map(|(id, it)| (*id, it.count(), it.uses_this, it.counts_arguments));
        let mut functions: Vec<_> = functions.collect();
        functions.sort_unstable();
        for (function, count, uses_this, counts_arguments) in functions {
            self.add(function, Form::Function);
            if let Some(last) = self.counts.last_mut() {
                *last = count;
            }
            if let Some(last) = self.uses_this.last_mut() {
                *last = uses_this;
            }
            if let Some(last) = self.counts_arguments.last_mut() {
                *last = counts_arguments;
            }
        }
    }

    /// Finds out which functions of the module return promises, which can be fewer than before.
    pub(super) fn set_passing(&mut self, direct: &FxHashMap<NodeId, Direct>) {
        let module = self.module;
        self.forwards.retain(|(home, _), _| *home != module);
        for (function, it) in direct.iter().filter(|(_, it)| it.is_value()) {
            if let Some(literal) = self.by_node.get(&(module, *function)) {
                self.plain[*literal] = !it.gives_promise() && it.forwards().is_none();
            }
            if let Some(call) = it.forwards() {
                self.forwards.insert((module, call), *function);
            }
        }
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// How many parameters the functions of a kind have at most.
    pub(super) fn parameter_count(&self, kind: usize) -> usize {
        self.counts.borrow()[kind - self.context.candidates.len()]
    }

    /// What holds what a kind of function returns and what it is passed.
    pub(super) fn function_slots(&self, kind: usize) -> impl Iterator<Item = Slot> + use<> {
        (0..parameter_field(self.parameter_count(kind))).map(move |index| Slot::Field(kind, index))
    }

    /// Whether a function of a kind uses `this`.
    pub(super) fn uses_this(&self, kind: usize) -> bool {
        self.uses_this.borrow()[self.kind(kind) - self.context.candidates.len()]
    }

    /// Whether a function of a kind uses `arguments.length`.
    pub(super) fn counts_arguments(&self, kind: usize) -> bool {
        self.counts_arguments.borrow()[self.kind(kind) - self.context.candidates.len()]
    }

    /// Whether each function of a kind returns a promise that needs no object, as far as is known.
    pub(super) fn settles(&self, kind: usize) -> bool {
        !self.plain.borrow()[self.kind(kind) - self.context.candidates.len()]
    }

    /// For each literal whether some function of its kind returns something else than a promise.
    pub(super) fn found_plain(&self) -> Vec<bool> {
        let first = self.context.candidates.len();
        let literals = 0..self.literals.plain.len();
        literals.map(|it| !self.settles(first + it)).collect()
    }

    /// What the functions of a kind return, or what the promises are for.
    pub(super) fn returned_by(&self, kind: usize) -> Ty {
        self.slot(Slot::Field(self.kind(kind), RETURNS))
    }

    /// The same for code that sees the promises.
    fn seen_from(&mut self, kind: usize) -> Ty {
        let returned = self.returned_by(kind);
        if !self.settles(kind) {
            return returned;
        }
        if self.is_checking {
            self.hand_out(returned);
        }
        Ty::OTHER
    }

    /// Whether what a function returns is a promise that needs no object. All functions of its
    /// `kind` have to be alike.
    fn does_settle(&mut self, function: &Direct, kind: usize) -> bool {
        if let Some(call) = function.forwards()
            && let AstKind::CallExpression(call) = self.here().nodes.kind(call)
        {
            let is_known = match self.called_kind(call) {
                Some(called) => self.settles(called),
                None if self.async_functions(call).is_some() => {
                    let is_direct = !self.is_dispatched(call);
                    if is_direct && self.is_checking {
                        self.passed_on.push((self.module, call.node_id.get()));
                    }
                    is_direct
                }
                None => self.ty(&call.callee) == Ty::default(),
            };
            let index = self.kind(kind) - self.context.candidates.len();
            if !is_known && !std::mem::replace(&mut self.plain.get_mut()[index], true) {
                self.has_changed = true;
                self.known.get_mut().clear();
            }
        }
        self.settles(kind)
    }

    /// The kind of object literal that a kind of function is always called on.
    pub(super) fn receiver(&self, kind: usize) -> Option<usize> {
        let ty = self.slot(Slot::Field(self.kind(kind), THIS));
        let of = ty.only()?;
        (self.form(of) == Form::Object).then_some(of)
    }

    /// Notes what a kind of function is called on.
    fn give_this(&mut self, callee: &Expression<'a>, kind: usize) {
        if !self.uses_this(kind) {
            return;
        }
        let this = match callee {
            Expression::StaticMemberExpression(it) => self.ty(&it.object).object_part(),
            _ => Ty::OTHER,
        };
        self.join(Slot::Field(self.kind(kind), THIS), this);
    }

    /// The kind of function that a call calls, if it can be nothing else besides `null` and
    /// `undefined`.
    pub(super) fn called_kind(&self, it: &CallExpression<'a>) -> Option<usize> {
        let kind = self.ty(&it.callee).only()?;
        (self.form(kind) == Form::Function).then_some(kind)
    }

    /// The type of a call that isn't one of a function this knows.
    pub(super) fn ty_of_called(&self, it: &CallExpression<'a>) -> Ty {
        match self.called_kind(it) {
            Some(kind) => self.slot(Slot::Field(kind, RETURNS)),
            // Nothing yet, or only `undefined`, as in an array whose elements come later.
            None => self.ty_of_unknown(&it.callee),
        }
    }

    /// Goes through a call of a kind of function.
    pub(super) fn walk_function_call(&mut self, it: &CallExpression<'a>, kind: usize) {
        self.walk(&it.callee);
        if matches!(
            it.callee,
            Expression::StaticMemberExpression(_) | Expression::PrivateFieldExpression(_)
        ) {
            self.callees.insert((self.module, it.callee.node_id()));
        }
        self.note_known_kind(kind);
        self.note_kind_called(kind);
        if self.is_checking && self.settles(kind) {
            self.settling.push(((self.module, it.node_id.get()), kind));
        }
        self.give_this(&it.callee, kind);
        self.count_arguments(it, kind);
        for (index, argument) in it.arguments.iter().enumerate() {
            let kind = self.kind(kind);
            match argument.as_expression() {
                Some(argument) if index < self.parameter_count(kind) => {
                    self.flow(argument, Slot::Field(kind, parameter_field(index)));
                }
                Some(argument) => self.walk(argument),
                None => {
                    if let Argument::SpreadElement(it) = argument {
                        self.visit_expression(&it.argument);
                    }
                    if self.is_checking {
                        self.drop_class(Some(kind));
                    }
                }
            }
        }
        let kind = self.kind(kind);
        for index in it.arguments.len()..self.parameter_count(kind) {
            let field = parameter_field(index);
            self.join(Slot::Field(kind, field), Ty::UNDEFINED);
            self.value(kind, field, Assigned::Undefined);
        }
    }

    /// The function that a call gives to a method of arrays from somewhere else, and its kind, if
    /// it is of one as far as is known.
    pub(super) fn given_function<'e>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<(Callback<'e, 'a>, Option<usize>)> {
        let callback = Callback::given(it)?;
        let ty = self.ty(callback.function);
        if ty == Ty::default() {
            return Some((callback, None));
        }
        let kind = ty.only().filter(|_| !ty.null && !ty.undefined)?;
        let is_called = self.form(kind) == Form::Function
            // The first is what the last call returned.
            && (!callback.method.is_reduction() || self.parameter_count(kind) > 0);
        is_called.then_some((callback, Some(kind)))
    }

    /// Goes through a call of a list's method that calls a kind of function.
    pub(super) fn walk_given(
        &mut self,
        call: NodeId,
        list: usize,
        callback: Callback<'_, 'a>,
        kind: Option<usize>,
    ) {
        let Callback {
            method,
            function,
            initial,
        } = callback;
        self.walk(function);
        let Some(kind) = kind else {
            if let Some(initial) = initial {
                self.visit_expression(initial);
            }
            if self.is_checking {
                self.drop_class(Some(list));
            }
            return;
        };
        self.note_known_kind(kind);
        self.note_kind_called(kind);
        if self.uses_this(kind) {
            self.join(Slot::Field(self.kind(kind), THIS), Ty::OTHER);
        }
        let last = Slot::Field(kind, parameter_field(0));
        if method.is_reduction() {
            match initial {
                Some(initial) => self.flow(initial, last),
                None => self.pass_known(kind, 0, self.slot(Slot::Element(list))),
            }
            let result = self.seen_from(kind);
            self.pass_known(kind, 0, result);
        }
        let given = self.given_by(method, list, Ty::default());
        for index in 0..self.parameter_count(self.kind(kind)) {
            match given.get(index) {
                Some(_) if index == 0 && method.is_reduction() => {}
                Some(ty) => self.pass_known(kind, index, *ty),
                None => self.pass_known(kind, index, Ty::UNDEFINED),
            }
        }
        if method != ListMethod::Map {
            return;
        }
        let value = self.seen_from(kind);
        if let Some(mapped) = self.made(call) {
            self.widen(Slot::Element(mapped), value);
            self.element_value(mapped, Assigned::Known(value.item_type()));
            let mapped = self.kind(mapped);
            self.check_fits(value, Slot::Element(mapped), true);
            if self.is_checking {
                self.check_items(mapped);
            }
        } else if self.is_checking {
            self.drop_class(value.class);
        }
    }

    /// Something of this type is passed to a kind of function.
    pub(super) fn pass_known(&mut self, kind: usize, index: usize, ty: Ty) {
        let field = parameter_field(index);
        let slot = Slot::Field(self.kind(kind), field);
        self.join(slot, ty);
        self.check_fits(ty, slot, true);
        let value = if ty == Ty::UNDEFINED {
            Assigned::Undefined
        } else {
            Assigned::Known(ty.item_type())
        };
        self.value(self.kind(kind), field, value);
    }

    pub(super) fn note_kind_called(&mut self, kind: usize) {
        self.join(Slot::Called(self.kind(kind)), Ty::UNDEFINED);
    }

    /// Goes through a function that is of a kind. What one does that nothing calls says nothing
    /// about the values it uses.
    pub(super) fn walk_function(&mut self, it: &Expression<'a>, kind: usize) {
        let place = (self.module, it.node_id());
        if self.slot(Slot::Called(self.kind(kind))) == Ty::default() {
            if self.is_checking {
                self.evaluated.push(self.kind(kind));
                self.functions.push(place);
                self.uncalled.push(place);
            }
            return;
        }
        let parameters = self.direct(place).map_or(&[][..], Direct::parameters);
        for (index, parameter) in parameters.iter().enumerate() {
            let variable = (self.module, *parameter);
            let slot = Slot::Variable(variable);
            let given = self.slot(Slot::Field(self.kind(kind), parameter_field(index)));
            let given = self.declared_part(variable, given);
            if self.is_tracked(variable) {
                self.join(slot, given);
            }
            self.check_fits(given, slot, true);
        }
        let uses_this = self.direct(place).is_some_and(|it| it.uses_this);
        let this = if uses_this {
            let ty = self.slot(Slot::Field(self.kind(kind), THIS));
            let receiver = match self.receiver(kind) {
                Some(of) => Some(Receiver::Kind(of)),
                None => (ty == Ty::default()).then_some(Receiver::Unknown),
            };
            Some(std::mem::replace(&mut self.receiver, receiver))
        } else {
            None
        };
        let direct = self.direct(place);
        let settles = direct.is_some_and(|it| self.does_settle(it, kind));
        let is_async = !settles && direct.is_some_and(Direct::is_async);
        if is_async {
            // The promise that it returns can be for any value.
            self.join(Slot::Result(place), Ty::OTHER);
        }
        self.enter_closure(it, Results::Value);
        if let Some(this) = this {
            self.receiver = this;
        }
        let mut result = if is_async {
            Ty::MADE
        } else {
            self.slot(Slot::Result(place))
        };
        if settles {
            if result.others.has(Kinds::UNKNOWN) {
                // Awaiting it can give something else.
                result.others = Kinds::ANY;
            }
            if self.is_checking && result.class.is_some_and(|it| self.has_then(it)) {
                self.drop_class(result.class);
            }
        }
        self.join(Slot::Field(self.kind(kind), RETURNS), result);
        if settles {
            self.give_promise_of(kind, place);
        }
        let kind = self.kind(kind);
        if settles && !self.fits(result, self.returned_by(kind)) {
            // It hands out what it returns, as that is any value for its callers.
            self.join(Slot::Result(place), Ty::OTHER);
            result = Ty::OTHER;
        }
        self.check_fits(result, Slot::Field(kind, RETURNS), true);
        let returned = if is_async {
            Assigned::Known(Type::Any)
        } else {
            Assigned::Result(place.1)
        };
        self.value(kind, RETURNS, returned);
        if self.is_checking {
            self.evaluated.push(kind);
            self.functions.push(place);
            match self.receiver(kind) {
                Some(of) if uses_this => self.receivers.push((place, of)),
                None if self.uses_this(kind) => self.drop_class(Some(kind)),
                _ => {}
            }
        }
    }

    /// Goes through what code that doesn't know a kind of function can do with its functions, which
    /// is to call them.
    pub(super) fn expose_function(&mut self, kind: usize) {
        self.note_kind_called(kind);
        for index in 0..self.parameter_count(kind) {
            let field = parameter_field(index);
            self.join(Slot::Field(kind, field), Ty::OTHER);
            self.value(kind, field, Assigned::Known(Type::Any));
        }
        if self.is_checking {
            self.hand_out(self.slot(Slot::Field(kind, RETURNS)));
            if self.uses_this(kind) {
                self.hand_out(self.slot(Slot::Field(kind, THIS)));
            }
        }
    }

    /// Whether each function of a kind uses `this`, or none does. Those that don't can be called
    /// without an object.
    pub(super) fn is_uniform(&self, kind: usize) -> bool {
        let first = self.context.candidates.len();
        let mut all = (first..self.dropped.len()).filter(|it| self.kind(*it) == kind);
        !self.uses_this(kind) || all.all(|it| self.literals.uses_this[it - first])
    }

    /// Has the parameters that nothing is passed to be of any type, and the results of functions
    /// that never return `undefined`.
    pub(super) fn fill_functions(&mut self) {
        let first = self.context.candidates.len();
        for literal in first..self.dropped.len() {
            if self.dropped[literal] || self.form(literal) != Form::Function {
                continue;
            }
            for slot in self.function_slots(self.kind(literal)) {
                if self.slot(slot) == Ty::default() {
                    let is_used = match slot {
                        Slot::Field(_, RETURNS) => false,
                        Slot::Field(kind, THIS) => self.uses_this(kind),
                        _ => true,
                    };
                    self.join(slot, if is_used { Ty::OTHER } else { Ty::UNDEFINED });
                }
            }
        }
    }
}

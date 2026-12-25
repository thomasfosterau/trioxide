//! Functions that programs keep in variables, fields and lists, or pass to other functions.
//!
//! A function expression makes something new like a literal does, and all those that end up in the
//! same place are of one kind. If the program only calls them, and compares them with each other,
//! then they need no objects: the struct of a kind has the code and what that captured, and its
//! fields stand for what calls pass and get. The first is what they return, and the others are
//! their parameters.

use oxc_ast::ast::{Argument, CallExpression, Expression};

use oxc_ast_visit::Visit as _;

use super::{Assigned, Form, Literals, Results, Slot, Ty, Walker};
use crate::analysis::Direct;

/// Which field stands for what the functions return.
const RETURNS: usize = 0;

/// Which field stands for the parameter at `index`.
pub fn parameter_field(index: usize) -> usize {
    index + 1
}

impl Literals<'_> {
    /// Numbers the functions of the module that could be values without objects.
    pub(super) fn add_functions<'d>(
        &mut self,
        functions: impl Iterator<Item = (&'d oxc_syntax::node::NodeId, &'d Direct)>,
    ) {
        let functions = functions.filter(|(_, it)| it.is_value());
        let mut functions: Vec<_> = functions.map(|(id, it)| (*id, it.count())).collect();
        functions.sort_unstable();
        for (function, count) in functions {
            self.add(function, Form::Function);
            if let Some(last) = self.counts.last_mut() {
                *last = count;
            }
        }
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// How many parameters the functions of a kind have at most.
    fn parameter_count(&self, kind: usize) -> usize {
        self.counts.borrow()[kind - self.context.candidates.len()]
    }

    /// What holds what a kind of function returns and what it is passed.
    pub(super) fn function_slots(&self, kind: usize) -> impl Iterator<Item = Slot> + use<> {
        (0..=self.parameter_count(kind)).map(move |index| Slot::Field(kind, index))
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
            None if self.ty(&it.callee) == Ty::default() => Ty::default(),
            None => Ty::OTHER,
        }
    }

    /// Goes through a call of a kind of function.
    pub(super) fn walk_function_call(&mut self, it: &CallExpression<'a>, kind: usize) {
        self.walk(&it.callee);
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

    /// Goes through a function that is of a kind.
    pub(super) fn walk_function(&mut self, it: &Expression<'a>, kind: usize) {
        let place = (self.module, it.node_id());
        let parameters = self.direct(place).map_or(&[][..], Direct::parameters);
        for (index, parameter) in parameters.iter().enumerate() {
            let variable = (self.module, *parameter);
            let slot = Slot::Variable(variable);
            let given = self.slot(Slot::Field(self.kind(kind), parameter_field(index)));
            if self.is_tracked(variable) {
                self.join(slot, given);
            }
            self.check_fits(given, slot, true);
        }
        self.enter_closure(it, Results::Value);
        let result = self.slot(Slot::Result(place));
        self.join(Slot::Field(self.kind(kind), RETURNS), result);
        let kind = self.kind(kind);
        self.check_fits(result, Slot::Field(kind, RETURNS), true);
        self.value(kind, RETURNS, Assigned::Result(place.1));
        if self.is_checking {
            self.evaluated.push(kind);
            self.functions.push(place);
        }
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
                    let is_result = matches!(slot, Slot::Field(_, RETURNS));
                    self.join(slot, if is_result { Ty::UNDEFINED } else { Ty::OTHER });
                }
            }
        }
    }
}

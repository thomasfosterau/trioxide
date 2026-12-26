//! Direct `eval` in compiled code: its scopes, as that code describes them.

use std::rc::Rc;

use super::{
    code::{FunctionScope, Layout, LayoutKind, VariableKind},
    evaluate_directly, is_eval,
    machine::Scope,
};
use crate::{Binding, Callee, Completion, JsString, Value, evaluate_call};

/// A call of something named `eval`, which is a direct one if that is the original function.
///
/// `scopes` has what is around the call, innermost first. A text says what the next values are:
///
/// - `scope`: a scope starts, with the variables that follow.
/// - `function`: the same for the variables of a function. Then come `arrow` if it is one, `target`
///   if it has a `new.target`, `super` if it can use that,
///   `derived` for a derived class's constructor, and `initializer` for one of a field.
/// - `var x`, `let x`, `const x`, `name x` (of a function expression) or `catch x`: a variable, with a
///   function that reads it and one that assigns it. Names that start with `%` or `#` are what
///   [`super::compile`] looks for.
/// - `with`: the object of a `with` statement.
/// - `evaluated`: the object with what `eval` declares in the function, or `parameters` for one in
///   its parameters.
pub fn evaluate_in_scopes(
    callee: &Callee,
    arguments: &[Value],
    source: &str,
    is_strict: bool,
    scopes: &[Value],
) -> Completion {
    if !is_eval(&callee.function) {
        return evaluate_call(callee, arguments, source);
    }
    match arguments.first() {
        Some(Value::String(code)) => evaluate_directly(code, is_strict, read(scopes)),
        code => Ok(code.cloned().unwrap_or_default()),
    }
}

/// A scope that is being read, with the functions for its variables.
struct Reading {
    layout: Layout,
    accessors: Vec<Value>,
}

impl Reading {
    fn finish(self) -> Scope {
        let binding = Binding::scope(0, self.accessors.len());
        for (slot, value) in self.accessors.into_iter().enumerate() {
            binding.slot(slot).initialize(value);
        }
        Scope {
            binding,
            layout: Rc::new(self.layout),
        }
    }
}

pub(super) fn read(values: &[Value]) -> Vec<Scope> {
    let mut found = Vec::new();
    let mut reading: Option<Reading> = None;
    let mut values = values.iter();
    while let Some(Value::String(text)) = values.next() {
        let text = JsString::to_string(text);
        let mut words = text.split(' ');
        let mut next = || values.next().cloned().unwrap_or_default();
        let kind = match words.next().unwrap_or_default() {
            "var" => VariableKind::Var,
            "let" => VariableKind::Let,
            "name" => VariableKind::FunctionName,
            "catch" => VariableKind::Catch,
            "const" => VariableKind::Const,
            start => {
                found.extend(reading.take().map(Reading::finish));
                let flags: Vec<_> = words.collect();
                let kind = match start {
                    "with" => LayoutKind::With,
                    "evaluated" => LayoutKind::Evaluated,
                    "parameters" => LayoutKind::EvaluatedParameters,
                    _ => {
                        let is_function = start == "function";
                        let function = FunctionScope {
                            has_target: flags.contains(&"target"),
                            has_super: flags.contains(&"super"),
                            is_derived: flags.contains(&"derived"),
                            is_initializer: flags.contains(&"initializer"),
                        };
                        reading = Some(Reading {
                            layout: Layout {
                                function: (is_function && !flags.contains(&"arrow"))
                                    .then_some(function),
                                starts_variables: is_function,
                                ..Layout::new(LayoutKind::Outside)
                            },
                            accessors: Vec::new(),
                        });
                        continue;
                    }
                };
                found.push(Scope {
                    binding: Binding::new(next()),
                    layout: Rc::new(Layout::new(kind)),
                });
                continue;
            }
        };
        if let (Some(reading), Some(name)) = (&mut reading, words.next()) {
            reading.layout.declare(name, kind);
            reading.accessors.extend([next(), next()]);
        }
    }
    found.extend(reading.map(Reading::finish));
    // The runtime keeps them outermost first.
    found.reverse();
    found
}

//! Constructors that only pass on what they get.
//!
//! For targets before ES2022, TypeScript makes `class Square extends Shape { side = 3 }` into
//! `class Square extends Shape { constructor(...args) { super(...args); this.side = 3; } }`. With
//! the parameters that the constructor of `Shape` has instead of `args`, calls of both can be
//! direct, and each argument has a type of its own.

use oxc_allocator::{Allocator, ArenaVec, GetAllocator as _};
use oxc_ast::{
    ast::{
        Argument, BindingPattern, CallExpression, Class, ClassElement, Expression, FormalParameter,
        Function, IdentifierReference, Program, Statement,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::Scoping;
use oxc_span::SPAN;
use oxc_str::Ident;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    module::{Graph, Links, Module, Variable},
    rests::Arguments,
    statics::resolve,
};

/// The start of the names of these parameters.
const PARAMETER: &str = ".forwarded";

/// Whether a parameter is one of those. They don't count for the `length` of the class.
pub fn is_forwarded(parameter: &BindingPattern<'_>) -> bool {
    matches!(parameter, BindingPattern::BindingIdentifier(id) if id.name.starts_with(PARAMETER))
}

/// The classes with such constructors.
#[derive(Debug, Default)]
pub struct Forwards {
    /// How many parameters their constructors need.
    classes: FxHashMap<Variable, usize>,
}

/// What is known of a class.
enum Constructor {
    /// It takes this many arguments and can't see whether there are more or fewer.
    Takes(usize),
    /// It passes them on to that of the class it extends.
    Forwards(Variable),
    /// The same for one of the language's classes of errors.
    Error,
    Other,
}

impl Forwards {
    /// Finds these classes in `graph`.
    pub fn find(graph: &Graph<'_>, links: &[Links]) -> Self {
        let mut constructors = FxHashMap::default();
        let mut written = Vec::new();
        for (place, module) in graph.0.iter().enumerate() {
            let mut classes = Classes {
                module,
                links: &links[place],
                place,
                constructors: &mut constructors,
                written: &mut written,
            };
            classes.visit_program(module.program);
        }
        let mut other_parents = FxHashSet::default();
        if !written.is_empty() {
            for (place, module) in graph.0.iter().enumerate() {
                let mut parents = Parents {
                    module,
                    links: &links[place],
                    place,
                    found: &mut other_parents,
                };
                parents.visit_program(module.program);
            }
        }
        let count = |class: Variable| {
            let mut class = class;
            // Import cycles can't make a class extend itself, but limit this anyway.
            for _ in 0..=constructors.len() {
                if other_parents.contains(&class) {
                    return None;
                }
                match constructors.get(&class)? {
                    Constructor::Takes(count) => return Some(*count),
                    Constructor::Forwards(parent) => class = *parent,
                    // The message and the options.
                    Constructor::Error => return Some(2),
                    Constructor::Other => return None,
                }
            }
            None
        };
        let classes = written.iter().map(|class| (*class, count(*class)));
        Self {
            classes: classes
                .filter_map(|(class, count)| Some((class, count?)))
                .collect(),
        }
    }

    /// The modules that [`Forwards::lower`] changes.
    pub fn modules(&self) -> impl Iterator<Item = usize> {
        self.classes.keys().map(|(place, _)| *place)
    }

    /// Changes the constructors in a copy of the module at `place`, which has the symbols of the
    /// original.
    pub fn lower<'a>(&self, allocator: &'a Allocator, program: &mut Program<'a>, place: usize) {
        let mut lowering = Lowering {
            ast: AstBuilder::from_program(allocator, program),
            forwards: self,
            place,
        };
        lowering.visit_program(program);
    }
}

/// The constructor of a class.
fn constructor<'e, 'a>(it: &'e Class<'a>) -> Option<&'e Function<'a>> {
    it.body.body.iter().find_map(|it| match it {
        ClassElement::MethodDefinition(it) if it.kind.is_constructor() => Some(&*it.value),
        _ => None,
    })
}

/// Whether a constructor has no parameter but a rest parameter, which it only passes on.
fn forwards(it: &Function<'_>, scoping: &Scoping) -> bool {
    let Some(rest) = &it.params.rest else {
        return false;
    };
    let BindingPattern::BindingIdentifier(id) = &rest.rest.argument else {
        return false;
    };
    let is_used_once = id
        .symbol_id
        .get()
        .is_some_and(|it| scoping.get_resolved_reference_ids(it).len() == 1);
    let first = it.body.as_ref().and_then(|it| it.statements.first());
    let Some(Statement::ExpressionStatement(first)) = first else {
        return false;
    };
    let Expression::CallExpression(call) = &first.expression else {
        return false;
    };
    it.params.items.is_empty()
        && is_used_once
        && matches!(call.callee, Expression::Super(_))
        && matches!(call.arguments.as_slice(), [Argument::SpreadElement(it)]
            if matches!(&it.argument, Expression::Identifier(it) if it.name == id.name))
        && !Arguments::are_in(it)
}

struct Classes<'c, 'a> {
    module: &'c Module<'a>,
    links: &'c Links,
    place: usize,
    constructors: &'c mut FxHashMap<Variable, Constructor>,
    /// Those that could change.
    written: &'c mut Vec<Variable>,
}

impl Classes<'_, '_> {
    /// What a class without a constructor of its own passes the arguments to.
    fn parent(&self, it: &Class<'_>) -> Constructor {
        let Some(heritage) = &it.heritage else {
            return Constructor::Takes(0);
        };
        let Expression::Identifier(id) = &heritage.expression else {
            return Constructor::Other;
        };
        match resolve(self.module, self.links, self.place, id) {
            Some(parent) => Constructor::Forwards(parent),
            None if is_error(id) => Constructor::Error,
            None => Constructor::Other,
        }
    }
}

/// Whether a global with this name is a class of errors that takes a message and options.
fn is_error(it: &IdentifierReference<'_>) -> bool {
    matches!(
        it.name.as_str(),
        "Error"
            | "EvalError"
            | "RangeError"
            | "ReferenceError"
            | "SyntaxError"
            | "TypeError"
            | "URIError"
    )
}

impl<'a> Visit<'a> for Classes<'_, 'a> {
    fn visit_class(&mut self, it: &Class<'a>) {
        walk::walk_class(self, it);
        let symbol = it.id.as_ref().and_then(|id| id.symbol_id.get());
        let Some(symbol) = symbol.filter(|_| it.is_declaration()) else {
            return;
        };
        let scoping = &self.module.scoping;
        let own = constructor(it);
        let is_written = own.is_some_and(|it| forwards(it, scoping));
        let constructor = match own {
            _ if scoping.symbol_is_mutated(symbol) => Constructor::Other,
            Some(own) if !is_written => {
                if own.params.rest.is_some() || Arguments::are_in(own) {
                    Constructor::Other
                } else {
                    Constructor::Takes(own.params.items.len())
                }
            }
            _ => self.parent(it),
        };
        let class = (self.place, symbol);
        if is_written && !self.module.is_library {
            self.written.push(class);
        }
        self.constructors.insert(class, constructor);
    }
}

/// Finds the classes that the program could make extend something else.
struct Parents<'p, 'a> {
    module: &'p Module<'a>,
    links: &'p Links,
    place: usize,
    found: &'p mut FxHashSet<Variable>,
}

impl<'a> Visit<'a> for Parents<'_, 'a> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(callee) = &it.callee
            && callee.property.name == "setPrototypeOf"
            && let Some(Argument::Identifier(id)) = it.arguments.first()
        {
            self.found
                .extend(resolve(self.module, self.links, self.place, id));
        }
        walk::walk_call_expression(self, it);
    }
}

struct Lowering<'l, 'a> {
    ast: AstBuilder<'a>,
    forwards: &'l Forwards,
    place: usize,
}

impl<'a> Lowering<'_, 'a> {
    fn lower(&self, it: &mut Function<'a>, count: usize) {
        let ast = &self.ast;
        let names = (0..count).map(|index| format!("{PARAMETER}{index}"));
        let names: Vec<_> = names.map(|name| Ident::from_str_in(&name, ast)).collect();
        let Some(body) = &mut it.body else { return };
        let Some(Statement::ExpressionStatement(first)) = body.statements.first_mut() else {
            return;
        };
        let Expression::CallExpression(call) = &mut first.expression else {
            return;
        };
        let arguments = names
            .iter()
            .map(|name| Argument::from(Expression::new_identifier(SPAN, *name, ast)));
        call.arguments = ArenaVec::from_iter_in(arguments, &ast.allocator());
        it.params.rest = None;
        for name in names {
            let pattern = BindingPattern::new_binding_identifier(SPAN, name, ast);
            it.params
                .items
                .push(FormalParameter::new_plain(SPAN, pattern, ast));
        }
    }
}

impl<'a> VisitMut<'a> for Lowering<'_, 'a> {
    fn visit_class(&mut self, it: &mut Class<'a>) {
        let symbol = it.id.as_ref().and_then(|id| id.symbol_id.get());
        let count = symbol.and_then(|it| self.forwards.classes.get(&(self.place, it)));
        if let Some(count) = count.copied() {
            for element in &mut it.body.body {
                if let ClassElement::MethodDefinition(it) = element
                    && it.kind.is_constructor()
                {
                    self.lower(&mut it.value, count);
                }
            }
        }
        walk_mut::walk_class(self, it);
    }
}

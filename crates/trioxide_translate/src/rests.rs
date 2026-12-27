//! Functions with rest parameters, as functions that take a list.
//!
//! `function sum(...all) { … }` becomes `function sum(all) { … }`, and `sum(a, ...others)` becomes
//! `sum([a, ...others])`, in other modules too. This is only done if the program does nothing
//! with the function but call it, so that nothing can tell the difference. The list and what it
//! holds can then be typed as those of any other parameter. Functions that pass the arguments on to
//! code that isn't known take them as they are instead, see `slices`.

use oxc_allocator::{Allocator, ArenaVec, CloneIn as _, TakeIn as _};
use oxc_ast::{
    ast::{
        Argument, ArrayExpressionElement, ArrowFunctionExpression, BindingIdentifier,
        BindingPattern, CallExpression, ExportSpecifier, Expression, FormalParameter,
        FormalParameters, Function, IdentifierReference, Program, VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::SPAN;
use oxc_syntax::{operator::UnaryOperator, scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    copies::{Changed, Parse, install},
    module::{Graph, Links, Module, Variable},
    slices,
    statics::resolve,
};

/// The functions whose rest parameters can become lists.
#[derive(Debug, Default)]
pub struct Rests {
    /// How many parameters each has before the last.
    functions: FxHashMap<Variable, usize>,
    /// The modules that have such functions or call them.
    modules: FxHashSet<usize>,
}

impl Rests {
    /// Finds these functions in `graph`.
    pub fn find(graph: &Graph<'_>, links: &[Links]) -> Self {
        let mut functions = FxHashMap::default();
        let own = || {
            let modules = graph.0.iter().enumerate();
            modules.filter(|(_, module)| !module.is_library)
        };
        for (place, module) in own() {
            let mut declared = Declared {
                module,
                links: &links[place],
                functions: Vec::new(),
            };
            declared.visit_program(module.program);
            let found = declared.functions.into_iter();
            functions.extend(found.map(|(symbol, count)| ((place, symbol), count)));
        }
        if functions.is_empty() {
            return Self::default();
        }
        let mut uses = Vec::new();
        let mut escaped = FxHashSet::default();
        for (place, module) in graph.0.iter().enumerate() {
            let mut calls = Calls {
                module,
                links: &links[place],
                place,
                functions: &functions,
                called: FxHashSet::default(),
                escaped: &mut escaped,
            };
            calls.visit_program(module.program);
            uses.extend(calls.called.into_iter().map(|function| (place, function)));
        }
        functions.retain(|function, _| !escaped.contains(function));
        let kept = slices::passed_on(&graph.0, links, &functions);
        functions.retain(|function, _| !kept.contains(function));
        let homes = functions.keys().map(|(place, _)| *place);
        let users = uses.iter().filter(|(_, it)| functions.contains_key(it));
        let modules = homes.chain(users.map(|(place, _)| *place)).collect();
        Self { functions, modules }
    }

    /// The modules that [`Rests::lower`] changes.
    pub fn modules(&self) -> impl Iterator<Item = usize> {
        self.modules.iter().copied()
    }

    /// Changes the functions and calls in a copy of the module at `place`, which has the
    /// references and symbols of the original.
    pub fn lower<'a>(
        &self,
        allocator: &'a Allocator,
        program: &mut Program<'a>,
        module: &Module<'_>,
        links: &Links,
        place: usize,
    ) {
        if !self.modules.contains(&place) {
            return;
        }
        let mut lowering = Lowering {
            ast: AstBuilder::from_program(allocator, program),
            rests: self,
            module,
            links,
            place,
        };
        lowering.visit_program(program);
    }
}

/// Does the same once more, for functions that were static methods. Returns which modules changed.
pub fn lower_moved<'a>(
    allocator: &'a Allocator,
    graph: &mut Graph<'a>,
    links: &[Links],
    parse: &Parse<'_, 'a>,
) -> Option<Vec<usize>> {
    let rests = Rests::find(graph, links);
    let mut places: Vec<usize> = rests.modules().collect();
    if places.is_empty() {
        return None;
    }
    places.sort_unstable();
    let changed = places.iter().map(|&place| {
        let module = &graph.0[place];
        let program = allocator.alloc(module.program.clone_in_with_semantic_ids(allocator));
        rests.lower(allocator, program, module, &links[place], place);
        Changed {
            place,
            program,
            requests: Vec::new(),
            exports: Vec::new(),
        }
    });
    let changed = changed.collect();
    install(graph, changed, parse)?;
    Some(places)
}

/// How many parameters are before the rest parameter, if that has a name of its own and nothing
/// in the function sees how many arguments there were.
fn count(parameters: &FormalParameters<'_>, visit: impl FnOnce(&mut Arguments)) -> Option<usize> {
    let rest = parameters.rest.as_ref()?;
    let is_plain = rest.rest.argument.is_binding_identifier() && rest.decorators.is_empty();
    let mut arguments = Arguments(false);
    visit(&mut arguments);
    (is_plain && !arguments.0).then_some(parameters.items.len())
}

fn count_of_function(it: &Function<'_>) -> Option<usize> {
    count(&it.params, |found| {
        walk::walk_function(found, it, ScopeFlags::Function);
    })
}

/// Finds out whether a function mentions `arguments`.
pub struct Arguments(bool);

impl Arguments {
    pub fn are_in(it: &Function<'_>) -> bool {
        let mut found = Self(false);
        walk::walk_function(&mut found, it, ScopeFlags::Function);
        found.0
    }
}

impl<'a> Visit<'a> for Arguments {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.0 |= matches!(it.name.as_str(), "arguments" | "eval");
    }
}

/// Finds the functions of a module with rest parameters that only one name stands for.
struct Declared<'d, 'a> {
    module: &'d Module<'a>,
    links: &'d Links,
    functions: Vec<(SymbolId, usize)>,
}

impl Declared<'_, '_> {
    fn add(&mut self, id: &BindingIdentifier<'_>, count: Option<usize>) {
        let (Some(symbol), Some(count)) = (id.symbol_id.get(), count) else {
            return;
        };
        let scoping = &self.module.scoping;
        let is_other = scoping.symbol_is_mutated(symbol)
            || !scoping.symbol_redeclarations(symbol).is_empty()
            || self.links.opaque.contains(&symbol);
        if !is_other {
            self.functions.push((symbol, count));
        }
    }
}

impl<'a> Visit<'a> for Declared<'_, 'a> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if let Some(id) = &it.id
            && it.is_declaration()
        {
            self.add(id, count_of_function(it));
        }
        walk::walk_function(self, it, flags);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.id {
            let count = match &it.init {
                Some(Expression::ArrowFunctionExpression(function)) => {
                    count(&function.params, |found| {
                        walk::walk_arrow_function_expression(found, function);
                    })
                }
                // With a name of its own it could be used by that too.
                Some(Expression::FunctionExpression(function)) if function.id.is_none() => {
                    count_of_function(function)
                }
                _ => None,
            };
            self.add(id, count);
        }
        walk::walk_variable_declarator(self, it);
    }
}

/// Finds the calls of the functions, and those that are used in other ways.
struct Calls<'f, 'a> {
    module: &'f Module<'a>,
    links: &'f Links,
    place: usize,
    functions: &'f FxHashMap<Variable, usize>,
    called: FxHashSet<Variable>,
    escaped: &'f mut FxHashSet<Variable>,
}

impl<'a> Visit<'a> for Calls<'_, 'a> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let function = match &it.callee {
            Expression::Identifier(id) if !it.optional => {
                resolve(self.module, self.links, self.place, id)
            }
            _ => None,
        };
        let Some((function, count)) = function.and_then(|it| Some((it, *self.functions.get(&it)?)))
        else {
            walk::walk_call_expression(self, it);
            return;
        };
        self.called.insert(function);
        // How many a spread gives is only known when it runs.
        if it.arguments.iter().take(count).any(Argument::is_spread) {
            self.escaped.insert(function);
        }
        for argument in &it.arguments {
            self.visit_argument(argument);
        }
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.escaped
            .extend(resolve(self.module, self.links, self.place, it));
    }

    /// The graph's links say how other modules use what this exports.
    fn visit_export_specifier(&mut self, _: &ExportSpecifier<'a>) {}
}

struct Lowering<'l, 'a> {
    ast: AstBuilder<'a>,
    rests: &'l Rests,
    module: &'l Module<'l>,
    links: &'l Links,
    place: usize,
}

impl<'a> Lowering<'_, 'a> {
    fn has(&self, id: &BindingIdentifier<'a>) -> bool {
        let symbol = id.symbol_id.get();
        symbol.is_some_and(|it| self.rests.functions.contains_key(&(self.place, it)))
    }

    /// Makes the rest parameter one like the others.
    fn lower_parameters(&self, it: &mut FormalParameters<'a>) {
        if let Some(rest) = &mut it.rest {
            let pattern = rest.rest.argument.take_in(&self.ast);
            it.items
                .push(FormalParameter::new_plain(rest.span, pattern, &self.ast));
            it.rest = None;
        }
    }
}

impl<'a> VisitMut<'a> for Lowering<'_, 'a> {
    fn visit_function(&mut self, it: &mut Function<'a>, flags: ScopeFlags) {
        walk_mut::walk_function(self, it, flags);
        if it.is_declaration() && it.id.as_ref().is_some_and(|id| self.has(id)) {
            self.lower_parameters(&mut it.params);
        }
    }

    fn visit_variable_declarator(&mut self, it: &mut VariableDeclarator<'a>) {
        walk_mut::walk_variable_declarator(self, it);
        if !matches!(&it.id, BindingPattern::BindingIdentifier(id) if self.has(id)) {
            return;
        }
        match &mut it.init {
            Some(Expression::ArrowFunctionExpression(function)) => {
                let function: &mut ArrowFunctionExpression<'a> = function;
                self.lower_parameters(&mut function.params);
            }
            Some(Expression::FunctionExpression(function)) => {
                self.lower_parameters(&mut function.params);
            }
            _ => {}
        }
    }

    fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
        walk_mut::walk_call_expression(self, it);
        let Expression::Identifier(id) = &it.callee else {
            return;
        };
        let function = resolve(self.module, self.links, self.place, id);
        let count = function.and_then(|it| self.rests.functions.get(&it));
        let Some(count) = count.copied() else { return };
        let ast = &self.ast;
        let mut arguments = it.arguments.take_in(ast).into_iter();
        let mut given: Vec<Argument<'a>> = arguments.by_ref().take(count).collect();
        given.resize_with(count, || {
            let zero = Expression::new_numeric_literal(SPAN, 0.0, None, ast);
            Expression::new_unary_expression(SPAN, UnaryOperator::Void, zero, ast).into()
        });
        let others = arguments.map(|it| match it {
            Argument::SpreadElement(it) => ArrayExpressionElement::SpreadElement(it),
            it => it.into_expression().into(),
        });
        let list = ArenaVec::from_iter_in(others, ast);
        given.push(Expression::new_array_expression(SPAN, list, ast).into());
        it.arguments = ArenaVec::from_iter_in(given, ast);
    }
}

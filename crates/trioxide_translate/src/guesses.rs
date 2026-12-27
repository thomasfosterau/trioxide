//! Copies the code of functions for the class that an unknown parameter is an instance of, most
//! likely.
//!
//! ```js
//! function Row(renderer, props) {
//!     renderer.component((renderer) => renderer.push(`<td>${props.name}</td>`));
//! }
//! ```
//!
//! Something calls `Row` that nothing is known of, so its parameters can be any value. But of all
//! classes in the program only one, `Renderer`, has a method `component`. So the code becomes
//!
//! ```js
//! if (renderer instanceof Renderer) {
//!     const it = renderer; // Declared to be a `Renderer`.
//!     it.component((renderer) => renderer.push(`<td>${props.name}</td>`));
//! } else {
//!     renderer.component((renderer) => renderer.push(`<td>${props.name}</td>`));
//! }
//! ```
//!
//! and the first copy calls the methods directly. Both do the same, so that a wrong guess only
//! costs the test. Engines find such classes when the program runs, and then need the same test.
//! Only classes whose instances are structs that unknown code sees count, as the test is a
//! comparison for those, and nothing unknown can be an instance of another struct.

use std::collections::{BTreeMap, BTreeSet};

use oxc_allocator::{Allocator, ArenaVec, CloneIn as _, GetAllocator as _, TakeIn as _};
use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, ArrowFunctionExpression, BindingPattern, BlockStatement, Class,
        ClassElement, Expression, FormalParameters, Function, FunctionBody, IdentifierReference,
        Statement, VariableDeclarationKind, VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::{GetSpan as _, SPAN};
use oxc_str::Ident;
use oxc_syntax::{
    node::NodeId,
    operator::{BinaryOperator, LogicalOperator},
    reference::ReferenceId,
    scope::{ScopeFlags, ScopeId},
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    analysis::{Analysis, Type},
    copies::{Analyse, Changed, Parse, install},
    declared::instance_name,
    module::{Graph, Module},
    statics::{hidden_export, import, original_name, specifier},
    structs::Form,
};

/// How long the source of a function may be that is copied, and that of all.
const LONGEST: usize = 12_000;
const MOST: usize = 200_000;

/// What the names of variables for a guess start with.
const GUESSED: &str = ".guessed.";

/// A class that a parameter could be an instance of.
struct Candidate {
    /// Where its module is in the graph.
    place: usize,
    name: String,
    methods: FxHashSet<String>,
    /// The names of its other public members.
    fields: FxHashSet<String>,
}

/// A parameter whose class is guessed.
struct Guess {
    symbol: SymbolId,
    name: String,
    class: usize,
}

/// Whether objects of the language, or of any program, have methods with this name. They say
/// nothing about a class.
fn is_common(method: &str) -> bool {
    matches!(
        method,
        "add"
            | "append"
            | "apply"
            | "at"
            | "bind"
            | "call"
            | "catch"
            | "clear"
            | "close"
            | "concat"
            | "delete"
            | "end"
            | "entries"
            | "every"
            | "exec"
            | "fill"
            | "filter"
            | "finally"
            | "find"
            | "findIndex"
            | "flat"
            | "flatMap"
            | "forEach"
            | "get"
            | "has"
            | "hasOwnProperty"
            | "includes"
            | "indexOf"
            | "join"
            | "keys"
            | "lastIndexOf"
            | "map"
            | "match"
            | "next"
            | "on"
            | "once"
            | "pop"
            | "push"
            | "read"
            | "reduce"
            | "remove"
            | "replace"
            | "reset"
            | "return"
            | "reverse"
            | "set"
            | "shift"
            | "slice"
            | "some"
            | "sort"
            | "splice"
            | "split"
            | "start"
            | "stop"
            | "test"
            | "then"
            | "throw"
            | "toJSON"
            | "toString"
            | "trim"
            | "unshift"
            | "update"
            | "valueOf"
            | "values"
            | "write"
    )
}

/// The classes of a program that such parameters can be instances of.
fn candidates(graph: &Graph<'_>, analyses: &[Analysis]) -> Vec<Candidate> {
    let mut found: Vec<Candidate> = Vec::new();
    let mut names: BTreeMap<String, usize> = BTreeMap::new();
    for (place, module) in graph.0.iter().enumerate() {
        if module.is_library {
            continue;
        }
        for node in module.nodes.iter() {
            if let AstKind::Class(it) = node.kind()
                && let Some(id) = &it.id
            {
                *names.entry(original_name(&id.name).to_owned()).or_default() += 1;
            }
        }
        // Code could change what its variables hold.
        if module.runs_code {
            continue;
        }
        let Some(all) = analyses.first().map(|it| &it.structs.all) else {
            continue;
        };
        for structure in all
            .iter()
            .filter(|it| it.is_opened && it.form == Form::Class)
        {
            let Some(class) = structure.classes.first().filter(|it| it.module == place) else {
                continue;
            };
            let Some(node) = class.node else { continue };
            let AstKind::Class(it) = module.nodes.kind(node) else {
                continue;
            };
            let Some(name) = it.id.as_ref().map(|it| it.name) else {
                continue;
            };
            if !is_variable_of(module, &name, node) {
                continue;
            }
            // One could be `Symbol.hasInstance`, which decides what `instanceof` returns.
            let mut elements = it.body.body.iter();
            if elements.any(|it| it.r#static() && it.computed()) {
                continue;
            }
            let mut methods = FxHashSet::default();
            let mut fields = FxHashSet::default();
            for element in it.body.body.iter().filter(|it| !it.r#static()) {
                let Some(key) = element.static_name() else {
                    continue;
                };
                match element {
                    ClassElement::MethodDefinition(it) if it.kind.is_method() => {
                        methods.insert(key.display().to_string());
                    }
                    _ => {
                        fields.insert(key.display().to_string());
                    }
                }
            }
            fields.extend(structure.fields.iter().map(|it| it.name.clone()));
            found.push(Candidate {
                place,
                name: name.to_string(),
                methods,
                fields,
            });
        }
    }
    found.retain(|it| names.get(&it.name) == Some(&1));
    found
}

/// Whether the variable of a module with this name always holds the class at `node`, once it has a
/// value.
fn is_variable_of(module: &Module<'_>, name: &str, node: NodeId) -> bool {
    let scoping = &module.scoping;
    let Some(symbol) = scoping.get_root_binding(Ident::from(name)) else {
        return false;
    };
    let declaration = scoping.symbol_declaration(symbol);
    let is_own = declaration == node
        || matches!(
            module.nodes.kind(declaration),
            AstKind::VariableDeclarator(VariableDeclarator {
                init: Some(Expression::ClassExpression(it)),
                ..
            }) if it.node_id.get() == node
        );
    is_own && !scoping.symbol_is_mutated(symbol) && scoping.symbol_redeclarations(symbol).is_empty()
}

/// Changes `graph` so that such functions have both copies, and returns what it is then. `None` if
/// there are none.
pub fn guess<'a>(
    allocator: &'a Allocator,
    graph: &mut Graph<'a>,
    analyses: &[Analysis],
    analyse: &Analyse<'_>,
    parse: &Parse<'_, 'a>,
) -> Option<Vec<Analysis>> {
    let classes = candidates(graph, analyses);
    if classes.is_empty() {
        return None;
    }
    let mut changed = Vec::new();
    let mut exported: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    let mut guessed = BTreeSet::new();
    let mut left = MOST;
    for (place, (module, analysis)) in graph.0.iter().zip(analyses).enumerate() {
        if module.is_library || module.runs_code {
            continue;
        }
        let mut finder = Finder {
            place,
            module,
            analysis,
            classes: &classes,
            left: &mut left,
            found: FxHashMap::default(),
        };
        finder.visit_program(module.program);
        let found = finder.found;
        if found.is_empty() {
            continue;
        }
        let program = allocator.alloc(module.program.clone_in_with_semantic_ids(allocator));
        let ast = AstBuilder::from_program(allocator, program);
        let mut used = BTreeSet::new();
        for it in found.values().flatten() {
            let class = &classes[it.class];
            guessed.insert((class.place, class.name.as_str()));
            if classes[it.class].place != place {
                used.insert(it.class);
                exported
                    .entry(classes[it.class].place)
                    .or_default()
                    .insert(it.class);
            }
        }
        let mut copier = Copier {
            ast,
            allocator,
            module,
            place,
            classes: &classes,
            found,
        };
        copier.visit_program(program);
        let ast = AstBuilder::from_program(allocator, program);
        let mut requests = BTreeMap::new();
        let mut body = Vec::new();
        for class in used {
            let it = &classes[class];
            let from = specifier(it.place);
            body.push(import(&ast, &from, &hidden_export(&it.name), &imported(it)));
            requests.insert(from, it.place);
        }
        body.extend(program.body.take_in(&ast));
        program.body = ArenaVec::from_iter_in(body, &ast.allocator());
        changed.push(Changed {
            place,
            program,
            requests: requests.into_iter().collect(),
            exports: Vec::new(),
        });
    }
    if changed.is_empty() {
        return None;
    }
    for (home, used) in exported {
        let exports = used.into_iter().map(|it| {
            let name = &classes[it].name;
            (hidden_export(name), name.clone())
        });
        if let Some(it) = changed.iter_mut().find(|it| it.place == home) {
            it.exports = exports.collect();
        } else {
            let program = &graph.0[home].program;
            changed.push(Changed {
                place: home,
                program: allocator.alloc(program.clone_in_with_semantic_ids(allocator)),
                requests: Vec::new(),
                exports: exports.collect(),
            });
        }
    }
    let places: Vec<usize> = changed.iter().map(|it| it.place).collect();
    let originals = install(graph, changed, parse)?;
    let analyses = analyse(graph, &places);
    // The other copy of a function still counts as code that doesn't know the instances it uses, so
    // a class that few use can stop being a struct.
    if guessed.is_subset(&structs(&analyses)) {
        return Some(analyses);
    }
    for (place, original) in originals {
        graph.0[place].replace(original);
    }
    graph.resolve_required();
    None
}

/// Whether a block is the copy of a function's code for the classes that were guessed.
pub fn is_guess(block: &BlockStatement<'_>) -> bool {
    matches!(
        block.body.first(),
        Some(Statement::VariableDeclaration(it))
            if it.declarations.first().is_some_and(|it| {
                let name = it.id.get_binding_identifier();
                name.is_some_and(|it| it.name.starts_with(GUESSED))
            })
    )
}

/// What another module calls a class.
fn imported(class: &Candidate) -> String {
    format!("{}.{}", class.place, class.name)
}

/// The classes that are structs.
fn structs(analyses: &[Analysis]) -> BTreeSet<(usize, &str)> {
    let all = analyses.first().into_iter();
    all.flat_map(|it| it.structs.all.iter())
        .flat_map(|it| &it.classes)
        .map(|it| (it.module, it.name.as_str()))
        .collect()
}

/// Finds the functions, by their nodes.
struct Finder<'s, 'a> {
    place: usize,
    module: &'s Module<'a>,
    analysis: &'s Analysis,
    classes: &'s [Candidate],
    /// How much more can be copied.
    left: &'s mut usize,
    found: FxHashMap<NodeId, Vec<Guess>>,
}

impl<'a> Finder<'_, 'a> {
    /// Notes a function if there is a guess for any of its parameters.
    fn note(
        &mut self,
        node: NodeId,
        scope: ScopeId,
        parameters: &FormalParameters<'a>,
        body: &FunctionBody<'a>,
    ) {
        let length = body.span.size() as usize;
        let scoping = &self.module.scoping;
        // In sloppy code, `arguments` can change parameters, and a function in a block is a
        // variable of the function around it too.
        if length > LONGEST.min(*self.left) || !scoping.scope_flags(scope).is_strict_mode() {
            return;
        }
        let guesses: Vec<Guess> = parameters
            .items
            .iter()
            .filter_map(|it| match &it.pattern {
                BindingPattern::BindingIdentifier(id) => {
                    let symbol = id.symbol_id.get()?;
                    Some(Guess {
                        symbol,
                        name: id.name.to_string(),
                        class: self.class(symbol)?,
                    })
                }
                _ => None,
            })
            .collect();
        let has_classes = || {
            let mut classes = Classes(false);
            classes.visit_function_body(body);
            classes.0
        };
        let is_shadowed = |it: &Guess| {
            let class = &self.classes[it.class];
            class.place == self.place && {
                let name = Ident::from(class.name.as_str());
                scoping.find_binding(scope, name) != scoping.get_root_binding(name)
            }
        };
        if !guesses.is_empty() && !guesses.iter().any(is_shadowed) && !has_classes() {
            *self.left -= length;
            self.found.insert(node, guesses);
        }
    }

    /// The only class whose instances have all members that the program uses of a parameter, if
    /// nothing is known of that.
    fn class(&self, symbol: SymbolId) -> Option<usize> {
        let scoping = &self.module.scoping;
        let nodes = &self.module.nodes;
        if scoping.symbol_is_mutated(symbol) || !scoping.symbol_redeclarations(symbol).is_empty() {
            return None;
        }
        let mut called = FxHashSet::default();
        let mut read = FxHashSet::default();
        for reference in scoping.get_resolved_references(symbol) {
            let node = reference.node_id();
            let AstKind::IdentifierReference(id) = nodes.kind(node) else {
                return None;
            };
            if !self.is_unknown(id) {
                return None;
            }
            let member = nodes.parent_id(node);
            match nodes.kind(member) {
                AstKind::StaticMemberExpression(it) if it.object.span() == id.span => {
                    let is_called = matches!(
                        nodes.parent_kind(member),
                        AstKind::CallExpression(call) if call.callee.span() == it.span
                    );
                    if is_called { &mut called } else { &mut read }.insert(it.property.name);
                }
                // It is an iterator, a dictionary or a list.
                AstKind::ComputedMemberExpression(it) if it.object.span() == id.span => {
                    return None;
                }
                _ => {}
            }
        }
        if called.iter().all(|it| is_common(it)) {
            return None;
        }
        let mut fitting = self.classes.iter().enumerate().filter(|(_, class)| {
            called.iter().all(|it| class.methods.contains(it.as_str()))
                && read.iter().all(|it| {
                    class.fields.contains(it.as_str()) || class.methods.contains(it.as_str())
                })
        });
        let (class, _) = fitting.next()?;
        fitting.next().is_none().then_some(class)
    }

    fn is_unknown(&self, id: &IdentifierReference<'a>) -> bool {
        let symbol = id
            .reference_id
            .get()
            .and_then(|it| self.module.scoping.get_reference(it).symbol_id());
        let variable = symbol.and_then(|it| self.analysis.variables.get(&it));
        variable.is_some_and(|it| it.ty == Type::Any)
    }
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        // The search for structs reads constructors, which have to assign all fields first.
        if let Some(body) = &it.body
            && !flags.is_constructor()
        {
            self.note(it.node_id.get(), it.scope_id(), &it.params, body);
        }
        // What is known of the parameters of the functions in it changes with the guess.
        if !self.found.contains_key(&it.node_id.get()) {
            walk::walk_function(self, it, flags);
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        if let ArrowFunctionBody::FunctionBody(body) = &it.body {
            self.note(it.node_id.get(), it.scope_id(), &it.params, body);
        }
        if !self.found.contains_key(&it.node_id.get()) {
            walk::walk_arrow_function_expression(self, it);
        }
    }
}

/// Whether code has classes. A copy would be another class.
struct Classes(bool);

impl<'a> Visit<'a> for Classes {
    fn visit_class(&mut self, _: &Class<'a>) {
        self.0 = true;
    }
}

struct Copier<'s, 'a> {
    ast: AstBuilder<'a>,
    allocator: &'a Allocator,
    module: &'s Module<'a>,
    place: usize,
    classes: &'s [Candidate],
    found: FxHashMap<NodeId, Vec<Guess>>,
}

impl<'a> Copier<'_, 'a> {
    fn copy(&self, node: NodeId, body: &mut FunctionBody<'a>) {
        let Some(guesses) = self.found.get(&node) else {
            return;
        };
        let ast = &self.ast;
        let name = |it: &str| Ident::from_str_in(it, ast);
        let mut names = FxHashMap::default();
        let mut statements = Vec::new();
        let mut test: Option<Expression<'a>> = None;
        for it in guesses {
            let class = &self.classes[it.class];
            let variable = name(&instance_name(
                &format!("{GUESSED}{}", it.name),
                &class.name,
            ));
            let references = self.module.scoping.get_resolved_reference_ids(it.symbol);
            names.extend(references.iter().map(|it| (*it, variable)));
            let value = || Expression::new_identifier(SPAN, name(&it.name), ast);
            let class = if class.place == self.place {
                name(&class.name)
            } else {
                name(&imported(class))
            };
            let class = Expression::new_identifier(SPAN, class, ast);
            let is_one = Expression::new_binary_expression(
                SPAN,
                value(),
                BinaryOperator::Instanceof,
                class,
                ast,
            );
            test = Some(match test.take() {
                Some(it) => {
                    Expression::new_logical_expression(SPAN, it, LogicalOperator::And, is_one, ast)
                }
                None => is_one,
            });
            let pattern = BindingPattern::new_binding_identifier(SPAN, variable, ast);
            let declarator =
                VariableDeclarator::new(SPAN, pattern, None, Some(value()), false, ast);
            statements.push(Statement::new_variable_declaration(
                SPAN,
                VariableDeclarationKind::Const,
                ArenaVec::from_iter_in([declarator], ast),
                false,
                ast,
            ));
        }
        let Some(test) = test else { return };
        let mut copy = body.statements.clone_in_with_semantic_ids(self.allocator);
        let mut renamer = Renamer { names };
        for it in &mut copy {
            renamer.visit_statement(it);
        }
        // Without the ids of the original's nodes.
        statements.extend(copy.iter().map(|it| it.clone_in(self.allocator)));
        let original = body.statements.take_in(ast);
        let block = |it: ArenaVec<'a, Statement<'a>>| Statement::new_block_statement(SPAN, it, ast);
        let copied = block(ArenaVec::from_iter_in(statements, &ast.allocator()));
        let both = Statement::new_if_statement(SPAN, test, copied, Some(block(original)), ast);
        body.statements = ArenaVec::from_iter_in([both], &ast.allocator());
    }
}

impl<'a> VisitMut<'a> for Copier<'_, 'a> {
    fn visit_function(&mut self, it: &mut Function<'a>, flags: ScopeFlags) {
        walk_mut::walk_function(self, it, flags);
        let node = it.node_id.get();
        if let Some(body) = &mut it.body {
            self.copy(node, body);
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &mut ArrowFunctionExpression<'a>) {
        walk_mut::walk_arrow_function_expression(self, it);
        let node = it.node_id.get();
        if let ArrowFunctionBody::FunctionBody(body) = &mut it.body {
            self.copy(node, body);
        }
    }
}

struct Renamer<'a> {
    names: FxHashMap<ReferenceId, Ident<'a>>,
}

impl<'a> VisitMut<'a> for Renamer<'a> {
    fn visit_identifier_reference(&mut self, it: &mut IdentifierReference<'a>) {
        if let Some(name) = it.reference_id.get().and_then(|it| self.names.get(&it)) {
            it.name = *name;
        }
    }
}

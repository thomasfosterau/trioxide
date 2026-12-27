//! Variables that hold functions of the language.
//!
//! After `var isArray = Array.isArray; var hasOwn = Object.prototype.hasOwnProperty`, calls like
//! `isArray(it)` and `hasOwn.call(it, name)` become `Array.isArray(it)` and
//! `Object.prototype.hasOwnProperty.call(it, name)`, in other modules too, so that everything after
//! this knows them. Only calls that the compiled program makes without the function's object change.

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        BindingPattern, CallExpression, Expression, IdentifierName, IdentifierReference, Program,
        StaticMemberExpression,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::{SPAN, Span};
use oxc_str::Str;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashMap;

use crate::{
    globals,
    module::{Graph, Links, Module, Variable},
    statics::resolve,
};

/// The variables of a program that hold functions of the language, or `Object`, `Array`, `Number`
/// and `Object.prototype`.
pub struct Natives<'g, 'a> {
    graph: &'g Graph<'a>,
    links: &'g [Links],
    paths: FxHashMap<Variable, Option<String>>,
    /// The modules that call such functions.
    modules: Vec<usize>,
}

impl<'g, 'a> Natives<'g, 'a> {
    /// Finds them, unless the program `is_changing` what those objects have.
    pub fn find(graph: &'g Graph<'a>, links: &'g [Links], is_changing: bool) -> Self {
        let mut natives = Self {
            graph,
            links,
            paths: FxHashMap::default(),
            modules: Vec::new(),
        };
        for (place, module) in graph.0.iter().enumerate() {
            // The names have to mean the language's own there.
            if is_changing || module.scoping.symbol_names().any(is_object) {
                continue;
            }
            let mut calls = Calls {
                natives: &mut natives,
                place,
                is_found: false,
            };
            calls.visit_program(module.program);
            if calls.is_found {
                natives.modules.push(place);
            }
        }
        natives
    }

    /// The modules that [`Natives::lower`] changes.
    pub fn modules(&self) -> impl Iterator<Item = usize> {
        self.modules.iter().copied()
    }

    /// Changes the calls in a copy of the module at `place`, which has the references and symbols
    /// of the original.
    pub fn lower<'b>(&mut self, allocator: &'b Allocator, program: &mut Program<'b>, place: usize) {
        if self.modules.contains(&place) {
            Lowering {
                ast: AstBuilder::from_program(allocator, program),
                natives: self,
                place,
            }
            .visit_program(program);
        }
    }

    /// What `it` calls, such as `Array.isArray`, if it does so through a variable.
    fn called(&mut self, it: &CallExpression<'_>, place: usize) -> Option<String> {
        if it.optional || it.arguments.iter().any(|it| it.as_expression().is_none()) {
            return None;
        }
        let path = match &it.callee {
            Expression::Identifier(id) => self.held(id, place)?,
            Expression::StaticMemberExpression(member) if !member.optional => {
                if !self.has_variable(&member.object, place) {
                    return None;
                }
                let object = self.path(&member.object, place)?;
                join(&object, &member.property.name)
            }
            _ => return None,
        };
        globals::is_direct(&path, it.arguments.len()).then_some(path)
    }

    /// Whether an expression like `prototype.hasOwnProperty` starts with a variable.
    fn has_variable(&self, it: &Expression<'_>, place: usize) -> bool {
        match it {
            Expression::Identifier(id) => {
                resolve(&self.graph.0[place], &self.links[place], place, id).is_some()
            }
            Expression::StaticMemberExpression(it) => self.has_variable(&it.object, place),
            _ => false,
        }
    }

    /// What an expression of the module at `place` always is, if that is such a function or object.
    fn path(&mut self, it: &Expression<'_>, place: usize) -> Option<String> {
        match it {
            Expression::Identifier(id) => {
                let module = &self.graph.0[place];
                let reference = module.scoping.get_reference(id.reference_id.get()?);
                match reference.symbol_id() {
                    Some(_) => self.held(id, place),
                    None => is_object(&id.name).then(|| id.name.to_string()),
                }
            }
            Expression::StaticMemberExpression(it) if !it.optional => {
                let name = it.property.name.as_str();
                let object = match &it.object {
                    // `{}.hasOwnProperty`.
                    Expression::ObjectExpression(it) if it.properties.is_empty() => {
                        "Object.prototype".to_owned()
                    }
                    object => self.path(object, place)?,
                };
                member(&object, name)
            }
            _ => None,
        }
    }

    /// What a variable always holds where the module at `place` uses it.
    fn held(&mut self, id: &IdentifierReference<'_>, place: usize) -> Option<String> {
        let variable = resolve(&self.graph.0[place], &self.links[place], place, id)?;
        self.variable(variable, (variable.0 == place).then_some(id.span))
    }

    fn variable(&mut self, variable: Variable, used: Option<Span>) -> Option<String> {
        let (place, symbol) = variable;
        let module: &Module<'_> = &self.graph.0[place];
        let node = module.scoping.symbol_declaration(symbol);
        let declarator = module.nodes.kind(node).as_variable_declarator()?;
        // Code before it may run before it has its value, and throws.
        if used.is_some_and(|used| used.start < declarator.span.end) {
            return None;
        }
        if let Some(known) = self.paths.get(&variable) {
            return known.clone();
        }
        // Until it is known, as it may refer to itself.
        self.paths.insert(variable, None);
        if !has_one_value(module, symbol) {
            return None;
        }
        let held = self.path(declarator.init.as_ref()?, place)?;
        let path = match &declarator.id {
            BindingPattern::BindingIdentifier(_) => Some(held),
            // `const { isArray } = Array`.
            BindingPattern::ObjectPattern(pattern) => pattern.properties.iter().find_map(|it| {
                let BindingPattern::BindingIdentifier(id) = &it.value else {
                    return None;
                };
                let name = it.key.static_name()?;
                let is_it = id.symbol_id.get() == Some(symbol);
                member(&held, name.as_str()?).filter(|_| is_it)
            }),
            _ => None,
        };
        self.paths.insert(variable, path.clone());
        path
    }
}

/// Whether a variable is only given a value where it is declared, and always there.
fn has_one_value(module: &Module<'_>, symbol: SymbolId) -> bool {
    let scoping = &module.scoping;
    if scoping.symbol_is_mutated(symbol) || !scoping.symbol_redeclarations(symbol).is_empty() {
        return false;
    }
    let mut parents = module
        .nodes
        .ancestor_kinds(scoping.symbol_declaration(symbol))
        .filter(|kind| {
            !matches!(
                kind,
                AstKind::VariableDeclaration(_) | AstKind::ExportDeclaration(_)
            )
        });
    // A `var` in a block may be used outside of it.
    !scoping
        .symbol_flags(symbol)
        .is_function_scoped_declaration()
        || matches!(
            parents.next(),
            Some(AstKind::Program(_) | AstKind::FunctionBody(_))
        )
}

fn is_object(name: &str) -> bool {
    matches!(name, "Object" | "Array" | "Number")
}

fn join(object: &str, name: &str) -> String {
    format!("{object}.{name}")
}

/// The path of a member that a variable can be followed through.
fn member(object: &str, name: &str) -> Option<String> {
    let is_known = match object {
        "Object" => name == "prototype" || globals::object_function(name).is_some(),
        "Object.prototype" => globals::prototype_function(name).is_some(),
        "Array" | "Number" => globals::is_direct(&join(object, name), 1),
        _ => false,
    };
    is_known.then(|| join(object, name))
}

/// Finds out whether a module has calls to change.
struct Calls<'n, 'g, 'a> {
    natives: &'n mut Natives<'g, 'a>,
    place: usize,
    is_found: bool,
}

impl<'a> Visit<'a> for Calls<'_, '_, '_> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.is_found = self.is_found || self.natives.called(it, self.place).is_some();
        walk::walk_call_expression(self, it);
    }
}

struct Lowering<'n, 'g, 'm, 'a> {
    ast: AstBuilder<'a>,
    natives: &'n mut Natives<'g, 'm>,
    place: usize,
}

impl<'a> VisitMut<'a> for Lowering<'_, '_, '_, 'a> {
    fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
        if let Some(path) = self.natives.called(it, self.place) {
            let mut names = path.split('.');
            let object = names.next().unwrap_or_default();
            let object = Str::from_str_in(object, &self.ast);
            let object = Expression::new_identifier(SPAN, object, &self.ast);
            it.callee = names.fold(object, |object, name| {
                let name = Str::from_str_in(name, &self.ast);
                let name = IdentifierName::new(SPAN, name, &self.ast);
                Expression::StaticMemberExpression(StaticMemberExpression::boxed(
                    SPAN, object, name, false, &self.ast,
                ))
            });
        }
        walk_mut::walk_call_expression(self, it);
    }
}

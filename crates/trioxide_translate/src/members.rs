//! Exports that modules read from the namespace object of another module.
//!
//! `import * as shapes from "./shapes.js"; shapes.area(1)` becomes
//! `import { area } from "./shapes.js"; area(1)`, and the call then calls the function directly. The
//! namespace can also be an export: `export * as shapes from "./shapes.js"`. A function that uses
//! `this` would see the difference, so calls of what isn't known to be another function stay.

use oxc_allocator::{Allocator, ArenaVec, GetAllocator as _, TakeIn as _};
use oxc_ast::{
    AstKind,
    ast::{
        CallExpression, Expression, Function, IdentifierReference, Program, Statement,
        StaticMemberExpression, Super, TaggedTemplateExpression, ThisExpression, UnaryExpression,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::GetSpan as _;
use oxc_str::Ident;
use oxc_syntax::{operator::UnaryOperator, scope::ScopeFlags};
use rustc_hash::FxHashSet;

use trioxide_common::ModuleId;

use crate::{
    module::{ExportEntry, Graph, ImportName, Links, Module, Resolved, Variable},
    statics::import,
};

/// The start of the specifiers that modules import such exports by.
const SPECIFIER: &str = ".member ";

/// The modules of a program that read such exports.
#[derive(Debug, Default)]
pub struct Members {
    modules: FxHashSet<usize>,
}

impl Members {
    pub fn find(graph: &Graph<'_>, links: &[Links]) -> Self {
        let mut modules = FxHashSet::default();
        for (place, module) in graph.0.iter().enumerate() {
            let mut finder = Finder {
                resolver: Resolver {
                    graph,
                    links,
                    place,
                },
                is_found: false,
            };
            if !module.is_library {
                finder.visit_program(module.program);
            }
            if finder.is_found {
                modules.insert(place);
            }
        }
        Self { modules }
    }

    /// The modules that [`Members::lower`] changes.
    pub fn modules(&self) -> impl Iterator<Item = usize> {
        self.modules.iter().copied()
    }

    /// Changes the reads in a copy of the module at `place`, which has the references and symbols
    /// of the original. Returns the modules that it now imports from by new specifiers.
    pub fn lower<'a>(
        &self,
        allocator: &'a Allocator,
        program: &mut Program<'a>,
        graph: &Graph<'_>,
        links: &[Links],
        place: usize,
    ) -> Vec<(String, usize)> {
        if !self.modules.contains(&place) {
            return Vec::new();
        }
        let mut lowering = Lowering {
            ast: AstBuilder::from_program(allocator, program),
            resolver: Resolver {
                graph,
                links,
                place,
            },
            imported: Vec::new(),
        };
        lowering.visit_program(program);
        let Lowering { ast, imported, .. } = lowering;
        let mut requests = Vec::new();
        let mut body: Vec<Statement<'a>> = Vec::new();
        for (home, export) in imported {
            let specifier = format!("{SPECIFIER}{home}");
            let local = local(home, &export);
            body.push(import(&ast, &specifier, &export, &local));
            if !requests.contains(&(specifier.clone(), home)) {
                requests.push((specifier, home));
            }
        }
        body.extend(program.body.take_in(&ast));
        program.body = ArenaVec::from_iter_in(body, &ast.allocator());
        requests
    }
}

/// The variable for an export of the module at `home`. No other variable has a name like that.
fn local(home: usize, export: &str) -> String {
    format!("{export} {home}")
}

/// Finds out what one module reads.
struct Resolver<'g, 'm> {
    graph: &'g Graph<'m>,
    links: &'g [Links],
    place: usize,
}

impl Resolver<'_, '_> {
    /// The place of the module that `it` reads an export of, and its name there. If this
    /// `is_called`, only if that is a function which can't tell what it is called on.
    fn export(&self, it: &StaticMemberExpression<'_>, is_called: bool) -> Option<(usize, String)> {
        let (home, symbol) = namespace_member(self.graph, self.place, |_| false, it)?;
        let module = &self.graph.0[home];
        // Function declarations have their values before any module runs.
        let is_sure = [self.place, home]
            .iter()
            .all(|it| !self.links[*it].is_cyclic);
        if !is_sure && !module.scoping.symbol_flags(symbol).is_function() {
            return None;
        }
        if is_called && !ignores_this(module, (home, symbol)) {
            return None;
        }
        let mut exports = module.exports.iter();
        let (name, _) = exports.find(|(_, entry)| *entry == ExportEntry::Local(symbol))?;
        Some((home, name.clone()))
    }
}

/// The variable of another module that `it` reads as an export of a namespace object, if it surely
/// has its value then.
pub fn namespace_member(
    graph: &Graph<'_>,
    place: usize,
    is_cyclic: impl Fn(usize) -> bool,
    it: &StaticMemberExpression<'_>,
) -> Option<Variable> {
    if it.optional || is_cyclic(place) {
        return None;
    }
    let target = namespace(graph, &graph.0[place], &it.object)?;
    let Resolved::Variable(home, symbol) = graph.resolve_export(target, &it.property.name)? else {
        return None;
    };
    let home = graph.0.iter().position(|module| module.id == home)?;
    (!is_cyclic(home) && home != place).then_some((home, symbol))
}

/// The module that an expression is the namespace object of.
fn namespace(graph: &Graph<'_>, module: &Module<'_>, it: &Expression<'_>) -> Option<ModuleId> {
    let export = match it {
        Expression::Identifier(it) => {
            let reference = module.scoping.get_reference(it.reference_id.get()?);
            let (specifier, name) = module.imports.get(&reference.symbol_id()?)?;
            let target = *module.requests.get(specifier)?;
            match name {
                ImportName::Namespace => return Some(target),
                ImportName::Named(name) => graph.resolve_export(target, name)?,
                ImportName::Required | ImportName::DeferredNamespace => return None,
            }
        }
        Expression::StaticMemberExpression(it) if !it.optional => {
            graph.resolve_export(namespace(graph, module, &it.object)?, &it.property.name)?
        }
        _ => return None,
    };
    match export {
        Resolved::Namespace(id) => Some(id),
        _ => None,
    }
}

/// Whether a variable always holds a function that doesn't use `this`.
fn ignores_this(module: &Module<'_>, (_, symbol): Variable) -> bool {
    let scoping = &module.scoping;
    if scoping.symbol_is_mutated(symbol) || !scoping.symbol_redeclarations(symbol).is_empty() {
        return false;
    }
    let function = match module.nodes.kind(scoping.symbol_declaration(symbol)) {
        AstKind::Function(it) => it,
        AstKind::VariableDeclarator(it) if it.id.is_binding_identifier() => match &it.init {
            Some(Expression::ArrowFunctionExpression(_)) => return true,
            Some(Expression::FunctionExpression(it)) => it,
            _ => return false,
        },
        _ => return false,
    };
    let mut uses = UsesThis(false);
    walk::walk_function(&mut uses, function, ScopeFlags::Function);
    !uses.0
}

struct UsesThis(bool);

impl<'a> Visit<'a> for UsesThis {
    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.0 = true;
    }

    fn visit_super(&mut self, _: &Super) {
        self.0 = true;
    }

    /// Code that `eval` runs could use it.
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.0 |= it.name == "eval";
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
}

struct Finder<'g, 'm> {
    resolver: Resolver<'g, 'm>,
    is_found: bool,
}

impl<'a> Visit<'a> for Finder<'_, '_> {
    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        // It may stay if it is called, but going through the module for nothing does no harm.
        self.is_found |= self.resolver.export(it, false).is_some();
        walk::walk_static_member_expression(self, it);
    }
}

struct Lowering<'g, 'm, 'a> {
    ast: AstBuilder<'a>,
    resolver: Resolver<'g, 'm>,
    imported: Vec<(usize, String)>,
}

impl<'a> Lowering<'_, '_, 'a> {
    fn replace(&mut self, it: &mut Expression<'a>, is_called: bool) -> bool {
        let Expression::StaticMemberExpression(member) = it else {
            return false;
        };
        let Some(export) = self.resolver.export(member, is_called) else {
            return false;
        };
        let name = Ident::from_str_in(&local(export.0, &export.1), &self.ast);
        *it = Expression::new_identifier(it.span(), name, &self.ast);
        if !self.imported.contains(&export) {
            self.imported.push(export);
        }
        true
    }

    fn replace_callee(&mut self, it: &mut Expression<'a>) {
        if self.replace(it, true) {
            return;
        }
        match it {
            Expression::StaticMemberExpression(it) => self.visit_expression(&mut it.object),
            it => self.visit_expression(it),
        }
    }
}

impl<'a> VisitMut<'a> for Lowering<'_, '_, 'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if !self.replace(it, false) {
            walk_mut::walk_expression(self, it);
        }
    }

    fn visit_call_expression(&mut self, it: &mut CallExpression<'a>) {
        self.replace_callee(&mut it.callee);
        self.visit_arguments(&mut it.arguments);
    }

    fn visit_tagged_template_expression(&mut self, it: &mut TaggedTemplateExpression<'a>) {
        self.replace_callee(&mut it.tag);
        self.visit_template_literal(&mut it.quasi);
    }

    fn visit_unary_expression(&mut self, it: &mut UnaryExpression<'a>) {
        // Deleting an export throws.
        if it.operator != UnaryOperator::Delete {
            walk_mut::walk_unary_expression(self, it);
        }
    }
}

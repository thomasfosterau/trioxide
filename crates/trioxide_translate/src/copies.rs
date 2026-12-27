//! A copy of generic classes and functions for each type they are used with.
//!
//! A `Queue<T>` that holds both jobs and texts has fields for any value, so the jobs have to be
//! objects. As two classes, `Queue` and `02.Queue`, each has fields of one type, and the jobs are
//! structs. Rust does the same with generics. The types of the program aren't there any more here, so
//! each use gets a copy of its own at first. The analysis then says which of those are alike, or
//! meet in some variable, and they become one again.
//!
//! No other variable has a name that starts with a zero. Only what is called, extended or used
//! with `new` is copied, as nothing can tell its copies apart.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    ops::Range,
};

use oxc_allocator::{Allocator, ArenaVec, CloneIn as _, GetAllocator as _, TakeIn as _};
use oxc_ast::{
    AstKind,
    ast::{
        BindingIdentifier, BindingPattern, Class, ClassElement, Declaration,
        ExportDefaultDeclarationKind, Expression, IdentifierReference, Program, PropertyKey,
        Statement, VariableDeclaration, VariableDeclarationKind,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::VisitMut;
use oxc_str::Ident;
use oxc_syntax::{node::NodeId, reference::ReferenceId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::ModuleId;

use crate::{
    analysis::{Analysis, Type},
    declared::untyped_name,
    module::{ExportEntry, Graph, Links, Parsed, Syntaxes, Variable},
    statics::{
        function_name, hidden_export, import, is_hidden_export, original_name, resolve, specifier,
    },
    structs::StructId,
};

/// How many uses of a class or function outside of others can get a copy of their own.
const MOST_USES: usize = 24;

/// How many nodes of the syntax tree the copies can add.
const MOST_NODES: usize = 60_000;

/// How often copies are made one again before giving up.
const MOST_ROUNDS: usize = 4;

/// Whether a variable is a copy.
pub fn is_copy(name: &str) -> bool {
    name.starts_with('0')
}

/// A class or function at the top of a module.
#[derive(Debug)]
struct Item {
    place: usize,
    symbol: SymbolId,
    name: String,
    /// Which statement of its module declares it.
    statement: usize,
    nodes: Range<usize>,
}

/// A name that stands for an item in a call, `new` or `extends`.
#[derive(Debug)]
struct Use {
    place: usize,
    reference: ReferenceId,
    /// The item it stands for.
    of: usize,
}

/// One copy of an item, or what stands for it itself.
#[derive(Debug)]
struct Instance {
    of: usize,
    /// The one whose code made this necessary.
    parent: Option<usize>,
    /// What the uses in its code stand for.
    uses: FxHashMap<ReferenceId, usize>,
}

/// What can be copied.
#[derive(Debug, Default)]
pub struct Copies {
    items: Vec<Item>,
    outside: Vec<Use>,
    /// The uses in the code of each item.
    inside: Vec<Vec<Use>>,
}

/// The names that references to variables get.
type Names = FxHashMap<ReferenceId, String>;

/// Analyses the program with other modules at some places.
pub type Analyse<'f> = dyn Fn(&Graph<'_>, &[usize]) -> Vec<Analysis> + 'f;

/// Which copies the program gets.
struct Plan {
    instances: Vec<Instance>,
    /// What the uses outside of items stand for.
    outside: FxHashMap<(usize, ReferenceId), usize>,
    /// The instance that each one became one with.
    same: Vec<usize>,
}

/// A changed module: its program, what else it imports from by its specifiers, and the names of the
/// copies that others import, by their exports.
pub struct Changed<'a> {
    pub place: usize,
    pub program: &'a Program<'a>,
    pub requests: Vec<(String, usize)>,
    pub exports: Vec<(String, String)>,
}

/// Finds the parts of another program for the module at a place.
pub type Parse<'f, 'a> = dyn Fn(usize, &'a Program<'a>) -> Option<Parsed<'a>> + 'f;

/// Gives modules other programs, and returns what they had.
pub fn install<'a>(
    graph: &mut Graph<'a>,
    changed: Vec<Changed<'a>>,
    parse: &Parse<'_, 'a>,
) -> Option<Vec<(usize, Syntaxes<'a>)>> {
    let ids: Vec<ModuleId> = graph.0.iter().map(|it| it.id).collect();
    let mut parsed = Vec::new();
    for it in changed {
        let requests = it.requests.into_iter();
        let requests = requests.map(|(name, from)| (name, ids[from])).collect();
        // What it exports to the program alone isn't in its source.
        let module = &graph.0[it.place];
        let had = module
            .exports
            .iter()
            .filter_map(|(export, entry)| match entry {
                ExportEntry::Local(symbol) if is_hidden_export(export) => Some((
                    export.clone(),
                    module.scoping.symbol_name(*symbol).to_owned(),
                )),
                _ => None,
            });
        let exports = it.exports.into_iter().chain(had).collect();
        parsed.push((it.place, parse(it.place, it.program)?, requests, exports));
    }
    let mut originals = Vec::new();
    for (place, parsed, requests, exports) in parsed {
        let original = graph.0[place].replace(Syntaxes::new(parsed, requests, exports));
        originals.push((place, original));
    }
    graph.resolve_required();
    Some(originals)
}

/// The variable that a statement declares, if that is a class or function that could be copied.
fn declared<'e, 'a>(it: &'e Statement<'a>) -> Option<&'e BindingIdentifier<'a>> {
    match it {
        Statement::ClassDeclaration(it) => class_variable(it),
        Statement::FunctionDeclaration(it) => it.id.as_ref(),
        Statement::VariableDeclaration(it) => function_variable(it),
        Statement::ExportDeclaration(it) => match &it.declaration {
            Declaration::ClassDeclaration(it) => class_variable(it),
            Declaration::FunctionDeclaration(it) => it.id.as_ref(),
            Declaration::VariableDeclaration(it) => function_variable(it),
            _ => None,
        },
        Statement::ExportDefaultDeclaration(it) => match &it.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(it) => class_variable(it),
            ExportDefaultDeclarationKind::FunctionDeclaration(it) => it.id.as_ref(),
            _ => None,
        },
        _ => None,
    }
}

/// The constant that a declaration gives a function.
fn function_variable<'e, 'a>(it: &'e VariableDeclaration<'a>) -> Option<&'e BindingIdentifier<'a>> {
    let [declarator] = it.declarations.as_slice() else {
        return None;
    };
    let is_function = matches!(
        &declarator.init,
        Some(Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
    );
    match &declarator.id {
        BindingPattern::BindingIdentifier(id)
            if is_function && it.kind == VariableDeclarationKind::Const =>
        {
            Some(id)
        }
        _ => None,
    }
}

/// The variable of a class whose declaration does nothing but declare it.
fn class_variable<'e, 'a>(it: &'e Class<'a>) -> Option<&'e BindingIdentifier<'a>> {
    let is_plain = |key: &PropertyKey<'_>| match key {
        PropertyKey::StaticMemberExpression(it) => {
            matches!(&it.object, Expression::Identifier(id) if id.name == "Symbol")
        }
        key => !key.is_expression(),
    };
    let mut elements = it.body.body.iter();
    let does_nothing = elements.all(|it| match it {
        ClassElement::MethodDefinition(it) => {
            !it.r#static && it.decorators.is_empty() && is_plain(&it.key)
        }
        ClassElement::PropertyDefinition(it) => {
            !it.r#static && it.decorators.is_empty() && is_plain(&it.key)
        }
        _ => false,
    });
    it.id
        .as_ref()
        .filter(|_| does_nothing && it.decorators.is_empty())
}

/// Whether code with such a node does something else in a copy: another class has other private
/// names, and each template has one array for all its calls.
fn is_unique(kind: AstKind<'_>) -> bool {
    match kind {
        AstKind::PrivateFieldExpression(it) => !matches!(it.object, Expression::ThisExpression(_)),
        AstKind::PrivateInExpression(_) | AstKind::TaggedTemplateExpression(_) => true,
        _ => false,
    }
}

impl Copies {
    /// Finds what can be copied in `graph`, if any of that is used more than once.
    pub fn find(graph: &Graph<'_>, links: &[Links], generics: &FxHashSet<String>) -> Option<Self> {
        if generics.is_empty() {
            return None;
        }
        let mut items = Vec::new();
        for (place, module) in graph.0.iter().enumerate() {
            if module.is_library || module.runs_code {
                continue;
            }
            let body = &module.program.body;
            for (statement, it) in body.iter().enumerate() {
                let Some(id) = declared(it) else { continue };
                let name = function_name(&id.name);
                // `name$key_…` and `name$list_…` are copies of it that `named_keys.rs` in
                // `trioxide` makes.
                let name = name.split_once("$list_").map_or(name, |(name, _)| name);
                let name = name.split_once("$key_").map_or(name, |(name, _)| name);
                // Calls may be of copies of it for arrays and for names of properties.
                let own = name.split_once("$array_").map_or(name, |it| it.0);
                let is_generic = generics.contains(untyped_name(own));
                let Some(symbol) = id.symbol_id.get().filter(|_| is_generic) else {
                    continue;
                };
                let end = body.get(statement + 1).map(|it| it.node_id().index());
                let nodes = it.node_id().index()..end.unwrap_or(module.nodes.len());
                let is_unique = nodes
                    .clone()
                    .any(|node| is_unique(module.nodes.kind(NodeId::from_usize(node))));
                if is_unique
                    || links[place].opaque.contains(&symbol)
                    || !module.scoping.symbol_redeclarations(symbol).is_empty()
                {
                    continue;
                }
                items.push(Item {
                    place,
                    symbol,
                    name: id.name.to_string(),
                    statement,
                    nodes,
                });
            }
        }
        let by_symbol: FxHashMap<Variable, usize> = items
            .iter()
            .map(|it| (it.place, it.symbol))
            .zip(0..)
            .collect();
        if by_symbol.is_empty() {
            return None;
        }
        let mut uses = Vec::new();
        let mut values = FxHashSet::default();
        for (place, module) in graph.0.iter().enumerate() {
            if module.runs_code {
                // That code can use any name.
                let imports = links[place].imports.values();
                values.extend(imports.filter_map(|it| by_symbol.get(it).copied()));
            }
            for node in module.nodes.iter() {
                let AstKind::IdentifierReference(id) = node.kind() else {
                    continue;
                };
                let of = resolve(module, &links[place], place, id);
                let Some(&of) = of.and_then(|it| by_symbol.get(&it)) else {
                    continue;
                };
                let is_own = |it: &Expression<'_>| matches!(it, Expression::Identifier(it) if it.node_id == id.node_id);
                let is_used = match module.nodes.parent_kind(node.id()) {
                    AstKind::CallExpression(it) => is_own(&it.callee),
                    AstKind::NewExpression(it) => is_own(&it.callee),
                    AstKind::Class(it) => it
                        .heritage
                        .as_ref()
                        .is_some_and(|it| is_own(&it.expression)),
                    AstKind::ExportSpecifier(_) => continue,
                    _ => false,
                };
                let Some(reference) = id.reference_id.get().filter(|_| is_used) else {
                    values.insert(of);
                    continue;
                };
                uses.push((
                    Use {
                        place,
                        reference,
                        of,
                    },
                    node.id().index(),
                ));
            }
        }
        // What is a value stays as it is.
        let mut kept = vec![None; items.len()];
        let mut left = Vec::new();
        for (index, item) in items.into_iter().enumerate() {
            if !values.contains(&index) {
                kept[index] = Some(left.len());
                left.push(item);
            }
        }
        let uses = uses.into_iter().filter_map(|(it, node)| {
            let of = kept[it.of]?;
            let within = left
                .iter()
                .position(|item| item.place == it.place && item.nodes.contains(&node));
            Some((Use { of, ..it }, within))
        });
        let mut found = Self {
            outside: Vec::new(),
            inside: left.iter().map(|_| Vec::new()).collect(),
            items: Vec::new(),
        };
        for (it, within) in uses.collect::<Vec<_>>() {
            match within {
                Some(item) => found.inside[item].push(it),
                None => found.outside.push(it),
            }
        }
        found.items = left;
        let mut counts = vec![0; found.items.len()];
        let all = found.inside.iter().flatten().chain(&found.outside);
        all.for_each(|it| counts[it.of] += 1);
        counts.iter().any(|it| *it > 1).then_some(found)
    }

    /// Gives each use of what holds or takes any value a copy, unless there are too many.
    fn plan(&self, graph: &Graph<'_>, analyses: &[Analysis]) -> Option<Plan> {
        let is_mixed: Vec<bool> = self
            .items
            .iter()
            .map(|item| {
                let analysis = &analyses[item.place];
                Signature::new(analysis, &|_| None)
                    .of(graph, item.place, &item.nodes)
                    .is_mixed
            })
            .collect();
        let mut counts = vec![0; self.items.len()];
        self.outside.iter().for_each(|it| counts[it.of] += 1);
        let mut plan = Plan {
            instances: Vec::new(),
            outside: FxHashMap::default(),
            same: Vec::new(),
        };
        let mut shared = FxHashMap::default();
        let mut nodes = 0;
        let mut can_copy = |of: usize| {
            nodes += if is_mixed[of] {
                self.items[of].nodes.len()
            } else {
                0
            };
            is_mixed[of] && nodes <= MOST_NODES
        };
        for it in &self.outside {
            let is_copied = counts[it.of] <= MOST_USES && can_copy(it.of);
            let instance = plan.instance(it.of, None, is_copied, &mut shared);
            plan.outside.insert((it.place, it.reference), instance);
        }
        let mut next = 0;
        while next < plan.instances.len() {
            let item = plan.instances[next].of;
            for it in &self.inside[item] {
                let mut line = std::iter::successors(Some(next), |it| plan.instances[*it].parent);
                let own = line.find(|at| plan.instances[*at].of == it.of);
                let instance = own.unwrap_or_else(|| {
                    plan.instance(it.of, Some(next), can_copy(it.of), &mut shared)
                });
                plan.instances[next].uses.insert(it.reference, instance);
            }
            next += 1;
        }
        plan.same = (0..plan.instances.len()).collect();
        plan.has_copies(self).then_some(plan)
    }

    /// Changes `graph` so that what is used with several types has a copy for each, if that makes
    /// structs of more, and returns the analyses of it then.
    pub fn specialise<'a>(
        &self,
        allocator: &'a Allocator,
        graph: &mut Graph<'a>,
        links: &[Links],
        analyses: &[Analysis],
        analyse: &Analyse<'_>,
        parse: &Parse<'_, 'a>,
    ) -> Option<Vec<Analysis>> {
        let mut plan = self.plan(graph, analyses)?;
        let before = structs(graph, analyses);
        for round in 0..MOST_ROUNDS {
            let changed = self.lower(allocator, graph, &plan);
            let places: Vec<usize> = changed.iter().map(|it| it.place).collect();
            let originals = install(graph, changed, parse)?;
            let found = analyse(graph, &places);
            let has_joined = self.join(&mut plan, graph, &found, round == 0);
            // What copies are made of what is one again can still change much.
            if !has_joined {
                let now = structs(graph, &found);
                let mut lost = before.difference(&now).map(|(place, _)| *place).peekable();
                if lost.peek().is_none() {
                    return Some(found);
                }
                self.give_up(&mut plan, &linked(links), lost);
            }
            for (place, original) in originals {
                graph.0[place].replace(original);
            }
            if !plan.has_copies(self) {
                return None;
            }
        }
        None
    }

    /// The program of each module that a plan changes.
    fn lower<'a>(
        &self,
        allocator: &'a Allocator,
        graph: &Graph<'a>,
        plan: &Plan,
    ) -> Vec<Changed<'a>> {
        let names = plan.names(self);
        let mut imported: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        let mut changed = Vec::new();
        for (place, module) in graph.0.iter().enumerate() {
            let mut requests = BTreeSet::new();
            let mut imports = BTreeSet::new();
            let mut name = |instance: usize| -> Option<String> {
                let instance = plan.same[instance];
                let name = names.get(&instance)?;
                let home = self.items[plan.instances[instance].of].place;
                if home == place {
                    return Some(name.clone());
                }
                requests.insert(home);
                imports.insert(instance);
                Some(format!("{home}.{name}"))
            };
            let outside = plan.outside.iter().filter(|((of, _), _)| *of == place);
            let outside = outside.filter_map(|((_, id), it)| Some((*id, name(*it)?)));
            let mut renames: FxHashMap<ReferenceId, String> = outside.collect();
            // The copies of each statement: what they are called and what is in them.
            let mut copies: BTreeMap<usize, Vec<(String, Names)>> = BTreeMap::new();
            for index in plan.live() {
                let instance = &plan.instances[index];
                let item = &self.items[instance.of];
                if item.place != place {
                    continue;
                }
                let uses = instance.uses.iter();
                let uses: FxHashMap<_, _> = uses
                    .filter_map(|(id, it)| Some((*id, name(*it)?)))
                    .collect();
                match names.get(&index) {
                    Some(name) => {
                        let copies = copies.entry(item.statement).or_default();
                        copies.push((name.clone(), uses));
                    }
                    None => renames.extend(uses),
                }
            }
            if renames.is_empty() && copies.is_empty() {
                continue;
            }
            let program = allocator.alloc(module.program.clone_in_with_semantic_ids(allocator));
            let ast = AstBuilder::from_program(allocator, program);
            let mut renamer = Renamer {
                ast: AstBuilder::from_program(allocator, program),
                names: renames,
            };
            renamer.visit_program(program);
            let mut body = Vec::new();
            for it in &imports {
                let name = &names[it];
                let home = self.items[plan.instances[*it].of].place;
                let export = hidden_export(name);
                body.push(import(
                    &ast,
                    &specifier(home),
                    &export,
                    &format!("{home}.{name}"),
                ));
                imported.entry(home).or_default().insert(*it);
            }
            for (index, statement) in program.body.take_in(&ast).into_iter().enumerate() {
                body.push(statement);
                for (name, uses) in copies.remove(&index).into_iter().flatten() {
                    let original = &module.program.body[index];
                    let mut copy = without_export(original.clone_in_with_semantic_ids(allocator));
                    renamer.names = uses;
                    renamer.visit_statement(&mut copy);
                    if let Some(id) = declared_mut(&mut copy) {
                        id.name = Ident::from_str_in(&name, &ast);
                    }
                    // Without the ids of the original's nodes.
                    body.push(copy.clone_in(allocator));
                }
            }
            program.body = ArenaVec::from_iter_in(body, &ast.allocator());
            changed.push(Changed {
                place,
                program,
                requests: requests.into_iter().map(|it| (specifier(it), it)).collect(),
                exports: Vec::new(),
            });
        }
        for it in &mut changed {
            let own = imported.remove(&it.place).into_iter().flatten();
            let own = own.map(|it| (hidden_export(&names[&it]), names[&it].clone()));
            it.exports = own.collect();
        }
        changed
    }

    /// Copies nothing of the modules that are linked to some at `places`.
    fn give_up(&self, plan: &mut Plan, linked: &[usize], places: impl Iterator<Item = usize>) {
        let groups: FxHashSet<usize> = places.map(|it| linked[it]).collect();
        let mut first = FxHashMap::default();
        for (index, instance) in plan.instances.iter().enumerate() {
            if groups.contains(&linked[self.items[instance.of].place]) {
                plan.same[index] = *first.entry(instance.of).or_insert(index);
            }
        }
    }

    /// Makes copies one whose instances are objects, now that `graph` has them, and with `all` those
    /// that are alike or meet too. Returns whether there were any.
    fn join(&self, plan: &mut Plan, graph: &Graph<'_>, analyses: &[Analysis], all: bool) -> bool {
        let names = plan.names(self);
        let live = plan.live();
        // Where each one is now.
        let mut places: FxHashMap<(usize, &str), Range<usize>> = FxHashMap::default();
        for (place, module) in graph.0.iter().enumerate() {
            let body = &module.program.body;
            for (statement, it) in body.iter().enumerate() {
                if let Some(id) = declared(it) {
                    let end = body.get(statement + 1).map(|it| it.node_id().index());
                    let end = end.unwrap_or(module.nodes.len());
                    places.insert((place, id.name.as_str()), it.node_id().index()..end);
                }
            }
        }
        let nodes: BTreeMap<usize, (usize, Range<usize>)> = live
            .iter()
            .filter_map(|index| {
                let item = &self.items[plan.instances[*index].of];
                let name = names.get(index).unwrap_or(&item.name);
                let nodes = places.get(&(item.place, name.as_str()))?;
                Some((*index, (item.place, nodes.clone())))
            })
            .collect();
        // Which instance has the class at a node.
        let at = |(place, node): (usize, NodeId)| {
            let mut all = nodes.iter();
            all.find(|(_, (of, nodes))| *of == place && nodes.contains(&node.index()))
                .map(|(index, _)| *index)
        };
        let mut groups: BTreeMap<usize, usize> = nodes.keys().map(|it| (*it, *it)).collect();
        let mut unite = |a: usize, b: usize| {
            let (a, b) = (groups[&a].min(groups[&b]), groups[&a].max(groups[&b]));
            groups
                .values_mut()
                .filter(|it| **it == b)
                .for_each(|it| *it = a);
        };
        let structs = analyses.first().filter(|_| all);
        for structure in structs.into_iter().flat_map(|it| it.structs.all.iter()) {
            let mut met: FxHashMap<usize, usize> = FxHashMap::default();
            let classes = structure.classes.iter();
            for index in classes.filter_map(|it| at((it.module, it.node?))) {
                if let Some(other) = met.insert(plan.instances[index].of, index) {
                    unite(other, index);
                }
            }
        }
        // Copies whose instances are objects are of no use, and those of nothing else neither.
        let mut objects: FxHashMap<usize, usize> = FxHashMap::default();
        for (index, (place, nodes)) in &nodes {
            let signature = Signature::new(&analyses[*place], &|_| None).of(graph, *place, nodes);
            if signature.has_object
                && let Some(other) = objects.insert(plan.instances[*index].of, *index)
            {
                unite(other, *index);
            }
        }
        // Those that look the same as long as others do are.
        let mut alike: BTreeMap<usize, usize> = nodes
            .keys()
            .map(|it| (*it, plan.instances[*it].of))
            .collect();
        let (mut count, mut is_done) = (0, !all);
        while !is_done {
            let class = |it| at(it).map(|it| alike[&it]);
            let mut numbers: FxHashMap<(usize, String), usize> = FxHashMap::default();
            let next: BTreeMap<usize, usize> = nodes
                .iter()
                .map(|(index, (place, nodes))| {
                    let signature = Signature::new(&analyses[*place], &class);
                    let text = signature.of(graph, *place, nodes).text;
                    let number = numbers.len();
                    let number = *numbers.entry((alike[index], text)).or_insert(number);
                    (*index, number)
                })
                .collect();
            is_done = numbers.len() == count;
            count = numbers.len();
            alike = next;
        }
        let mut first: FxHashMap<usize, usize> = FxHashMap::default();
        for (index, number) in alike.iter().filter(|_| all) {
            if let Some(other) = first.insert(*number, *index) {
                unite(other, *index);
            }
        }
        let before = plan.same.clone();
        for it in &mut plan.same {
            *it = groups.get(it).copied().unwrap_or(*it);
        }
        before != plan.same
    }
}

/// A number for each module that those which use its variables, or others that do, have too.
fn linked(links: &[Links]) -> Vec<usize> {
    let mut groups: Vec<usize> = (0..links.len()).collect();
    for (place, links) in links.iter().enumerate() {
        for (home, _) in links.imports.values() {
            let (one, other) = (groups[place], groups[*home]);
            let same = groups.iter_mut().filter(|it| **it == other);
            same.for_each(|it| *it = one);
        }
    }
    groups
}

/// The classes whose instances are structs that no other code sees, by module and name.
pub fn structs(graph: &Graph<'_>, analyses: &[Analysis]) -> FxHashSet<(usize, String)> {
    let mut found = FxHashSet::default();
    for structure in analyses
        .first()
        .into_iter()
        .flat_map(|it| it.structs.all.iter())
    {
        for class in structure.classes.iter().filter(|_| !structure.is_opened) {
            let Some(node) = class.node else { continue };
            if let AstKind::Class(it) = graph.0[class.module].nodes.kind(node)
                && let Some(id) = &it.id
            {
                found.insert((class.module, original_name(&id.name).to_owned()));
            }
        }
    }
    found
}

impl Plan {
    fn instance(
        &mut self,
        of: usize,
        parent: Option<usize>,
        is_copied: bool,
        shared: &mut FxHashMap<usize, usize>,
    ) -> usize {
        if let Some(instance) = shared.get(&of).filter(|_| !is_copied) {
            return *instance;
        }
        let index = self.instances.len();
        self.instances.push(Instance {
            of,
            parent: parent.filter(|_| is_copied),
            uses: FxHashMap::default(),
        });
        if !is_copied {
            shared.insert(of, index);
        }
        index
    }

    /// The instances that the program uses, one for each group.
    fn live(&self) -> BTreeSet<usize> {
        let mut live = BTreeSet::new();
        let mut open: Vec<usize> = self.outside.values().copied().collect();
        while let Some(next) = open.pop() {
            let next = self.same[next];
            if live.insert(next) {
                open.extend(self.instances[next].uses.values());
            }
        }
        live
    }

    /// The names of the copies. The first instance of each item is the item itself, and isn't here.
    fn names(&self, copies: &Copies) -> FxHashMap<usize, String> {
        let mut counts: FxHashMap<usize, usize> = FxHashMap::default();
        let mut names = FxHashMap::default();
        for index in self.live() {
            let of = self.instances[index].of;
            let count = counts.entry(of).or_default();
            *count += 1;
            if *count > 1 {
                names.insert(index, format!("0{count}.{}", copies.items[of].name));
            }
        }
        names
    }

    /// Whether anything has more than one instance.
    fn has_copies(&self, copies: &Copies) -> bool {
        !self.names(copies).is_empty()
    }
}

/// What a class or function holds, takes and returns.
struct Signature<'s> {
    analysis: &'s Analysis,
    /// The group of what declares a class.
    group: &'s dyn Fn((usize, NodeId)) -> Option<usize>,
    text: String,
    /// Whether some of that can be any value.
    is_mixed: bool,
    /// The structs of classes that were looked at for that.
    seen: Vec<StructId>,
    /// Whether instances of its classes are objects, or can be seen as such.
    has_object: bool,
}

impl<'s> Signature<'s> {
    fn new(analysis: &'s Analysis, group: &'s dyn Fn((usize, NodeId)) -> Option<usize>) -> Self {
        Self {
            analysis,
            group,
            text: String::new(),
            is_mixed: false,
            seen: Vec::new(),
            has_object: false,
        }
    }

    fn of(mut self, graph: &Graph<'_>, place: usize, nodes: &Range<usize>) -> Self {
        for node in nodes.clone().map(NodeId::from_usize) {
            match graph.0[place].nodes.kind(node) {
                AstKind::Class(_) => {
                    if let Some((id, _)) = self.analysis.structs.by_class.get(&node) {
                        self.has_object |= self.analysis.structs.all[id.0].is_opened;
                        self.structure(*id, &mut Vec::new());
                    } else {
                        self.is_mixed = true;
                        self.has_object = true;
                        self.text.push('o');
                    }
                }
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {
                    self.text.push('|');
                    if let Some(function) = self.analysis.direct.get(&node) {
                        for symbol in function.parameters() {
                            let ty = self.analysis.variables.get(symbol).map(|it| it.ty);
                            self.ty(ty.unwrap_or(Type::Any), &mut Vec::new());
                        }
                        self.text.push('>');
                        self.ty(function.returns, &mut Vec::new());
                    }
                }
                _ => {}
            }
        }
        self
    }

    fn ty(&mut self, ty: Type, open: &mut Vec<StructId>) {
        self.is_mixed |= matches!(ty, Type::Any | Type::Mixed(_) | Type::Unknown);
        match ty {
            Type::Instance(it) => {
                self.text.push(if it.is_nullable { '?' } else { '!' });
                self.held(it.of, open);
            }
            Type::Mixed(of) => {
                self.text.push('*');
                self.held(of, open);
            }
            ty => {
                let _ = write!(self.text, "{ty:?},");
            }
        }
    }

    /// Something of a struct, whose class can be a copy.
    fn held(&mut self, id: StructId, open: &mut Vec<StructId>) {
        let structure = &self.analysis.structs.all[id.0];
        let mut classes = structure.classes.iter();
        let group = classes.find_map(|it| (self.group)((it.module, it.node?)));
        // What takes a queue of anything is as mixed as the queue.
        if !structure.classes.is_empty() && !self.is_mixed && !self.seen.contains(&id) {
            self.seen.push(id);
            let written = self.text.len();
            self.structure(id, open);
            self.text.truncate(written);
        }
        let _ = match group {
            Some(group) => write!(self.text, "c{group},"),
            None if structure.classes.is_empty() => return self.structure(id, open),
            None => write!(self.text, "s{},", id.0),
        };
    }

    fn structure(&mut self, id: StructId, open: &mut Vec<StructId>) {
        if let Some(at) = open.iter().rposition(|it| *it == id) {
            let _ = write!(self.text, "^{},", open.len() - at);
            return;
        }
        open.push(id);
        let analysis = self.analysis;
        let structure = &analysis.structs.all[id.0];
        let _ = write!(self.text, "{:?}{}{{", structure.form, structure.is_opened);
        for field in &structure.fields {
            let _ = write!(self.text, "{}:", field.name);
            self.ty(field.ty, open);
        }
        self.text.push('}');
        open.pop();
    }
}

struct Renamer<'a> {
    ast: AstBuilder<'a>,
    names: FxHashMap<ReferenceId, String>,
}

impl<'a> VisitMut<'a> for Renamer<'a> {
    fn visit_identifier_reference(&mut self, it: &mut IdentifierReference<'a>) {
        if let Some(name) = it.reference_id.get().and_then(|it| self.names.get(&it)) {
            it.name = Ident::from_str_in(name, &self.ast);
        }
    }
}

/// A declaration without its `export`.
fn without_export(it: Statement<'_>) -> Statement<'_> {
    match it {
        Statement::ExportDeclaration(it) => Statement::from(it.unbox().declaration),
        Statement::ExportDefaultDeclaration(it) => match it.unbox().declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(it) => Statement::ClassDeclaration(it),
            ExportDefaultDeclarationKind::FunctionDeclaration(it) => {
                Statement::FunctionDeclaration(it)
            }
            _ => unreachable!("only declarations are copied"),
        },
        it => it,
    }
}

/// The variable of a copy.
fn declared_mut<'e, 'a>(it: &'e mut Statement<'a>) -> Option<&'e mut BindingIdentifier<'a>> {
    match it {
        Statement::ClassDeclaration(it) => it.id.as_mut(),
        Statement::FunctionDeclaration(it) => it.id.as_mut(),
        Statement::VariableDeclaration(it) => match &mut it.declarations.first_mut()?.id {
            BindingPattern::BindingIdentifier(id) => Some(id),
            _ => None,
        },
        _ => None,
    }
}

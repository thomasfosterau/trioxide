//! Finds the parameters that functions only call. What is passed to them can't be used after that,
//! so a function expression that is an argument needs no object: it and what it captures stay on
//! the stack of the caller.
//!
//! A function that is passed so can call such parameters of the function around it itself.

use oxc_ast::{AstKind, ast::Argument};
use oxc_semantic::{AstNodes, Scoping};
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Analysis, Capture, Direct, Frame, FrameKind, FunctionPlace, Parts, Storage, Type};

/// The parameters and functions of a module that this is about.
#[derive(Debug, Default)]
pub struct Passed {
    /// The parameters that are only called.
    pub parameters: FxHashSet<SymbolId>,
    /// The function expressions that are passed to one.
    pub functions: FxHashSet<NodeId>,
}

/// A parameter of a function in the module at this place.
type Parameter = (usize, SymbolId);

/// The function expressions that are arguments of direct calls, with the parameter each is for.
type Functions = FxHashMap<FunctionPlace, Parameter>;

/// The module at `place`.
struct Finder<'r, 'a> {
    place: usize,
    analysis: &'r Analysis,
    frames: &'r [Frame],
    scoping: &'r Scoping,
    nodes: &'r AstNodes<'a>,
}

/// Finds them for all modules.
pub(super) fn find(analyses: &[Analysis], parts: &[Parts<'_, '_>]) -> Vec<Passed> {
    let mut candidates: FxHashSet<Parameter> = FxHashSet::default();
    let dispatched: FxHashSet<FunctionPlace> = analyses
        .iter()
        .flat_map(|it| it.dispatches.values().flatten())
        .map(|(_, it)| (it.module, it.function))
        .collect();
    let finders: Vec<Finder<'_, '_>> = analyses
        .iter()
        .zip(parts)
        .enumerate()
        .map(|(place, (analysis, parts))| Finder {
            place,
            analysis,
            frames: &parts.collector.frames,
            scoping: parts.collector.scoping,
            nodes: parts.collector.nodes,
        })
        .collect();
    let arguments: Vec<_> = finders.iter().map(|it| it.arguments(analyses)).collect();
    // The parameters that pass what they hold on, and to which.
    let mut passes: Vec<(Parameter, Parameter)> = Vec::new();
    for (finder, arguments) in finders.iter().zip(&arguments) {
        let direct = finder.analysis.direct.iter();
        let direct = direct.filter(|(id, _)| !dispatched.contains(&(finder.place, **id)));
        for (_, function) in direct.filter(|(_, it)| can_have_passed(it)) {
            for symbol in function.parameters() {
                if let Some(to) = finder.passes(*symbol, arguments) {
                    let parameter = (finder.place, *symbol);
                    candidates.insert(parameter);
                    passes.extend(to.into_iter().map(|to| (parameter, to)));
                }
            }
        }
    }
    let mut functions = Functions::default();
    for (finder, arguments) in finders.iter().zip(&arguments) {
        for (argument, to) in arguments {
            if candidates.contains(to) && finder.needs_no_object(*argument) {
                functions.insert((finder.place, *argument), *to);
            }
        }
    }
    let mut uses = Vec::new();
    for &(place, symbol) in &candidates {
        let finder = &finders[place];
        for reference in finder.scoping.get_resolved_references(symbol) {
            let around = finder.functions_around(reference.node_id(), symbol);
            uses.extend(around.into_iter().map(|it| ((place, it), (place, symbol))));
        }
    }
    // Without a parameter, the functions passed to it have objects, which can't hold others.
    loop {
        let is_lost = |(function, parameter): &(FunctionPlace, Parameter)| {
            candidates.contains(parameter) && !functions.contains_key(function)
        };
        let lost = uses.iter().filter(|it| is_lost(it)).map(|it| it.1);
        let is_kept = |to: &Parameter| !candidates.contains(to);
        let kept = passes
            .iter()
            .filter(|(of, to)| candidates.contains(of) && is_kept(to));
        let lost: Vec<Parameter> = lost.chain(kept.map(|it| it.0)).collect();
        if lost.is_empty() {
            break;
        }
        for parameter in lost {
            candidates.remove(&parameter);
        }
        functions.retain(|_, to| candidates.contains(to));
    }
    let mut found: Vec<Passed> = Vec::new();
    found.resize_with(analyses.len(), Passed::default);
    // The others are better off as values.
    let mut useful: Vec<Parameter> = Vec::new();
    for ((place, function), to) in functions {
        found[place].functions.insert(function);
        useful.push(to);
    }
    while let Some((place, symbol)) = useful.pop() {
        if found[place].parameters.insert(symbol) {
            let on = passes.iter().filter(|(of, _)| *of == (place, symbol));
            useful.extend(on.map(|it| it.1));
        }
    }
    found
}

/// Whether what a function gets stays on the stack until it is done.
fn can_have_passed(function: &Direct) -> bool {
    !function.is_callback()
        && !function.is_value()
        && !function.is_coroutine()
        && !function.is_constructor
}

impl Finder<'_, '_> {
    /// The parameters that code passes a parameter on to, if all else it does with that is calling
    /// it.
    fn passes(
        &self,
        symbol: SymbolId,
        arguments: &FxHashMap<NodeId, Parameter>,
    ) -> Option<Vec<Parameter>> {
        let is_plain = self.analysis.variables.get(&symbol).is_some_and(|it| {
            it.stored() == Type::Any && matches!(it.storage, Storage::Local | Storage::Fixed)
        });
        let is_constant = is_plain
            && !self.scoping.symbol_is_mutated(symbol)
            && self.scoping.symbol_redeclarations(symbol).is_empty();
        if !is_constant {
            return None;
        }
        let mut to = Vec::new();
        for reference in self.scoping.get_resolved_references(symbol) {
            let node = reference.node_id();
            if let Some(other) = arguments.get(&node) {
                to.push(*other);
                continue;
            }
            let parent = self.nodes.parent_kind(node);
            let is_call = matches!(parent, AstKind::CallExpression(call)
                if !call.optional && call.callee.node_id() == node);
            if !is_call {
                return None;
            }
        }
        Some(to)
    }

    /// The functions between a reference and the function whose parameter it is of.
    fn functions_around(&self, reference: NodeId, symbol: SymbolId) -> Vec<NodeId> {
        let declaration = self.scoping.symbol_declaration(symbol);
        let is_function = |it: &NodeId| self.nodes.kind(*it).is_function_like();
        let own = self.nodes.ancestor_ids(declaration).find(is_function);
        let around = self.nodes.ancestor_ids(reference);
        let is_other = |it: &NodeId| Some(*it) != own;
        let around = around.take_while(is_other);
        let is_code = |it: &NodeId| {
            let kind = self.nodes.kind(*it);
            // Initialisers of fields are functions of their own.
            // Closures that only a list's method calls are part of the code around them.
            let direct = self.analysis.direct.get(it);
            let is_inlined = direct.is_some_and(Direct::is_callback);
            !is_inlined && (kind.is_function_like() || matches!(kind, AstKind::Class(_)))
        };
        around.filter(is_code).collect()
    }

    /// The parameters that direct calls give each of their arguments to.
    fn arguments(&self, analyses: &[Analysis]) -> FxHashMap<NodeId, Parameter> {
        let mut found = FxHashMap::default();
        for node in self.nodes.iter() {
            let AstKind::CallExpression(call) = node.kind() else {
                continue;
            };
            let id = call.node_id.get();
            let imported = self.analysis.imported_calls.get(&id);
            let own = self.analysis.direct_calls.get(&id);
            let called = own.map(|it| (self.place, *it));
            let called = called.or(imported.map(|it| (it.module, it.function)));
            let direct =
                called.and_then(|(place, it)| Some((place, analyses[place].direct.get(&it)?)));
            let Some((place, direct)) = direct else {
                continue;
            };
            let count = direct.count() - usize::from(direct.rest().is_some());
            let arguments = call.arguments.iter().take(count);
            let arguments = arguments.map_while(Argument::as_expression);
            for (argument, symbol) in arguments.zip(direct.parameters()) {
                found.insert(argument.node_id(), (place, *symbol));
            }
        }
        found
    }

    /// Whether this is a function that doesn't use its object or more of a call than arguments.
    fn needs_no_object(&self, id: NodeId) -> bool {
        let is_plain = match self.nodes.kind(id) {
            AstKind::ArrowFunctionExpression(it) => !it.r#async,
            AstKind::Function(it) => !it.r#async && !it.generator && it.id.is_none(),
            _ => return false,
        };
        let Some(frame) = self.analysis.frame_of.get(&id) else {
            return false;
        };
        let frame = &self.frames[frame.0];
        let uses_caller = frame.uses_this || frame.uses_call || frame.uses_super;
        is_plain
            && (frame.kind == FrameKind::Arrow || !uses_caller)
            && !self.analysis.direct.contains_key(&id)
    }
}

impl Analysis {
    /// Has functions on the stack use the parameters around them where they are.
    pub(super) fn pass(&mut self, passed: Passed) {
        for function in &passed.functions {
            let frame = &mut self.frames[self.frame_of[function].0];
            frame.captures.retain(
                |it| !matches!(it, Capture::Symbol(symbol) if passed.parameters.contains(symbol)),
            );
        }
        self.on_stack = passed;
    }
}

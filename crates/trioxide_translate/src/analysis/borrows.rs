//! Finds where the program can use what a field or list holds where that is, instead of a copy
//! with a reference count of its own.
//!
//! That needs nothing to change the field or list for as long as the program uses the value:
//! until a call returns that it is passed to, or until the end of the block whose `const` holds
//! it. So this finds what each function of the program can change, itself or through others that
//! it calls. A kind of field counts as one place, whichever instance it is of, and so do all
//! elements of a kind of list.
//!
//! What a function does also says whether a loop that calls it can still know where the elements of
//! a typed array or a list are.

use std::sync::Arc;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, AssignmentTarget, BindingPattern, CallExpression, ClassElement, Expression,
        ForStatementLeft, IdentifierReference, NewExpression, SimpleAssignmentTarget,
    },
};
use oxc_semantic::{AstNodes, Scoping};
use oxc_syntax::{
    node::NodeId,
    operator::{AssignmentOperator, BinaryOperator, UnaryOperator},
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Analysis, FunctionPlace, Parts, Type};
use crate::{
    globals,
    structs::{self, Callback, Form, ListMethod, MapMethod, StructId},
};

/// Something that running a node can do, other than what those in it do.
#[derive(Debug, Clone)]
enum Effect {
    /// Changes the place with this number.
    Change(usize),
    /// A constructor sets a field of what it makes, which its callers don't have yet.
    Start(usize),
    /// Runs one of the functions with these numbers.
    Call(Vec<usize>),
    /// Runs a function that this doesn't know.
    Unknown,
    /// Lets any other code of the program run.
    Suspend,
}

/// A set of places.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Places(Vec<u64>);

impl Places {
    fn none(count: usize) -> Self {
        Self(vec![0; count.div_ceil(64)])
    }

    fn add(&mut self, place: usize) {
        self.0[place / 64] |= 1 << (place % 64);
    }

    fn add_all(&mut self, others: &Self) {
        for (all, more) in self.0.iter_mut().zip(&others.0) {
            *all |= more;
        }
    }

    fn has(&self, place: usize) -> bool {
        self.0[place / 64] & 1 << (place % 64) != 0
    }
}

/// The nodes from the first to the last of these.
type Region = (NodeId, NodeId);

/// What the nodes of a module do, in their order.
type Effects = Vec<(NodeId, Effect)>;

/// A module, and what is known of it.
struct Source<'r, 'a> {
    analysis: &'r Analysis,
    scoping: &'r Scoping,
    nodes: &'r AstNodes<'a>,
    /// The last node in each.
    ends: Vec<NodeId>,
}

/// What each function of the program can change.
#[derive(Debug, Default)]
pub struct Changes {
    /// The number of the first field of each struct.
    first: Vec<usize>,
    of_functions: Vec<Places>,
}

impl Changes {
    /// Whether one of these functions can change a field of a kind of struct, or the elements of a
    /// kind of list, which count as its first field.
    pub fn have(&self, functions: &[usize], of: usize, field: usize) -> bool {
        let place = self.first[of] + field;
        functions.iter().any(|it| self.of_functions[*it].has(place))
    }
}

/// What is known of the program.
struct Program {
    /// The number of the first field of each struct.
    first: Vec<usize>,
    /// The functions, and the classes for what their fields start with, by their numbers.
    functions: FxHashMap<FunctionPlace, usize>,
    /// The constructors.
    constructors: FxHashSet<FunctionPlace>,
    /// What each function can change.
    changes: Vec<Places>,
    /// Whether each function runs nothing that isn't known, and never waits.
    is_quiet: Vec<bool>,
    /// The same as `changes` for one that isn't known.
    unknown: Places,
    /// All that the program changes.
    all: Places,
}

/// Tells each module which of its member expressions, and which elements of `for`-`of` loops, can
/// be used where they are stored.
pub(super) fn find(analyses: &mut [Analysis], parts: &[Parts<'_, '_>]) {
    let Some(first) = analyses.first() else {
        return;
    };
    // Any use of a built-in could then run code of the program.
    let changes = first.changes;
    if changes.globals || changes.patterns {
        return;
    }
    let sources: Vec<Source<'_, '_>> = analyses
        .iter()
        .zip(parts)
        .map(|(analysis, parts)| Source::new(analysis, parts))
        .collect();
    let have_uses = sources.iter().any(Source::has_uses);
    let have_lists = || first.structs.all.iter().any(|it| it.form == Form::List);
    if !have_uses && !have_lists() && !analyses.iter().any(Analysis::has_buffers) {
        return;
    }
    let mut program = Program::new(&sources);
    let effects: Vec<Effects> = sources
        .iter()
        .enumerate()
        .map(|(module, source)| program.effects(module, source))
        .collect();
    program.solve(&sources, &effects);
    let found: Vec<_> = sources
        .iter()
        .zip(&effects)
        .map(|(source, effects)| {
            let quiet = program.quiet(source, effects);
            let uses = Uses {
                program: &program,
                source,
                effects,
                found: FxHashSet::default(),
            };
            (uses.find(), quiet)
        })
        .collect();
    let changes = Arc::new(Changes {
        first: program.first,
        of_functions: program.changes,
    });
    for (analysis, (unchanged, quiet)) in analyses.iter_mut().zip(found) {
        analysis.unchanged = unchanged;
        analysis.quiet = quiet;
        analysis.function_changes = Arc::clone(&changes);
    }
}

impl<'r, 'a> Source<'r, 'a> {
    fn new(analysis: &'r Analysis, parts: &'r Parts<'_, 'a>) -> Self {
        let nodes = parts.collector.nodes;
        // Nodes are numbered in the order of the source, and before those in them.
        let mut ends: Vec<NodeId> = (0..nodes.len()).map(NodeId::from_usize).collect();
        for index in (1..ends.len()).rev() {
            let parent = nodes.parent_id(NodeId::from_usize(index)).index();
            ends[parent] = ends[parent].max(ends[index]);
        }
        Self {
            analysis,
            scoping: parts.collector.scoping,
            nodes,
            ends,
        }
    }

    fn end(&self, node: NodeId) -> NodeId {
        self.ends[node.index()]
    }

    /// The nodes that running a function runs, or making an instance of a class before that.
    fn regions(&self, node: NodeId) -> Vec<Region> {
        let AstKind::Class(it) = self.nodes.kind(node) else {
            return vec![(node, self.end(node))];
        };
        let values = it.body.body.iter().filter_map(|it| match it {
            ClassElement::PropertyDefinition(it) if !it.r#static => {
                it.value.as_ref().map(Expression::node_id)
            }
            _ => None,
        });
        values.map(|it| (it, self.end(it))).collect()
    }

    fn type_of(&self, it: &Expression<'a>) -> Type {
        self.analysis.type_of(self.scoping, it)
    }

    /// Whether the module has anything that this could help.
    fn has_uses(&self) -> bool {
        let structs = &self.analysis.structs;
        let mut held = structs.types.keys();
        held.any(|node| self.member(*node).is_some())
    }

    /// Whether converting a value to a primitive one, or reading its properties, runs no code of
    /// the program that isn't noted as a call.
    fn is_inert(&self, it: &Expression<'a>) -> bool {
        let it = it.get_inner_expression();
        if matches!(
            it,
            Expression::NullLiteral(_)
                | Expression::RegExpLiteral(_)
                | Expression::ArrowFunctionExpression(_)
                | Expression::FunctionExpression(_)
        ) {
            return true;
        }
        match it {
            Expression::Identifier(id) if globals::is_unresolved(self.scoping, id) => true,
            it => match self.type_of(it) {
                Type::Any | Type::Unknown => false,
                // A function that a method could call.
                Type::Instance(ty) => self.analysis.structs.all[ty.of.0].form != Form::Function,
                _ => true,
            },
        }
    }

    fn are_inert(&self, arguments: &[Argument<'a>]) -> bool {
        arguments.iter().all(|it| match it {
            Argument::SpreadElement(it) => self.is_inert(&it.argument),
            it => it.as_expression().is_some_and(|it| self.is_inert(it)),
        })
    }

    /// The object of a member expression, and the struct and field that it reads. The elements of
    /// a list or collection count as one field.
    fn member(&self, node: NodeId) -> Option<(&'r Expression<'a>, StructId, Option<usize>)> {
        let (object, name) = match self.nodes.kind(node) {
            AstKind::StaticMemberExpression(it) => (&it.object, it.property.name.to_string()),
            AstKind::PrivateFieldExpression(it) => {
                (&it.object, self.analysis.private_field(&it.field))
            }
            AstKind::ComputedMemberExpression(it) => {
                let name = structs::element_name(it).map(str::to_owned);
                (&it.object, name.unwrap_or_default())
            }
            _ => return None,
        };
        let of = self.analysis.kept(object)?.of;
        let index = match self.analysis.structs.all[of.0].form {
            Form::Class | Form::Object => self.analysis.field_place(object, &name).map(|it| it.1),
            _ => Some(0),
        };
        Some((object, of, index))
    }

    /// Whether something assigns or deletes this member expression, instead of reading it.
    fn is_assigned(&self, node: NodeId) -> bool {
        match self.nodes.kind(self.nodes.parent_id(node)) {
            AstKind::AssignmentExpression(it) => it.left.node_id() == node,
            AstKind::UnaryExpression(it) => it.operator == UnaryOperator::Delete,
            AstKind::ForInStatement(it) => it.right.node_id() != node,
            AstKind::ForOfStatement(it) => it.right.node_id() != node,
            AstKind::UpdateExpression(_)
            | AstKind::ArrayAssignmentTarget(_)
            | AstKind::ObjectAssignmentTarget(_)
            | AstKind::AssignmentTargetWithDefault(_)
            | AstKind::AssignmentTargetRest(_)
            | AstKind::AssignmentTargetPropertyIdentifier(_)
            | AstKind::AssignmentTargetPropertyProperty(_) => true,
            _ => false,
        }
    }
}

impl Program {
    fn new(sources: &[Source<'_, '_>]) -> Self {
        let structs = &sources[0].analysis.structs.all;
        let mut first = Vec::new();
        let mut count = 0;
        for structure in structs.iter() {
            first.push(count);
            count += structure.fields.len().max(1);
        }
        let classes = structs.iter().flat_map(|it| &it.classes);
        let constructors = classes.filter_map(|it| Some((it.module, it.constructor?)));
        let constructors = constructors.collect();
        let mut functions = FxHashMap::default();
        for (module, source) in sources.iter().enumerate() {
            for node in source.nodes.iter() {
                if matches!(
                    node.kind(),
                    AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) | AstKind::Class(_)
                ) {
                    let number = functions.len();
                    functions.insert((module, node.id()), number);
                }
            }
        }
        let none = Places::none(count);
        // Code that doesn't know them can assign their public fields.
        let mut opened = none.clone();
        for (first, structure) in first.iter().zip(structs.iter()) {
            let classes = structure.classes.iter().filter(|_| structure.is_opened);
            for field in classes.flat_map(|it| it.properties.iter().flatten()) {
                opened.add(first + field);
            }
            if structure.is_opened && matches!(structure.form, Form::List | Form::Object) {
                let fields = structure.fields.iter().enumerate();
                for (field, _) in fields.filter(|(_, it)| !it.is_fixed) {
                    opened.add(first + field);
                }
            }
        }
        Self {
            first,
            constructors,
            changes: vec![none.clone(); functions.len()],
            is_quiet: vec![true; functions.len()],
            functions,
            unknown: opened.clone(),
            all: opened,
        }
    }

    fn place(&self, of: StructId, field: usize) -> usize {
        self.first[of.0] + field
    }

    /// Finds what the nodes of a module do.
    fn effects(&self, module: usize, source: &Source<'_, '_>) -> Effects {
        let mut found = Vec::new();
        for node in source.nodes.iter() {
            let id = node.id();
            let calls = self.called(module, source, id);
            let is_known = !calls.is_empty();
            if is_known {
                found.push((id, Effect::Call(calls)));
            }
            let implied = self.called(module, source, structs::implied_call_at(id));
            if !implied.is_empty() {
                found.push((id, Effect::Call(implied)));
            }
            let mut add = |effect| found.push((id, effect));
            if let Some((object, of, field)) = source.member(id) {
                if !is_known && source.is_assigned(id) {
                    let parent = source.nodes.parent_id(id);
                    let is_accessor = source.analysis.calls_directly(parent);
                    match field {
                        // The accessor is what the assignment calls.
                        None if is_accessor => {}
                        None => {
                            let count = source.analysis.structs.all[of.0].fields.len();
                            (0..count).for_each(|it| add(Effect::Change(self.place(of, it))));
                        }
                        Some(field) if self.is_start(module, source, id, object) => {
                            add(Effect::Start(self.place(of, field)));
                        }
                        Some(field) => add(Effect::Change(self.place(of, field))),
                    }
                }
                if let AstKind::ComputedMemberExpression(it) = node.kind()
                    && !source.is_inert(&it.expression)
                {
                    add(Effect::Unknown);
                }
                continue;
            }
            if let AstKind::CallExpression(it) = node.kind()
                && source.analysis.structs.assigns.contains_key(&id)
                && let Some((target, _)) = structs::object_assign(it)
                && let Some(ty) = source.analysis.structs.types.get(&target.node_id())
            {
                let count = source.analysis.structs.all[ty.of.0].fields.len();
                (0..count).for_each(|it| add(Effect::Change(self.place(ty.of, it))));
                continue;
            }
            if let Some(effect) = self.effect(source, node.kind(), is_known) {
                add(effect);
            }
        }
        found
    }

    /// Whether this assigns a field of what the constructor that it is in makes.
    fn is_start(
        &self,
        module: usize,
        source: &Source<'_, '_>,
        node: NodeId,
        object: &Expression<'_>,
    ) -> bool {
        let mut parents = source.nodes.ancestor_ids(node);
        let function = parents.find(|it| {
            matches!(
                source.nodes.kind(*it),
                AstKind::Function(_)
                    | AstKind::ArrowFunctionExpression(_)
                    | AstKind::PropertyDefinition(_)
                    | AstKind::StaticBlock(_)
            )
        });
        matches!(object, Expression::ThisExpression(_))
            && function.is_some_and(|it| self.constructors.contains(&(module, it)))
    }

    /// The numbers of the functions that a node calls.
    fn called(&self, module: usize, source: &Source<'_, '_>, node: NodeId) -> Vec<usize> {
        let analysis = source.analysis;
        let called = analysis.called(module, node);
        let several = analysis.dispatches.get(&node);
        let several = several.into_iter().flatten();
        let several = several.map(|(_, it)| (it.module, it.function));
        let mut found: Vec<usize> = called
            .into_iter()
            .chain(several)
            .map(|it| self.functions[&it])
            .collect();
        // What gives the fields of an instance their first values.
        let structs = &analysis.structs;
        let made = structs.made.get(&node).copied().and_then(|class| {
            // What is thrown is put in an object.
            let of = structs.own(node)?.of;
            Some((of, class))
        });
        let made = made.or_else(|| structs.super_calls.get(&node).copied());
        if let Some((of, class)) = made {
            let classes = &structs.all[of.0].classes;
            let mut next = Some(class);
            while let Some(class) = next {
                let it = &classes[class];
                found.extend(it.node.map(|node| self.functions[&(it.module, node)]));
                next = it.parent;
            }
        }
        found
    }

    /// What running a node that isn't a member of an instance can do.
    fn effect(&self, source: &Source<'_, '_>, kind: AstKind<'_>, is_known: bool) -> Option<Effect> {
        let is_inert = |it: &Expression<'_>| source.is_inert(it);
        let is_quiet = match kind {
            AstKind::AwaitExpression(_)
            | AstKind::YieldExpression(_)
            | AstKind::ImportExpression(_) => return Some(Effect::Suspend),
            AstKind::CallExpression(it) if source.analysis.late.contains(&it.node_id.get()) => {
                return Some(Effect::Suspend);
            }
            AstKind::VariableDeclaration(it) => !it.kind.is_using(),
            AstKind::CallExpression(it) if !is_known => return self.effect_of_call(source, it),
            AstKind::NewExpression(it) => is_known || is_quiet_new(source, it),
            AstKind::StaticMemberExpression(it) => is_known || is_inert(&it.object),
            AstKind::TaggedTemplateExpression(_) | AstKind::PrivateFieldExpression(_) => is_known,
            AstKind::ComputedMemberExpression(it) => {
                is_known || is_inert(&it.object) && is_inert(&it.expression)
            }
            AstKind::BinaryExpression(it) => match it.operator {
                BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => true,
                BinaryOperator::Equality | BinaryOperator::Inequality
                    if matches!(it.left, Expression::NullLiteral(_))
                        || matches!(it.right, Expression::NullLiteral(_)) =>
                {
                    true
                }
                _ => is_inert(&it.left) && is_inert(&it.right),
            },
            AstKind::UnaryExpression(it) => match it.operator {
                UnaryOperator::Typeof | UnaryOperator::LogicalNot | UnaryOperator::Void => true,
                UnaryOperator::Delete => false,
                _ => is_inert(&it.argument),
            },
            // The type of what it changes isn't that of an expression.
            AstKind::UpdateExpression(it) => match &it.argument {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                    is_plain_variable(source, id)
                }
                _ => true,
            },
            AstKind::AssignmentExpression(it) => match &it.left {
                AssignmentTarget::AssignmentTargetIdentifier(id) => {
                    it.operator == AssignmentOperator::Assign
                        || it.operator.is_logical()
                        || is_plain_variable(source, id) && is_inert(&it.right)
                }
                AssignmentTarget::ArrayAssignmentTarget(_)
                | AssignmentTarget::ObjectAssignmentTarget(_) => false,
                _ => {
                    it.operator == AssignmentOperator::Assign
                        || it.operator.is_logical()
                        || is_inert(&it.right)
                }
            },
            AstKind::TemplateLiteral(it) => it.expressions.iter().all(is_inert),
            AstKind::SpreadElement(it) => is_inert(&it.argument),
            AstKind::ForInStatement(it) => is_inert(&it.right),
            AstKind::ForOfStatement(it) => {
                if it.r#await {
                    return Some(Effect::Suspend);
                }
                source.analysis.numbered_loop(it).is_some() || is_inert(&it.right)
            }
            AstKind::VariableDeclarator(it) => {
                matches!(it.id, BindingPattern::BindingIdentifier(_))
                    || it.init.as_ref().is_none_or(is_inert)
            }
            AstKind::ObjectPattern(_) | AstKind::ArrayPattern(_) => {
                return None;
            }
            // Those that aren't structs, which `extends` or a name in brackets could run code for.
            AstKind::Class(it) => source
                .analysis
                .structs
                .by_class
                .contains_key(&it.node_id.get()),
            _ => true,
        };
        (!is_quiet).then_some(Effect::Unknown)
    }

    /// What a call of something that isn't a function of the program does.
    fn effect_of_call(&self, source: &Source<'_, '_>, it: &CallExpression<'_>) -> Option<Effect> {
        let (analysis, scoping) = (source.analysis, source.scoping);
        let are_inert = source.are_inert(&it.arguments);
        if let AstKind::ForOfStatement(parent) =
            source.nodes.kind(source.nodes.parent_id(it.node_id.get()))
            && analysis.numbered_loop(parent).is_some()
            && parent.right.node_id() == it.node_id.get()
        {
            return None;
        }
        if let Expression::StaticMemberExpression(member) = &it.callee
            && analysis
                .structs
                .types
                .contains_key(&member.object.node_id())
        {
            // The nodes of a callback that is right there are in this one.
            if let Some((of, method)) = analysis.list_call(it) {
                // It calls a function that isn't there, which can do anything.
                if analysis.given_function(it).is_some() {
                    return Some(Effect::Suspend);
                }
                let list = analysis.list(&member.object);
                let has_primitives =
                    list.is_some_and(|(_, element)| !matches!(element, Type::Any | Type::Unknown));
                let is_quiet = match method {
                    ListMethod::Concat => true,
                    method if method.takes_elements() => true,
                    // These need the text of each element.
                    ListMethod::Join => {
                        let calls = list.is_some_and(|(_, it)| matches!(it, Type::Instance(_)));
                        has_primitives && !calls && are_inert
                    }
                    method if method.is_sort() && it.arguments.is_empty() => has_primitives,
                    _ => are_inert,
                };
                if !is_quiet {
                    return Some(Effect::Suspend);
                }
                return match method {
                    ListMethod::Push
                    | ListMethod::Pop
                    | ListMethod::Shift
                    | ListMethod::Unshift
                    | ListMethod::Splice
                    | ListMethod::Fill
                    | ListMethod::Reverse
                    | ListMethod::Sort => Some(Effect::Change(self.place(of.of, 0))),
                    _ => None,
                };
            }
            if let Some((_, method)) = analysis.map_call(it) {
                return match method {
                    MapMethod::Set | MapMethod::Add | MapMethod::Delete | MapMethod::Clear => {
                        // Not the instance of a class that extends the collection.
                        let (kept, ..) = analysis.collection(&member.object)?;
                        Some(Effect::Change(self.place(kept.of, 0)))
                    }
                    MapMethod::Get | MapMethod::Has => None,
                    MapMethod::ForEach => (!are_inert).then_some(Effect::Suspend),
                };
            }
        }
        let is_built_in = analysis.math_call(scoping, it).is_some()
            || analysis.math_spread(scoping, it).is_some()
            || analysis.global_call(scoping, it).is_some()
            || analysis.built_in(scoping, it).is_some()
            || analysis.string_call(scoping, it).is_some()
            || analysis.to_fixed(scoping, it).is_some()
            || analysis.pattern_test(scoping, it).is_some()
            || analysis.own_test(it).is_some()
            || structs::object_items(it).is_some()
            || !analysis.changes.console
                && structs::print_console(it)
                    .is_some_and(|console| globals::is_unresolved(scoping, console));
        (!is_built_in || !are_inert).then_some(Effect::Unknown)
    }

    /// Finds what each function can change.
    fn solve(&mut self, sources: &[Source<'_, '_>], effects: &[Effects]) {
        let mut calls = vec![Vec::<usize>::new(); self.functions.len()];
        let mut runs_unknown = vec![false; self.functions.len()];
        let mut suspends = vec![false; self.functions.len()];
        let mut unknown = Vec::new();
        // Code that a function lets run doesn't go on with a constructor that waits for it.
        let mut changed = self.all.clone();
        for (_, effect) in effects.iter().flatten() {
            match effect {
                Effect::Change(place) => {
                    changed.add(*place);
                    self.all.add(*place);
                }
                Effect::Start(place) => self.all.add(*place),
                _ => {}
            }
        }
        for (&(module, node), &number) in &self.functions {
            let source = &sources[module];
            let regions = source.regions(node);
            let run = regions.iter().flat_map(|it| within(&effects[module], *it));
            for (_, effect) in run {
                match effect {
                    Effect::Change(place) => self.changes[number].add(*place),
                    // Only the caller of the constructor gets to see it.
                    Effect::Start(_) => {}
                    Effect::Call(functions) => calls[number].extend(functions),
                    Effect::Unknown => runs_unknown[number] = true,
                    Effect::Suspend => suspends[number] = true,
                }
            }
            calls[number].sort_unstable();
            calls[number].dedup();
            // Those that something else than a direct call can run.
            let direct = source.analysis.direct.get(&node);
            if direct.is_none_or(|it| {
                it.needs_object || it.is_value() || it.is_async() || it.is_generator
            }) {
                unknown.push(number);
            }
        }
        for (&(module, node), &number) in &self.functions {
            let direct = sources[module].analysis.direct.get(&node);
            let waits = direct.is_none_or(|it| it.is_async() || it.is_generator);
            self.is_quiet[number] = !waits && !runs_unknown[number] && !suspends[number];
        }
        loop {
            let mut has_changed = false;
            for number in 0..calls.len() {
                if self.is_quiet[number] && !calls[number].iter().all(|it| self.is_quiet[*it]) {
                    self.is_quiet[number] = false;
                    has_changed = true;
                }
                let mut changes = self.changes[number].clone();
                for called in &calls[number] {
                    changes.add_all(&self.changes[*called]);
                }
                if runs_unknown[number] {
                    changes.add_all(&self.unknown);
                }
                if suspends[number] {
                    changes.add_all(&changed);
                }
                if changes != self.changes[number] {
                    self.changes[number] = changes;
                    has_changed = true;
                }
            }
            for number in &unknown {
                self.unknown.add_all(&self.changes[*number]);
            }
            if !has_changed {
                break;
            }
        }
    }

    /// The calls in a module of nothing but quiet functions, and the numbers of those.
    fn quiet(&self, source: &Source<'_, '_>, effects: &Effects) -> FxHashMap<NodeId, Vec<usize>> {
        let of_node = effects.chunk_by(|(node, _), (other, _)| node == other);
        let quiet = of_node.filter_map(|effects| {
            let node = effects[0].0;
            if !matches!(source.nodes.kind(node), AstKind::CallExpression(_)) {
                return None;
            }
            let mut called = Vec::new();
            for (_, effect) in effects {
                match effect {
                    Effect::Call(functions) if functions.iter().all(|it| self.is_quiet[*it]) => {
                        called.extend(functions);
                    }
                    _ => return None,
                }
            }
            Some((node, called))
        });
        quiet.collect()
    }

    /// Whether something in `region` can change the place.
    fn can_change(&self, effects: &Effects, region: Region, place: usize) -> bool {
        self.all.has(place)
            && within(effects, region)
                .iter()
                .any(|(_, effect)| match effect {
                    Effect::Change(changed) | Effect::Start(changed) => *changed == place,
                    Effect::Call(functions) => {
                        let mut functions = functions.iter();
                        functions.any(|it| self.changes[*it].has(place))
                    }
                    Effect::Unknown => self.unknown.has(place),
                    Effect::Suspend => true,
                })
    }
}

/// Whether `new` makes something of the language's own without running code of the program.
fn is_quiet_new(source: &Source<'_, '_>, it: &NewExpression<'_>) -> bool {
    let is_struct = source
        .analysis
        .structs
        .types
        .contains_key(&it.node_id.get());
    let is_named = matches!(&it.callee, Expression::Identifier(id)
        if globals::is_unresolved(source.scoping, id)
            && matches!(id.name.as_str(),
                "Array" | "Error" | "Map" | "RangeError" | "Set" | "SyntaxError" | "TypeError"));
    (is_struct || is_named) && source.are_inert(&it.arguments)
}

/// Whether a variable holds something that calculating with it runs no code for.
fn is_plain_variable(source: &Source<'_, '_>, id: &IdentifierReference<'_>) -> bool {
    let reference = id.reference_id.get();
    let symbol = reference.and_then(|it| source.scoping.get_reference(it).symbol_id());
    let variable = symbol.and_then(|it| source.analysis.variables.get(&it));
    variable.is_some_and(|it| !matches!(it.ty, Type::Any | Type::Unknown))
}

/// What the nodes of a region do.
fn within(effects: &Effects, (first, last): Region) -> &[(NodeId, Effect)] {
    let start = effects.partition_point(|(node, _)| *node < first);
    let end = effects.partition_point(|(node, _)| *node <= last);
    &effects[start..end]
}

/// Looks for the uses in a module that need no copy.
struct Uses<'r, 'a> {
    program: &'r Program,
    source: &'r Source<'r, 'a>,
    effects: &'r Effects,
    found: FxHashSet<NodeId>,
}

impl<'a> Uses<'_, 'a> {
    fn find(mut self) -> FxHashSet<NodeId> {
        let (source, nodes) = (self.source, self.source.nodes);
        for node in nodes.iter() {
            let id = node.id();
            match node.kind() {
                AstKind::VariableDeclarator(it) => {
                    if let Some(value) = &it.init {
                        let declaration = nodes.parent_id(id);
                        let mut block = nodes.parent_id(declaration);
                        // Its variables are in scope in the cases that follow too.
                        if matches!(nodes.kind(block), AstKind::SwitchCase(_)) {
                            block = nodes.parent_id(block);
                        }
                        self.path(value, (id, source.end(block)));
                    }
                }
                AstKind::ForOfStatement(it) => {
                    let body = it.body.node_id();
                    let numbered = source.analysis.numbered_loop(it);
                    let goes_through = numbered.map_or(&it.right, |(_, _, object, _)| object);
                    if matches!(it.left, ForStatementLeft::VariableDeclaration(_))
                        && !it.r#await
                        && let Some((list, _)) = source.analysis.list(goes_through)
                        && !self.program.can_change(
                            self.effects,
                            (body, source.end(body)),
                            self.program.place(list.of, 0),
                        )
                    {
                        self.found.insert(id);
                        self.path(goes_through, (body, source.end(body)));
                    }
                }
                AstKind::CallExpression(it) if source.analysis.calls_directly(id) => {
                    let region = (id, source.end(id));
                    self.arguments(&it.arguments, region);
                    match &it.callee {
                        Expression::StaticMemberExpression(it) => self.path(&it.object, region),
                        Expression::ComputedMemberExpression(it) => self.path(&it.object, region),
                        Expression::PrivateFieldExpression(it) => self.path(&it.object, region),
                        _ => {}
                    }
                }
                AstKind::CallExpression(it) if source.analysis.called_value(it).is_some() => {
                    let region = (id, source.end(id));
                    self.arguments(&it.arguments, region);
                    if !it.optional {
                        self.path(&it.callee, region);
                    }
                }
                AstKind::CallExpression(it) => {
                    let list = source.analysis.list_call(it);
                    if let Expression::StaticMemberExpression(member) = &it.callee
                        && (list.is_some() || source.analysis.map_call(it).is_some())
                    {
                        self.path(&member.object, (id, source.end(id)));
                    }
                    if let Some((list, _)) = list
                        && let Some(callback) = Callback::of(it)
                    {
                        let function = callback.function.node_id();
                        if !self.program.can_change(
                            self.effects,
                            (function, source.end(function)),
                            self.program.place(list.of, 0),
                        ) {
                            self.found.insert(id);
                        }
                    }
                }
                AstKind::NewExpression(it) if source.analysis.calls_directly(id) => {
                    self.arguments(&it.arguments, (id, source.end(id)));
                }
                AstKind::AssignmentExpression(it) => {
                    if let AssignmentTarget::ComputedMemberExpression(target) = &it.left
                        && source.analysis.list(&target.object).is_some()
                    {
                        self.path(&target.object, (id, source.end(id)));
                    }
                }
                _ => {}
            }
        }
        self.found
    }

    fn arguments(&mut self, arguments: &[Argument<'a>], region: Region) {
        for argument in arguments.iter().filter_map(Argument::as_expression) {
            self.path(argument, region);
        }
    }

    /// Notes the member expressions that `value` consists of, if nothing in `region`, in which the
    /// program uses it, can change what they read.
    fn path(&mut self, value: &Expression<'a>, region: Region) {
        let mut value = value.get_inner_expression();
        while let Some((object, of, Some(field))) = self.source.member(value.node_id()) {
            let node = value.node_id();
            let place = self.program.place(of, field);
            if self.source.analysis.calls_directly(node)
                || self.program.can_change(self.effects, region, place)
            {
                return;
            }
            self.found.insert(node);
            value = object.get_inner_expression();
        }
    }
}

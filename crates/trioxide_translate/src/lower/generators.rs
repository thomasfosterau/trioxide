//! Generators that need no object (ECMA-262 §27.5).
//!
//! If something goes through a generator right away and nothing else has it, its code can call the
//! body of the loop at each `yield`, like [`Iterator::for_each`]. That is a Rust function like any
//! other, which rustc can inline into the loop. Only where the body itself waits, as with an
//! `await`, or the program has the generator's object, is the code a coroutine.

use std::fmt::Write as _;

use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionExpression, BreakStatement, CallExpression, Class, ContinueStatement,
        Expression, ForOfStatement, Function, ReturnStatement, TryStatement, YieldExpression,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::{node::NodeId, scope::ScopeFlags};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Ex, Exits, Jump, Lowerer, expression::returned, statement::label};
use crate::{
    analysis::{Direct, FunctionPlace, Type, home},
    module::{Graph, Module},
    structs::{Items, array_from, implied_call, implied_call_at},
};

/// How the code of a generator without an object runs.
#[derive(Debug, Clone)]
pub(super) enum Runs {
    /// With the coroutine of this name, and what puts what it yields into this variable.
    With(String, String),
    /// As part of the coroutine here.
    Inside,
    /// With this code for the body of a loop.
    WithLoop(LoopBody),
}

/// What a generator's code gives its values to.
#[derive(Debug, Clone)]
pub(super) enum LoopBody {
    /// The variable of this name, which [`BODY`] stands for the declaration of. That can change what
    /// the arguments are.
    Declared(String),
    /// This reference.
    Given(String),
}

/// Where the code of a loop's body goes.
const BODY: &str = "\u{1}";

/// Which code the generators need that are called directly.
#[derive(Debug, Default)]
pub(super) struct Generators {
    /// Those whose code can call the body of a loop.
    able: FxHashSet<FunctionPlace>,
    /// Those of them that something has do so.
    pub running: FxHashSet<FunctionPlace>,
    /// Those whose code has to be a coroutine for something.
    pub suspending: FxHashSet<FunctionPlace>,
    /// The type of what those yield that can call the body of a loop, if they only yield strings,
    /// numbers or booleans.
    primitives: FxHashMap<FunctionPlace, Type>,
}

/// Something that goes through a generator.
struct Use {
    /// The generator that this is in, if it suspends as part of that.
    inside: Option<FunctionPlace>,
    function: FunctionPlace,
    runs: bool,
    suspends: bool,
}

impl Generators {
    pub fn of(graph: &Graph<'_>) -> Self {
        let mut all = Self::default();
        let mut uses = Vec::new();
        for (place, module) in graph.0.iter().enumerate() {
            let analysis = &module.analysis;
            let is_patched = analysis.changes.generators;
            for (id, direct) in &analysis.direct {
                if !direct.is_generator() || direct.is_async_generator() {
                    continue;
                }
                if !is_patched && can_run(module, *id) {
                    all.able.insert((place, *id));
                }
                if direct.needs_object || has_faced_method(module, *id) {
                    all.suspending.insert((place, *id));
                }
            }
            all.find_uses(graph, place, &mut uses);
            all.suspending.extend(shown(module, place));
        }
        // `yield*` is a part of the generator around it.
        let mut delegates = Vec::new();
        for (place, module) in graph.0.iter().enumerate() {
            for (id, direct) in &module.analysis.direct {
                if direct.is_generator() && all.able.contains(&(place, *id)) {
                    delegates.push(((place, *id), delegated(graph, place, *id)));
                }
            }
        }
        loop {
            let count = all.able.len();
            for (function, delegated) in &delegates {
                let is_able = delegated
                    .as_ref()
                    .is_some_and(|it| it.iter().all(|it| all.able.contains(it)));
                if !is_able {
                    all.able.remove(function);
                }
            }
            if all.able.len() == count {
                break;
            }
        }
        delegates.retain(|(it, _)| all.able.contains(it));
        all.find_primitives(graph, &delegates);
        // What is inside others runs or suspends as those do.
        loop {
            let count = all.running.len() + all.suspending.len();
            for it in &uses {
                let (mut runs, mut suspends) = (it.runs, it.suspends);
                if let Some(around) = it.inside {
                    runs |= all.running.contains(&around);
                    suspends |= all.suspending.contains(&around);
                }
                if !all.able.contains(&it.function) {
                    suspends |= runs;
                    runs = false;
                }
                if runs {
                    all.running.insert(it.function);
                }
                if suspends {
                    all.suspending.insert(it.function);
                }
            }
            if all.running.len() + all.suspending.len() == count {
                break;
            }
        }
        all
    }

    /// Finds out which generators only yield primitive values of one type, given which others each
    /// goes through with `yield*`.
    fn find_primitives(&mut self, graph: &Graph<'_>, delegates: &[Delegates]) {
        let mut types: FxHashMap<_, _> = FxHashMap::default();
        for ((place, id), delegated) in delegates {
            let generators = delegated.iter().flatten().count();
            let ty = own_primitives(&graph.0[*place], *id, generators);
            types.insert((*place, *id), ty);
        }
        // Those that go through each other yield the same.
        loop {
            let mut has_changed = false;
            for (function, delegated) in delegates {
                for inner in delegated.iter().flatten() {
                    let ty = joined(types[function], types[inner]);
                    has_changed |= ty != types[function];
                    types.insert(*function, ty);
                }
            }
            if !has_changed {
                break;
            }
        }
        // A loop gives what it gets to all of them alike.
        loop {
            let mut has_changed = false;
            for (function, delegated) in delegates {
                for inner in delegated.iter().flatten() {
                    if types[inner] != types[function] {
                        has_changed |= types[inner] != Type::Any || types[function] != Type::Any;
                        types.insert(*inner, Type::Any);
                        types.insert(*function, Type::Any);
                    }
                }
            }
            if !has_changed {
                break;
            }
        }
        types.retain(|_, ty| !matches!(ty, Type::Any | Type::Unknown));
        self.primitives = types;
    }

    /// Adds the calls of generators in the module at `place`.
    fn find_uses(&mut self, graph: &Graph<'_>, place: usize, uses: &mut Vec<Use>) {
        let module = &graph.0[place];
        let analysis = &module.analysis;
        let is_generator = |(place, function): FunctionPlace| {
            let direct = graph.0[place].analysis.direct.get(&function);
            direct.is_some_and(|it| it.is_generator() && !it.is_async_generator())
        };
        for (_, target) in analysis.dispatches.values().flatten() {
            self.suspending.insert((target.module, target.function));
        }
        let functions = analysis.frame_of.iter();
        let functions: FxHashMap<_, _> = functions.map(|(node, frame)| (*frame, *node)).collect();
        for (call, function) in analysis.calls(place).filter(|(_, it)| is_generator(*it)) {
            let Some(frame) = analysis.generating.get(&call) else {
                self.suspending.insert(function);
                continue;
            };
            let around = functions.get(&home(&analysis.frames, *frame));
            let around = around.map(|it| (place, *it)).filter(|it| is_generator(*it));
            let mut found = Use {
                inside: None,
                function,
                runs: false,
                suspends: false,
            };
            match Way::of(module, call) {
                Way::All => found.runs = true,
                Way::Suspending => match around {
                    Some(_) => found.inside = around,
                    None => found.suspends = true,
                },
                Way::Unknown => {
                    found.runs = true;
                    found.suspends = true;
                }
            }
            uses.push(found);
        }
    }
}

/// The methods of classes whose instances untyped code gets, which calls them through objects.
fn shown(module: &Module<'_>, place: usize) -> Vec<FunctionPlace> {
    let opened = module.analysis.structs.all.iter();
    let classes = opened.filter(|it| it.is_opened).flat_map(|it| &it.classes);
    let nodes = classes.filter(|it| it.module == place);
    let nodes = nodes.filter_map(|it| module.nodes.kind(it.node?).as_class());
    let methods = nodes
        .flat_map(|it| &it.body.body)
        .filter_map(|it| match it {
            oxc_ast::ast::ClassElement::MethodDefinition(it) if !it.r#static => {
                Some(it.value.node_id.get())
            }
            _ => None,
        });
    let direct = &module.analysis.direct;
    let generators = methods.filter(|it| {
        let it = direct.get(it);
        it.is_some_and(|it| it.is_generator() && !it.is_async_generator())
    });
    generators.map(|it| (place, it)).collect()
}

/// A generator, and those that it goes through with `yield*`, unless it does so with other values.
type Delegates = (FunctionPlace, Option<Vec<FunctionPlace>>);

/// The type of primitive values that are of both types. `Unknown` is for none.
fn joined(a: Type, b: Type) -> Type {
    match (a, b) {
        (Type::Unknown, ty) | (ty, Type::Unknown) => ty,
        _ if a == b => a,
        (Type::Number, Type::OptionalNumber) | (Type::OptionalNumber, Type::Number) => {
            Type::OptionalNumber
        }
        (Type::String, Type::OptionalString) | (Type::OptionalString, Type::String) => {
            Type::OptionalString
        }
        _ => Type::Any,
    }
}

/// The type of the primitive values that the code of the generator at `id` yields itself, unless it
/// goes through something else than that many `generators` with `yield*`.
fn own_primitives(module: &Module<'_>, id: NodeId, generators: usize) -> Type {
    let Some(body) = module
        .nodes
        .kind(id)
        .as_function()
        .and_then(|it| it.body.as_ref())
    else {
        return Type::Any;
    };
    let mut finder = Finder::new(module);
    finder.visit_function_body(body);
    if finder.delegated.len() != generators {
        return Type::Any;
    }
    let types = finder.yielded.iter().map(|it| {
        let ty = it.map(|it| module.analysis.type_of(&module.scoping, it));
        match ty {
            Some(Type::Number | Type::Integer) => Type::Number,
            Some(Type::OptionalNumber | Type::OptionalInteger) => Type::OptionalNumber,
            Some(ty @ (Type::String | Type::OptionalString | Type::Boolean)) => ty,
            _ => Type::Any,
        }
    });
    types.fold(Type::Unknown, joined)
}

/// How something goes through a generator.
enum Way {
    /// All at once.
    All,
    /// Together with the code around it.
    Suspending,
    Unknown,
}

impl Way {
    /// For the generator that the call at `call` gives.
    fn of(module: &Module<'_>, call: NodeId) -> Self {
        let nodes = &module.nodes;
        // Methods that the source doesn't name are only known to be called if there is an object.
        let is_implied = call.index() >= nodes.len();
        let mut node = if is_implied {
            implied_call_at(call)
        } else {
            call
        };
        loop {
            let parent = nodes.parent_id(node);
            return match nodes.kind(parent) {
                AstKind::ParenthesizedExpression(_) => {
                    node = parent;
                    continue;
                }
                AstKind::ForOfStatement(it) if is_implied && !is_instance(module, &it.right) => {
                    Self::Unknown
                }
                AstKind::ForOfStatement(it) => {
                    if module.analysis.suspending.contains(&it.node_id.get()) {
                        Self::Suspending
                    } else {
                        Self::All
                    }
                }
                AstKind::YieldExpression(it)
                    if !is_implied
                        || (it.argument.as_ref()).is_some_and(|it| is_instance(module, it)) =>
                {
                    Self::Suspending
                }
                // Arguments can't be instances, which some yield.
                AstKind::SpreadElement(_)
                    if matches!(
                        nodes.parent_kind(parent),
                        AstKind::CallExpression(_) | AstKind::NewExpression(_)
                    ) =>
                {
                    Self::Unknown
                }
                AstKind::SpreadElement(it) if !is_implied || is_instance(module, &it.argument) => {
                    Self::All
                }
                _ => Self::Unknown,
            };
        }
    }
}

/// Whether a function is a method that objects for untyped code have too.
fn has_faced_method(module: &Module<'_>, function: NodeId) -> bool {
    let method = module.nodes.parent_id(function);
    let class = module.nodes.ancestor_ids(method).nth(1);
    let structs = &module.analysis.structs;
    let class = class.and_then(|it| structs.by_class.get(&it));
    class.is_some_and(|(id, _)| structs.all[id.0].is_opened)
}

/// Whether `it` is an instance for sure.
fn is_instance(module: &Module<'_>, it: &Expression<'_>) -> bool {
    let ty = module.analysis.type_of(&module.scoping, it);
    matches!(ty, Type::Instance(ty) if !ty.is_nullable)
}

/// The generators that the one at `id` goes through with `yield*`, or `None` if it does so with
/// something that isn't one for sure, nor a list or collection.
fn delegated(graph: &Graph<'_>, place: usize, id: NodeId) -> Option<Vec<FunctionPlace>> {
    let module = &graph.0[place];
    let analysis = &module.analysis;
    let function = module.nodes.kind(id).as_function()?;
    let mut finder = Finder::new(module);
    finder.visit_function_body(function.body.as_ref()?);
    let mut found = Vec::new();
    let is_typed = analysis.direct.get(&id)?.yields().is_some();
    for values in finder.delegated {
        let is_generator = |call: &NodeId| {
            let direct = analysis.called(place, *call);
            let direct = direct.map(|(place, it)| &graph.0[place].analysis.direct[&it]);
            direct.is_some_and(|it| it.is_generator() && !it.is_async_generator())
        };
        let implied = implied_call(values);
        let call = match values.get_inner_expression() {
            Expression::CallExpression(it) => Some(it.node_id.get()).filter(is_generator),
            _ => None,
        };
        let implied = Some(implied).filter(|it| is_generator(it) && is_instance(module, values));
        if let Some(call) = call.or(implied) {
            found.push(analysis.called(place, call)?);
        } else {
            let is_known =
                matches!(analysis.iterated(values), Some((.., items)) if items != Items::Entries);
            if !is_known && (is_typed || !is_unused(module, values)) {
                return None;
            }
        }
    }
    Some(found)
}

/// Whether nothing uses what the `yield*` of some values gives itself.
fn is_unused(module: &Module<'_>, values: &Expression<'_>) -> bool {
    let nodes = &module.nodes;
    let delegate = nodes.parent_id(values.node_id());
    matches!(nodes.kind(delegate), AstKind::YieldExpression(_))
        && matches!(nodes.parent_kind(delegate), AstKind::ExpressionStatement(_))
}

/// Whether the code of the generator at `id` can call the body of a loop. Leaving the loop has to end
/// it, so nothing that runs then may yield, or go on.
fn can_run(module: &Module<'_>, id: NodeId) -> bool {
    let Some(body) = module
        .nodes
        .kind(id)
        .as_function()
        .and_then(|it| it.body.as_ref())
    else {
        return false;
    };
    let mut finder = Finder::new(module);
    finder.visit_function_body(body);
    !finder.goes_on && !finder.has_items
}

/// Looks through the code of a generator, without that of functions in it.
struct Finder<'e, 'a> {
    module: &'e Module<'a>,
    in_finalizer: bool,
    /// Whether a `finally` can yield or jump.
    goes_on: bool,
    /// Whether something in it is a Rust item of its own, of which there can only be one.
    has_items: bool,
    /// What it goes through with `yield*`.
    delegated: Vec<&'a Expression<'a>>,
    /// What it yields.
    yielded: Vec<Option<&'a Expression<'a>>>,
}

impl<'e, 'a> Finder<'e, 'a> {
    fn new(module: &'e Module<'a>) -> Self {
        Self {
            module,
            in_finalizer: false,
            goes_on: false,
            has_items: false,
            delegated: Vec::new(),
            yielded: Vec::new(),
        }
    }

    fn find_items(&mut self, function: NodeId) {
        let analysis = &self.module.analysis;
        let direct = analysis.direct.get(&function);
        self.has_items |= direct.is_some_and(|it| !it.is_callback())
            && !analysis.on_stack.functions.contains(&function);
    }
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_try_statement(&mut self, it: &TryStatement<'a>) {
        self.visit_block_statement(&it.block);
        if let Some(handler) = &it.handler {
            self.visit_catch_clause(handler);
        }
        if let Some(finalizer) = &it.finalizer {
            let around = std::mem::replace(&mut self.in_finalizer, true);
            self.visit_block_statement(finalizer);
            self.in_finalizer = around;
        }
    }

    fn visit_yield_expression(&mut self, it: &YieldExpression<'a>) {
        self.goes_on |= self.in_finalizer;
        if let Some(values) = it.argument.as_ref().filter(|_| it.delegate) {
            self.delegated.push(self.alloc(values));
        } else {
            let value = it.argument.as_ref().map(|it| self.alloc(it));
            self.yielded.push(value);
        }
        walk::walk_yield_expression(self, it);
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        self.goes_on |= self.in_finalizer;
        walk::walk_return_statement(self, it);
    }

    fn visit_break_statement(&mut self, _: &BreakStatement<'a>) {
        self.goes_on |= self.in_finalizer;
    }

    fn visit_continue_statement(&mut self, _: &ContinueStatement<'a>) {
        self.goes_on |= self.in_finalizer;
    }

    fn visit_function(&mut self, it: &Function<'a>, _: ScopeFlags) {
        self.find_items(it.node_id.get());
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.find_items(it.node_id.get());
    }

    fn visit_class(&mut self, _: &Class<'a>) {
        self.has_items = true;
    }
}

impl<'a> Lowerer<'_, 'a> {
    /// The generator that `it` is or has, with the call that gives it, if it needs no object.
    /// `is_async` is whether it has to be an async one, instead of one that isn't.
    fn generator(&self, it: &Expression<'a>, is_async: bool) -> Option<(NodeId, FunctionPlace)> {
        if self.module.analysis.changes.generators {
            return None;
        }
        let find = |call: NodeId| {
            let (place, function) = self.called(call)?;
            let is_generator = function.is_generator() && function.is_async_generator() == is_async;
            is_generator.then_some((call, place))
        };
        let called = match it.get_inner_expression() {
            Expression::CallExpression(call) => find(call.node_id.get()),
            _ => None,
        };
        called.or_else(|| find(implied_call(it)))
    }

    /// Whether the code of the generator that `it` is or has can call the body of a loop.
    pub(super) fn can_run_loop(&self, it: &Expression<'a>) -> bool {
        let generator = self.generator(it, false);
        generator.is_some_and(|(_, place)| self.names.generators.able.contains(&place))
    }

    /// The type of what a generator gives the body of a loop, unless that is any value.
    pub(super) fn given(&self, place: FunctionPlace, function: &Direct) -> Option<Type> {
        let primitive = || self.names.generators.primitives.get(&place).copied();
        function.yields().or_else(primitive)
    }

    /// Lowers the call that gives the generator which `it` is or has, if the generator needs no
    /// object, to the generator's code, for something that goes through all of it right away. That
    /// runs as `runs` says. Also returns the type of what it yields, unless that is any value.
    /// `is_async` is whether it has to be an async generator, instead of one that isn't.
    pub(super) fn generating(
        &mut self,
        it: &Expression<'a>,
        is_async: bool,
        runs: Runs,
    ) -> Option<(String, Option<Type>)> {
        let (node, place) = self.generator(it, is_async)?;
        let yields = self.called(node).and_then(|(_, function)| match runs {
            Runs::WithLoop(_) => self.given(place, function),
            _ => function.yields(),
        });
        self.generating.borrow_mut().insert(node, runs);
        let body = match it.get_inner_expression() {
            Expression::CallExpression(call) if call.node_id.get() == node => Some(self.call(call)),
            _ => self.implied_generator(it, is_async),
        };
        let is_missed = self.generating.borrow_mut().remove(&node).is_some();
        body.filter(|_| !is_missed).map(|it| (it.code, yields))
    }

    /// Calls the function at `path` for the code of a generator, with `body` as that of the loop.
    /// Also takes the arguments joined to one text.
    pub(super) fn running(
        &self,
        body: &LoopBody,
        place: FunctionPlace,
        function: &Direct,
        path: &str,
        (passed, arguments): (&[String], &str),
    ) -> Ex {
        let name = match body {
            LoopBody::Given(body) => {
                return Ex::value(format!("{path}_for_each({body}, {arguments})"));
            }
            LoopBody::Declared(name) => name,
        };
        let completion = format!("{path}_for_each(&mut {name}");
        if passed.is_empty() {
            return Ex::value(format!(
                "{{ {BODY} let completion = {completion}); {name}.finish(completion) }}"
            ));
        }
        // The body can assign the variables that the arguments refer to.
        let types = self.passed_references(place, function);
        let (mut values, mut names, mut kept) = (String::new(), String::new(), completion);
        for (index, argument) in passed.iter().enumerate() {
            let is_reference = types.get(index).copied().unwrap_or_default();
            let own = self.temporary(&format!("argument_{index}"));
            let _ = if is_reference {
                write!(values, "({argument}).clone(), ")
            } else {
                write!(values, "{argument}, ")
            };
            let _ = write!(names, "{own}, ");
            let _ = write!(kept, ", {}{own}", if is_reference { "&" } else { "" });
        }
        Ex::value(format!(
            "match ({values}) {{ ({names}) => {{
                {BODY} let completion = {kept}); {name}.finish(completion)
            }} }}"
        ))
    }

    /// Whether each argument that the function gets which direct calls of a generator call is a
    /// reference to a value that has to be kept.
    fn passed_references(&self, (place, id): FunctionPlace, function: &Direct) -> Vec<bool> {
        let analysis = &self.graph.0[place].analysis;
        let frame = &analysis.frames[analysis.frame_of[&id].0];
        let mut found = Vec::new();
        if function.is_method() {
            found.push(true);
        }
        // Variables around the generator that change are cells, which it shares.
        found.extend(frame.captures.iter().map(|_| false));
        let is_kept = |it: &String| {
            let passed_on = ["&dyn ", "&impl ", "&(", "&["];
            it.starts_with('&') && !passed_on.iter().any(|start| it.starts_with(start))
        };
        found.extend(self.parameter_types_of(place, function).iter().map(is_kept));
        found
    }

    /// Lowers a `for`-`of` loop over a generator whose code calls the loop's body, if there is one
    /// and the body never waits.
    pub(super) fn for_of_running(
        &mut self,
        it: &ForOfStatement<'a>,
        labels: &[String],
        head: &str,
        out: &mut String,
    ) -> bool {
        let suspends = self.module.analysis.suspending.contains(&it.node_id.get());
        if it.r#await || suspends && self.body.suspends() || !self.can_run_loop(&it.right) {
            return false;
        }
        let name = self.unique("iterations");
        let runs = Runs::WithLoop(LoopBody::Declared(name.clone()));
        let Some((call, yielded)) = self.generating(&it.right, false, runs) else {
            return false;
        };
        let id = self.id();
        self.jumps.push(Jump::Target {
            id,
            labels: labels.to_vec(),
            is_loop: true,
            is_breakable: true,
            iterator: None,
            continue_block: false,
            is_broken: false,
            is_continued: false,
        });
        self.jumps.push(Jump::Boundary {
            exits: Exits::default(),
            iteration_of: Some(id),
        });
        let was_in_loop = std::mem::replace(&mut self.body.is_in_loop, true);
        let mut code = String::new();
        let pattern = self.iteration_of_generator(it, yielded, &mut code);
        self.body.is_in_loop = was_in_loop;
        let exits = match self.jumps.pop() {
            Some(Jump::Boundary { exits, .. }) => exits,
            _ => Exits::default(),
        };
        let ty = yielded.map_or_else(|| "js::Value".to_owned(), |it| self.representation(it));
        let body = format!(
            "let mut {name} = js::Iterations::of(|{pattern}: {ty}| -> js::StatementCompletion {{
                {code} Ok(())
            }});"
        );
        let call = call.replacen(BODY, &body, 1);
        let mut after = String::new();
        self.propagate(&call, &exits, true, None, &mut after);
        let (is_broken, is_continued) = self.pop_target();
        let label = label(id, is_broken || is_continued);
        let _ = writeln!(out, "{label}{{ {head} {after} }}");
        true
    }

    /// Code for a `Vec` of items of type `item` with all that the generator which `it` is or has
    /// yields, if that needs no object. Those that yield instances are for typed lists, so there is
    /// none for any values.
    fn collected_values(&mut self, it: &Expression<'a>, item: Option<Type>) -> Option<String> {
        if self.can_run_loop(it) {
            let (values, body) = (self.temporary("values"), self.temporary("iterations"));
            let runs = Runs::WithLoop(LoopBody::Given(format!("&mut {body}")));
            let (call, ty) = self.generating(it, false, runs)?;
            let given = returned(ty.unwrap_or(Type::Any), "item".to_owned());
            if item.is_none() && matches!(ty, Some(Type::Instance(_) | Type::Mixed(_))) {
                return None;
            }
            let value = given.represented_as(item.unwrap_or(Type::Any));
            let ty = ty.map_or_else(|| "js::Value".to_owned(), |it| self.representation(it));
            return Some(format!(
                "{{ let mut {values} = ::std::vec::Vec::new();
                    let mut {body} = js::Iterations::of(|item: {ty}| {{
                        {values}.push({value}); Ok(())
                    }});
                    let completion = {call}; {body}.finish_all(completion)?; {values} }}"
            ));
        }
        let channel = self.temporary("channel");
        let yields = self.temporary("yields");
        let runs = Runs::With(channel.clone(), yields.clone());
        let (body, ty) = self.generating(it, false, runs)?;
        let Some(item) = item else {
            return ty.is_none().then(|| {
                format!(
                    "{{ let {channel} = js::Coroutine::default(); js::generated(&{channel}, {body})? }}"
                )
            });
        };
        let value = returned(ty.unwrap_or(Type::Any), "item".to_owned()).represented_as(item);
        let (made, next) = match ty {
            Some(ty) => (
                format!(
                    "let {yields} = js::Yields::<{}>::default();",
                    self.representation(ty)
                ),
                format!("|it| it.step_into(&{yields})"),
            ),
            None => (String::new(), "|it| it.step_value()".to_owned()),
        };
        Some(format!(
            "{{ let {channel} = js::Coroutine::default(); {made}
                js::generated_as(&{channel}, {body}, {next}, |item| Ok({value}))? }}"
        ))
    }

    /// Code for a `Vec` of all that the generator which `it` is or has yields, if that needs no
    /// object.
    pub(super) fn generated(&mut self, it: &Expression<'a>) -> Option<String> {
        self.collected_values(it, None)
    }

    /// The same as an iterator over items of type `item`, for a typed list.
    pub(super) fn generated_items(&mut self, it: &Expression<'a>, item: Type) -> Option<String> {
        let values = self.collected_values(it, Some(item))?;
        Some(format!("{values}.into_iter()"))
    }

    /// `yield* values` in a generator whose code calls the body of a loop.
    pub(super) fn delegated_loop(&mut self, values: &Expression<'a>) -> Option<String> {
        let generator = self.generator(values, false);
        let body = match generator {
            // The type of this one's body is known where it was called.
            Some((_, place))
                if self.names.recursive.contains(&place) && !self.body.is_recursive =>
            {
                "&mut &mut *loop_body"
            }
            _ => "&mut *loop_body",
        };
        let runs = Runs::WithLoop(LoopBody::Given(body.to_owned()));
        if let Some((call, _)) = self.generating(values, false, runs) {
            return Some(format!(
                "{{ let completion = {call}; js::delegated(&*loop_body, completion) }}"
            ));
        }
        let item = self.body.yields.unwrap_or(Type::Any);
        if self.module.analysis.iterated(values).is_some()
            && let Some(items) = self.iteration_of(values, item)
        {
            return Some(format!("js::run_all(&mut *loop_body, {items})"));
        }
        let values = (item == Type::Any).then(|| self.iterable(values, false).by_ref())?;
        Some(format!("js::run_values(&mut *loop_body, {values})"))
    }

    /// The parameter that a generator gets for the instances that it yields, with a reference that
    /// lives as long as `lifetime` says.
    pub(super) fn yields_parameter(&self, function: &Direct, lifetime: &str) -> String {
        let ty = function.yields().map(|it| self.representation(it));
        ty.map_or_else(String::new, |it| {
            format!("yields: &{lifetime} js::Yields<{it}>, ")
        })
    }

    /// The function that calls the body of a loop at each `yield` of a generator, whose code and
    /// parameters these are.
    pub(super) fn loop_function(
        &mut self,
        (name, public): (&str, &str),
        ty: Option<Type>,
        is_recursive: bool,
        (signature, code): (&str, &str),
    ) {
        let ty = ty.map_or_else(|| "js::Value".to_owned(), |it| self.representation(it));
        // The body in one that calls itself has the type of the body around it in its own.
        let body = if is_recursive {
            format!("&mut dyn js::LoopBody<{ty}>")
        } else {
            format!("&mut (impl js::LoopBody<{ty}> + ?Sized)")
        };
        let _ = write!(
            self.items,
            "\n{public}fn {name}_for_each(loop_body: {body}, {signature}) -> js::StatementCompletion<js::Value> {{
                let _depth = js::Depth::enter()?; {code}
            }}\n"
        );
    }

    /// `Array.from` of such a generator.
    pub(super) fn array_of_generated(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let iterable = array_from(it)?;
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let is_global = matches!(&member.object,
            Expression::Identifier(id) if self.symbol(id).is_none());
        if !is_global || self.module.analysis.changes.globals {
            return None;
        }
        let values = self.generated(iterable)?;
        Some(Ex::value(format!(
            "js::Value::Object(js::create_array_from_list({values}))"
        )))
    }
}

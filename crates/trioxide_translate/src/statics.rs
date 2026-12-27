//! Static members of classes, as functions and variables of their module.
//!
//! `class C { static made = 0; static of() { return new C(); } }` becomes
//! `class C {} let C.made = 0; function C.of() { return new C(); }`, and `C.of()` calls that
//! function, in other modules too. No other variable has a name with a dot. This is only done if
//! nothing can tell the difference. What is left is a class that can be a struct.
//!
//! If the program uses the class as a value too, that gets the members back as properties, by
//! statements after it like `C.made = C.made`, whose target has a name with [`SHOWN`] in front.
//! Nothing may assign to them or be a different `this` for the functions then.
//!
//! For older targets TypeScript writes `class C { static { this.made = 0; } }` or
//! `class C {} C.made = 0;` instead, which means the same.

use oxc_allocator::{Allocator, ArenaVec, CloneIn as _, GetAllocator as _, TakeIn as _};
use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionExpression, AssignmentTarget, BinaryExpression, BindingIdentifier,
        BindingPattern, CallExpression, Class, ClassElement, Declaration,
        ExportDefaultDeclarationKind, ExportSpecifier, Expression, ExpressionStatement,
        FormalParameterKind, FormalParameters, Function, FunctionBody, FunctionType,
        IdentifierName, IdentifierReference, ImportDeclarationSpecifier, ImportOrExportKind,
        ModuleDeclaration, ModuleExportName, NewExpression, NewTarget, ObjectPropertyKind,
        PrivateFieldExpression, PrivateIdentifier, PrivateInExpression, Program, PropertyKey,
        SequenceExpression, SimpleAssignmentTarget, Statement, StaticBlock, StaticMemberExpression,
        StringLiteral, Super, ThisExpression, UnaryExpression, VariableDeclaration,
        VariableDeclarationKind, VariableDeclarator,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::Scoping;
use oxc_span::{GetSpan as _, SPAN, Span};
use oxc_str::Ident;
use oxc_syntax::{
    node::NodeId,
    operator::{AssignmentOperator, BinaryOperator, UnaryOperator},
    scope::ScopeFlags,
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    class_variables::had_no_dead_zone,
    module::{Graph, Links, Module, Variable},
    named_callbacks,
    reads::Reads,
    structs::{ListMethod, is_inherited},
};

/// The start of the specifiers that modules import static members of others by.
const SPECIFIER: &str = ".static ";

/// What the function that a variable or function with this name holds is called.
pub fn function_name(variable: &str) -> &str {
    match variable.rsplit_once('.') {
        Some((class, name)) if !class.is_empty() => name,
        _ => variable,
    }
}

/// Whether a variable is for a static member. These have no dead zone: they are `undefined` until
/// their class gives them a value.
pub fn is_member(variable: &str) -> bool {
    original_name(variable).find('.').is_some_and(|at| at > 0)
}

/// The name of a variable that a module imports, or of a [copy](crate::copies), as the program has
/// it.
pub fn original_name(variable: &str) -> &str {
    let mut name = variable;
    while let Some((number, rest)) = name.split_once('.')
        && !number.is_empty()
        && number.bytes().all(|it| it.is_ascii_digit())
    {
        name = rest;
    }
    name
}

/// What a module requests to import what only the modules of the program see of the one at `place`.
pub fn specifier(place: usize) -> String {
    format!("{SPECIFIER}{place}")
}

/// The name that a module exports a variable by for those.
pub fn hidden_export(variable: &str) -> String {
    format!("{variable}{EXPORT}")
}

/// Whether modules only have an export of this name for each other.
pub fn is_hidden_export(name: &str) -> bool {
    name.ends_with(EXPORT)
}

/// The end of the names of those exports, which is in no identifier and no text that anyone would
/// export something as.
const EXPORT: &str = "\0static";

/// What the names of the properties start with that show a class's members to code that has the
/// class as a value.
const SHOWN: &str = ".shown ";

/// As [`SHOWN`], for methods, which aren't enumerable.
const SHOWN_METHOD: &str = ".method ";

/// The name of the member that an assignment to a property shows, and whether it is enumerable.
pub fn shown(property: &str) -> Option<(&str, bool)> {
    let field = property.strip_prefix(SHOWN).map(|it| (it, true));
    field.or_else(|| Some((property.strip_prefix(SHOWN_METHOD)?, false)))
}

/// What a static member is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Member {
    Field,
    Method {
        /// Whether its code uses `this`.
        uses_this: bool,
        is_getter: bool,
    },
}

#[derive(Debug, Default)]
struct ClassInfo {
    /// The members, with the `#` of private names.
    members: FxHashMap<String, Member>,
    parent: Option<Variable>,
    /// How many parameters its functions have, if they can be [wrapped](named_callbacks).
    functions: FxHashMap<String, usize>,
    /// The fields that the program assigns.
    assigned: FxHashSet<String>,
    /// The fields that other modules read.
    shared: FxHashSet<String>,
    /// The fields that the class only gets when code assigns them, as TypeScript leaves out
    /// declarations without a value for older targets. They are `undefined` until then.
    late: Vec<String>,
    /// The fields that hold functions without a name, as [assigning](Initial) one gives it none.
    unnamed: FxHashSet<String>,
    /// Whether it has a static block.
    has_block: bool,
    /// Whether it was a `var`, which is `undefined` for code that runs before it.
    is_variable: bool,
    /// Whether the program uses it for more than its members and instances.
    is_value: bool,
}

/// A statement `C.name = value;` right after the class or a block `static { this.name = value; }`
/// in it, which is what TypeScript makes of a static field for older targets.
struct Initial<'e, 'a> {
    statement: NodeId,
    name: &'a str,
    value: &'e Expression<'a>,
}

impl<'e, 'a> Initial<'e, 'a> {
    /// `in_block` is whether the statement is in the class, where `this` is the class too.
    fn of(
        it: &'e Statement<'a>,
        class: SymbolId,
        in_block: bool,
        scoping: &Scoping,
    ) -> Option<Self> {
        let Statement::ExpressionStatement(it) = it else {
            return None;
        };
        let Expression::AssignmentExpression(assignment) = &it.expression else {
            return None;
        };
        let AssignmentTarget::StaticMemberExpression(target) = &assignment.left else {
            return None;
        };
        let is_class = match &target.object {
            Expression::Identifier(id) => {
                let reference = scoping.get_reference(id.reference_id.get()?);
                reference.symbol_id() == Some(class)
            }
            Expression::ThisExpression(_) => in_block,
            _ => false,
        };
        let name = target.property.name.as_str();
        // Classes have those from the start, and they can't be assigned.
        let is_special = matches!(name, "name" | "length" | "prototype");
        (assignment.operator == AssignmentOperator::Assign && is_class && !is_special).then_some(
            Self {
                statement: it.node_id.get(),
                name,
                value: &assignment.right,
            },
        )
    }
}

impl ClassInfo {
    /// Whether nothing can tell members from variables by using the class as a value. `changed` are
    /// the names of the properties that the program changes on values that could be the class.
    fn can_show(&self, changed: &FxHashSet<String>) -> bool {
        // Reading a member too early has to throw.
        let is_there = !self.is_variable || self.members.is_empty();
        is_there
            && self.members.iter().all(|(name, member)| {
                let is_same = match member {
                    Member::Field => !self.assigned.contains(name),
                    Member::Method {
                        uses_this,
                        is_getter,
                    } => !uses_this && !is_getter,
                };
                is_same && !changed.contains(name) || name.starts_with('#')
            })
    }

    /// Adds the field that a statement after the class gives its first value, unless it has a
    /// member of that name.
    fn add_initial(&mut self, it: &Initial<'_, '_>) -> bool {
        let name = it.name.to_owned();
        if self.members.contains_key(&name) {
            return false;
        }
        self.members.insert(name.clone(), Member::Field);
        if it.value.is_anonymous_function_definition() {
            self.unnamed.insert(name.clone());
        }
        let parameters = named_callbacks::of_expression(it.value);
        self.functions.extend(parameters.map(|it| (name, it)));
        true
    }

    /// Whether other modules get the value of a field from a function.
    fn has_reader(&self, name: &str) -> bool {
        let is_field = self.members.get(name) == Some(&Member::Field);
        is_field && (self.assigned.contains(name) || !self.functions.contains_key(name))
    }
}

/// The classes whose static members can be moved.
#[derive(Debug, Default)]
pub struct Statics {
    classes: FxHashMap<Variable, ClassInfo>,
    /// The modules that have such classes or use members of them.
    modules: FxHashSet<usize>,
    /// The statements of each module that are the [first values](Initial) of fields.
    initial: FxHashMap<(usize, NodeId), (Variable, String)>,
    own_methods: OwnMethods,
}

/// The variable of a class that code refers to by a name or `this`.
fn class_of(
    object: &Expression<'_>,
    this: Option<Variable>,
    resolve: impl Fn(&IdentifierReference<'_>) -> Option<Variable>,
) -> Option<Variable> {
    match object {
        Expression::Identifier(id) => resolve(id),
        Expression::ThisExpression(_) => this,
        _ => None,
    }
}

/// The variable of the module at `place`, or one that it imports from, that a name stands for.
pub fn resolve(
    module: &Module<'_>,
    links: &Links,
    place: usize,
    id: &IdentifierReference<'_>,
) -> Option<Variable> {
    let reference = module.scoping.get_reference(id.reference_id.get()?);
    let symbol = reference.symbol_id()?;
    Some(match links.imports.get(&symbol) {
        Some(variable) => *variable,
        None => (place, symbol),
    })
}

/// The name of a static member, unless it is computed.
fn member_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::PrivateIdentifier(id) => Some(format!("#{}", id.name)),
        _ => None,
    }
}

/// The class and name of an expression like `C.name` or `C.#name`.
fn member<'e, 'a>(it: &'e Expression<'a>) -> Option<(&'e Expression<'a>, String)> {
    match it {
        Expression::StaticMemberExpression(it) if !it.optional => {
            Some((&it.object, it.property.name.to_string()))
        }
        Expression::PrivateFieldExpression(it) if !it.optional => {
            Some((&it.object, format!("#{}", it.field.name)))
        }
        _ => None,
    }
}

/// The class that a statement at the top of a module declares.
fn declared<'e, 'a>(it: &'e Statement<'a>) -> Option<&'e Class<'a>> {
    match it {
        Statement::ClassDeclaration(it) => Some(it),
        Statement::ExportDeclaration(it) => match &it.declaration {
            Declaration::ClassDeclaration(it) => Some(it),
            _ => None,
        },
        Statement::ExportDefaultDeclaration(it) => match &it.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(it) => Some(it),
            _ => None,
        },
        _ => None,
    }
}

impl Statics {
    /// Finds the classes in `graph` whose static members can be moved.
    pub fn find(graph: &Graph<'_>, links: &[Links]) -> Self {
        let mut classes = FxHashMap::default();
        let mut escaped = FxHashSet::default();
        let mut values = FxHashSet::default();
        let mut initial = FxHashMap::default();
        for (place, module) in graph.0.iter().enumerate() {
            if module.is_library {
                continue;
            }
            for (index, statement) in module.program.body.iter().enumerate() {
                let Some(class) = declared(statement) else {
                    continue;
                };
                let id = class.id.as_ref().and_then(|id| id.symbol_id.get());
                let Some(symbol) = id else { continue };
                let resolved =
                    |id: &IdentifierReference<'_>| resolve(module, &links[place], place, id);
                let mut class_info = info(class, resolved);
                if class_info.is_none()
                    && let Some(heritage) = &class.heritage
                    && let Expression::Identifier(parent) = &heritage.expression
                {
                    // It keeps its members, so it has to inherit those of its parent.
                    escaped.extend(resolved(parent));
                }
                if let Some(info) = &mut class_info {
                    info.is_variable = had_no_dead_zone(class);
                    let initial_of =
                        |it, in_block| Initial::of(it, symbol, in_block, &module.scoping);
                    let blocks = class.body.body.iter().filter_map(|it| match it {
                        ClassElement::StaticBlock(it) => match it.body.as_slice() {
                            [statement] => initial_of(statement, true),
                            _ => None,
                        },
                        _ => None,
                    });
                    let after = module.program.body[index + 1..].iter();
                    let after = after.map_while(|it| initial_of(it, false));
                    for it in blocks.chain(after) {
                        // Another value for the same field is an assignment like any other.
                        if info.add_initial(&it) {
                            let member = ((place, symbol), it.name.to_owned());
                            initial.insert((place, it.statement), member);
                        }
                    }
                }
                let is_opaque = links[place].opaque.contains(&symbol)
                    || module.scoping.symbol_is_mutated(symbol)
                    || !class.decorators.is_empty();
                if class_info.is_none() || is_opaque {
                    escaped.insert((place, symbol));
                }
                classes.insert((place, symbol), class_info.unwrap_or_default());
            }
        }
        for (class, name) in initial.values() {
            // Assigning a name that only has a getter throws.
            let parent = classes.get(class).and_then(|info| info.parent);
            let inherited = parent.and_then(|parent| owner(&classes, parent, name));
            if let Some((
                _,
                Member::Method {
                    is_getter: true, ..
                },
            )) = inherited
            {
                escaped.insert(*class);
            }
        }
        add_late(graph, links, &mut classes, &initial);
        let mut modules = FxHashSet::default();
        let mut assigned = Vec::new();
        let mut shared = Vec::new();
        let mut changed = FxHashSet::default();
        let mut has_constructors = false;
        let mut has_descriptors = false;
        let own_methods = OwnMethods::of(graph);
        for (place, module) in graph.0.iter().enumerate() {
            let mut finder = Finder::new(graph, links, place, &classes, &initial, &own_methods);
            finder.visit_program(module.program);
            escaped.extend(finder.escaped);
            values.extend(finder.values);
            changed.extend(finder.changed);
            has_descriptors |= finder.mentions_descriptors;
            has_constructors |= finder.mentions_constructor && !module.is_library;
            if finder.has_uses {
                modules.insert(place);
            }
            assigned.append(&mut finder.assigned);
            shared.append(&mut finder.shared);
        }
        for (class, name) in assigned {
            if let Some(info) = classes.get_mut(&class) {
                info.assigned.insert(name);
            }
        }
        for (class, name) in shared {
            if let Some(info) = classes.get_mut(&class) {
                info.shared.insert(name);
            }
        }
        // Classes show the members of those they extend.
        let mut shown = FxHashSet::default();
        for class in classes.keys() {
            if has_constructors || values.contains(class) {
                let line = std::iter::successors(Some(*class), |it| classes.get(it)?.parent);
                shown.extend(line.take(classes.len()));
            }
        }
        for class in shown {
            if let Some(info) = classes.get_mut(&class) {
                info.is_value = true;
                if has_descriptors && !info.members.is_empty() || !info.can_show(&changed) {
                    escaped.insert(class);
                }
            }
        }
        // Those that keep their members are looked at from the ones that they extend, and by code
        // that has them.
        loop {
            let count = escaped.len();
            for (class, info) in &classes {
                if let Some(parent) = info.parent
                    && (escaped.contains(class) || escaped.contains(&parent))
                {
                    escaped.extend([*class, parent]);
                }
            }
            if escaped.len() == count {
                break;
            }
        }
        classes.retain(|class, _| !escaped.contains(class));
        modules.extend(
            classes
                .iter()
                .filter(|(_, info)| !info.members.is_empty() || info.has_block)
                .map(|((place, _), _)| *place),
        );
        Self {
            classes,
            modules,
            initial,
            own_methods,
        }
    }

    /// The modules that [`Statics::moved`] changes.
    pub fn modules(&self) -> impl Iterator<Item = usize> {
        self.modules.iter().copied()
    }

    /// The program of the module at `place` with static members outside their classes, and the
    /// modules that it imports them from by new specifiers.
    pub fn moved<'a>(
        &self,
        allocator: &'a Allocator,
        graph: &Graph<'_>,
        links: &[Links],
        place: usize,
    ) -> (&'a mut Program<'a>, Vec<(String, usize)>) {
        let module = &graph.0[place];
        let program = allocator.alloc(module.program.clone_in_with_semantic_ids(allocator));
        let mut mover = Mover {
            ast: AstBuilder::from_program(allocator, program),
            statics: self,
            graph,
            links: &links[place],
            place,
            this: None,
            within: None,
            imported: Vec::new(),
        };
        mover.visit_program(program);
        let mut requests = Vec::new();
        let mut imports = Vec::new();
        for ((from, name), local) in std::mem::take(&mut mover.imported) {
            let specifier = specifier(from);
            imports.push(import(
                &mover.ast,
                &specifier,
                &hidden_export(&name),
                &local,
            ));
            if !requests.contains(&(specifier.clone(), from)) {
                requests.push((specifier, from));
            }
        }
        let body = program.body.take_in(&mover.ast);
        let body = imports.into_iter().chain(body);
        program.body = ArenaVec::from_iter_in(body, &mover.ast.allocator());
        (program, requests)
    }

    /// The names of the functions for the members of a module's classes, each with the name it is
    /// exported by.
    pub fn exports(&self, graph: &Graph<'_>, place: usize) -> Vec<(String, String)> {
        let classes = self.classes.iter().filter(|((of, _), _)| *of == place);
        let names = classes.flat_map(|(class, info)| {
            let functions = info.members.keys().filter(|name| !info.has_reader(name));
            let functions = functions.map(|name| variable(graph, *class, info, name));
            let shared = info.shared.iter().filter(|name| info.has_reader(name));
            functions.chain(shared.map(|name| reader(&variable(graph, *class, info, name))))
        });
        let mut names: Vec<String> = names.collect();
        names.sort_unstable();
        let exports = names.into_iter();
        exports.map(|it| (hidden_export(&it), it)).collect()
    }

    /// The class that `class` has a member from, itself or one it extends.
    fn owner(&self, class: Variable, name: &str) -> Option<(Variable, Member)> {
        owner(&self.classes, class, name)
    }
}

/// How many parameters the function that a name stands for has.
fn named_function(
    graph: &Graph<'_>,
    links: &Links,
    place: usize,
    id: &IdentifierReference<'_>,
) -> Option<usize> {
    let (home, symbol) = resolve(&graph.0[place], links, place, id)?;
    named_callbacks::parameters(&graph.0[home], symbol, (home == place).then_some(id))
}

/// How many arguments a function of the language uses that a call gives to a method of arrays by
/// name, such as `Boolean` in `list.filter(Boolean)`.
fn global_function(
    module: &Module<'_>,
    own_methods: &OwnMethods,
    call: &CallExpression<'_>,
    id: &IdentifierReference<'_>,
) -> Option<usize> {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    // The program's own methods can do anything with it.
    if module.is_library || own_methods.all.contains(member.property.name.as_str()) {
        return None;
    }
    let is_known = matches!(
        id.name.as_str(),
        "BigInt" | "Boolean" | "Number" | "String" | "parseFloat"
    );
    let reference = module.scoping.get_reference(id.reference_id.get()?);
    (is_known && reference.symbol_id().is_none()).then_some(1)
}

/// How many arguments the function passes on that is made for a parameter that a call gives to a
/// method of arrays by name. That method passes `most` of them besides the array.
fn relayed_parameter(
    module: &Module<'_>,
    own_methods: &OwnMethods,
    call: &CallExpression<'_>,
    id: &IdentifierReference<'_>,
    most: usize,
) -> Option<usize> {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    let name = member.property.name.as_str();
    // `sort` can be given `undefined`, and the program's own methods can do anything with `id`.
    if name == "sort" || own_methods.all.contains(name) || is_iterator(&member.object) {
        return None;
    }
    let symbol = module
        .scoping
        .get_reference(id.reference_id.get()?)
        .symbol_id()?;
    // Other code is too likely to have a value of any type there.
    let is_known = module.is_typescript && named_callbacks::is_parameter(module, symbol);
    is_known.then_some(most + 1)
}

/// Whether an expression looks like a call for an iterator, whose methods pass no array.
fn is_iterator(it: &Expression<'_>) -> bool {
    matches!(it, Expression::CallExpression(call)
        if matches!(&call.callee, Expression::StaticMemberExpression(it)
            if matches!(it.property.name.as_str(), "keys" | "values" | "entries" | "from")
                && !is_named(&it.object, "Array")))
}

fn is_named(it: &Expression<'_>, name: &str) -> bool {
    matches!(it, Expression::Identifier(id) if id.name == name)
}

/// The methods of the program with names that methods of arrays also have.
#[derive(Debug, Default)]
struct OwnMethods {
    /// See [`own_methods`].
    all: FxHashSet<String>,
    /// See [`named_callbacks::telling_methods`].
    telling: FxHashSet<String>,
}

impl OwnMethods {
    fn of(graph: &Graph<'_>) -> Self {
        let modules = graph.0.iter().filter(|it| !it.is_library);
        Self {
            all: own_methods(graph),
            telling: named_callbacks::telling_methods(modules),
        }
    }

    /// Whether what a call gives to a method of arrays by name could be told from another function
    /// that calls it.
    fn can_tell(&self, call: &CallExpression<'_>) -> bool {
        matches!(&call.callee, Expression::StaticMemberExpression(it)
            if self.telling.contains(it.property.name.as_str()))
    }
}

/// The names of methods of arrays that classes and objects of the program also have. Those of Node
/// don't mind another argument.
fn own_methods(graph: &Graph<'_>) -> FxHashSet<String> {
    let modules = graph.0.iter().filter(|it| !it.is_library);
    let kinds = modules.flat_map(|it| it.nodes.iter());
    let names = kinds.filter_map(|it| -> Option<String> {
        match it.kind() {
            AstKind::MethodDefinition(it) => it.key.static_name()?.into_cow_str().map(String::from),
            AstKind::PropertyDefinition(it) => {
                it.key.static_name()?.into_cow_str().map(String::from)
            }
            AstKind::ObjectProperty(it) => it.key.static_name()?.into_cow_str().map(String::from),
            AstKind::AssignmentExpression(it) => match &it.left {
                AssignmentTarget::StaticMemberExpression(it) => Some(it.property.name.to_string()),
                _ => None,
            },
            _ => None,
        }
    });
    names
        .filter(|name| ListMethod::named(name).is_some())
        .collect()
}

/// The variable for a member, in the module of its class.
fn variable(graph: &Graph<'_>, (place, symbol): Variable, info: &ClassInfo, name: &str) -> String {
    // A function gets what comes after the last dot as its name.
    let end = if info.unnamed.contains(name) { "." } else { "" };
    let class = graph.0[place].scoping.symbol_name(symbol);
    format!("{class}.{name}{end}")
}

/// The function that reads a field for other modules.
fn reader(variable: &str) -> String {
    format!("{variable}.value")
}

/// Gives classes the fields that [only assignments](ClassInfo::late) make, unless the program could
/// see one before that, by its name in a class that extends it.
fn add_late(
    graph: &Graph<'_>,
    links: &[Links],
    classes: &mut FxHashMap<Variable, ClassInfo>,
    initial: &FxHashMap<(usize, NodeId), (Variable, String)>,
) {
    let own_methods = OwnMethods::default();
    let mut missing = FxHashSet::default();
    let mut foreign = FxHashSet::default();
    for (place, module) in graph.0.iter().enumerate() {
        if !module.is_library {
            let mut finder = Finder::new(graph, links, place, classes, initial, &own_methods);
            finder.visit_program(module.program);
            let found = finder.missing.into_iter();
            // Another module can't assign the variable that a field becomes.
            let (own, other): (Vec<_>, Vec<_>) = found.partition(|(class, _)| class.0 == place);
            missing.extend(own);
            foreign.extend(other);
        }
    }
    let mut late: Vec<(Variable, String)> = missing
        .iter()
        .filter(|it| !foreign.contains(it))
        .filter(|(class, name)| {
            let mut line =
                std::iter::successors(classes[class].parent, |it| classes.get(it)?.parent)
                    .take(classes.len());
            let is_own = matches!(
                &**name,
                "name"
                    | "length"
                    | "prototype"
                    | "arguments"
                    | "caller"
                    | "call"
                    | "apply"
                    | "bind"
            );
            !is_own && !is_inherited(name) && !line.any(|it| missing.contains(&(it, name.clone())))
        })
        .cloned()
        .collect();
    late.sort_unstable();
    for (class, name) in late {
        if let Some(info) = classes.get_mut(&class) {
            info.members.insert(name.clone(), Member::Field);
            info.late.push(name);
        }
    }
}

fn owner(
    classes: &FxHashMap<Variable, ClassInfo>,
    class: Variable,
    name: &str,
) -> Option<(Variable, Member)> {
    let line = std::iter::successors(Some(class), |class| classes.get(class)?.parent);
    // Import cycles can't make a class extend itself, but limit this anyway.
    let mut line = line.take(classes.len());
    line.find_map(|class| Some((class, *classes.get(&class)?.members.get(name)?)))
}

/// The static members of a class, unless it has some that can't be moved.
fn info(
    class: &Class<'_>,
    resolve: impl Fn(&IdentifierReference<'_>) -> Option<Variable>,
) -> Option<ClassInfo> {
    let mut info = ClassInfo::default();
    if let Some(heritage) = &class.heritage {
        // The statics of others are looked up at run time.
        let Expression::Identifier(parent) = &heritage.expression else {
            return None;
        };
        info.parent = Some(resolve(parent)?);
    }
    for element in &class.body.body {
        let (name, member, parameters) = match element {
            ClassElement::MethodDefinition(it) if it.r#static => {
                if it.kind.is_set() || !it.decorators.is_empty() {
                    return None;
                }
                let mut uses = UsesThis(false);
                walk::walk_function(&mut uses, &it.value, ScopeFlags::Function);
                let member = Member::Method {
                    uses_this: uses.0,
                    is_getter: it.kind.is_get(),
                };
                let parameters = named_callbacks::of_function(&it.value);
                (member_name(&it.key)?, member, parameters)
            }
            ClassElement::PropertyDefinition(it) if it.r#static => {
                if !it.decorators.is_empty() {
                    return None;
                }
                let value = it.value.as_ref();
                let parameters = value.and_then(named_callbacks::of_expression);
                (member_name(&it.key)?, Member::Field, parameters)
            }
            ClassElement::AccessorProperty(it) if it.r#static => return None,
            ClassElement::StaticBlock(it) if has_var(it) => return None,
            ClassElement::StaticBlock(_) => {
                info.has_block = true;
                continue;
            }
            _ => continue,
        };
        info.functions
            .extend(parameters.map(|it| (name.clone(), it)));
        if info.members.insert(name, member).is_some() {
            return None;
        }
    }
    Some(info)
}

/// Whether a static block declares a variable that would be one of the whole module without it.
fn has_var(it: &StaticBlock<'_>) -> bool {
    struct Finder(bool);

    impl<'a> Visit<'a> for Finder {
        fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
            self.0 |= it.kind.is_var();
            walk::walk_variable_declaration(self, it);
        }

        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    }

    let mut finder = Finder(false);
    walk::walk_static_block(&mut finder, it);
    finder.0
}

/// Finds out whether a function uses its `this`.
struct UsesThis(bool);

impl<'a> Visit<'a> for UsesThis {
    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.0 = true;
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_class(&mut self, it: &Class<'a>) {
        walk::walk_class(self, it);
    }
}

/// Finds the classes that are used in other ways.
struct Finder<'f, 'a> {
    graph: &'f Graph<'a>,
    /// The fields that this assigns.
    assigned: Vec<(Variable, String)>,
    /// The fields of other modules' classes that this reads.
    shared: Vec<(Variable, String)>,
    module: &'f Module<'a>,
    links: &'f Links,
    place: usize,
    classes: &'f FxHashMap<Variable, ClassInfo>,
    initial: &'f FxHashMap<(usize, NodeId), (Variable, String)>,
    own_methods: &'f OwnMethods,
    /// The class that `this` is.
    this: Option<Variable>,
    /// The class that has the static member that this goes through.
    within: Option<Variable>,
    /// The class whose constructor this is in.
    constructs: Option<Variable>,
    escaped: FxHashSet<Variable>,
    /// Those that are used as values.
    values: FxHashSet<Variable>,
    /// The names of the properties that the program changes on values that it doesn't know.
    changed: FxHashSet<String>,
    /// The members that this assigns without the class having them.
    missing: Vec<(Variable, String)>,
    /// Whether this uses members.
    has_uses: bool,
    /// Whether the module could get a class from its instances.
    mentions_constructor: bool,
    /// Whether it could look at how properties are defined, which is another way for shown members.
    mentions_descriptors: bool,
}

impl<'f, 'a> Finder<'f, 'a> {
    fn new(
        graph: &'f Graph<'a>,
        links: &'f [Links],
        place: usize,
        classes: &'f FxHashMap<Variable, ClassInfo>,
        initial: &'f FxHashMap<(usize, NodeId), (Variable, String)>,
        own_methods: &'f OwnMethods,
    ) -> Self {
        Self {
            graph,
            assigned: Vec::new(),
            shared: Vec::new(),
            module: &graph.0[place],
            links: &links[place],
            place,
            classes,
            initial,
            own_methods,
            this: None,
            within: None,
            constructs: None,
            escaped: FxHashSet::default(),
            values: FxHashSet::default(),
            changed: FxHashSet::default(),
            missing: Vec::new(),
            has_uses: false,
            mentions_constructor: false,
            mentions_descriptors: false,
        }
    }
}

impl Finder<'_, '_> {
    /// Whether the program does nothing with what a node evaluates to that needs the static
    /// members of a class.
    fn only_compares(&self, node: NodeId) -> bool {
        let mut classes = self.classes.values();
        let reads = Reads {
            nodes: &self.module.nodes,
            scoping: &self.module.scoping,
            can_read_members: false,
            can_read_name: !classes.any(|it| it.members.contains_key("name")),
            can_be_key: false,
        };
        reads.only_reads(node)
    }

    fn class_of(&self, object: &Expression<'_>) -> Option<Variable> {
        let resolve = |id: &IdentifierReference<'_>| self.resolve(id);
        class_of(object, self.this, resolve)
    }

    fn resolve(&self, id: &IdentifierReference<'_>) -> Option<Variable> {
        let variable = resolve(self.module, self.links, self.place, id)?;
        self.classes.contains_key(&variable).then_some(variable)
    }

    /// Notes that the program looks for a private member in a value that it doesn't know, which
    /// could be the class.
    fn look_for(&mut self, node: NodeId, name: &str) {
        let name = format!("#{name}");
        let mut around = self.module.nodes.ancestor_kinds(node);
        let owner = around.find_map(|it| {
            let AstKind::Class(it) = it else {
                return None;
            };
            let class = (self.place, it.id.as_ref()?.symbol_id.get()?);
            let info = self.classes.get(&class)?;
            info.members.contains_key(&name).then_some(class)
        });
        self.escaped.extend(owner);
    }

    /// Notes a use of a member of a class.
    fn use_member(&mut self, class: Variable, name: &str, is_called: bool, is_assigned: bool) {
        self.has_uses = true;
        let Some((owner, member)) = owner(self.classes, class, name) else {
            // It is one that classes inherit, or that something gives them.
            if name.starts_with('#') {
                self.escaped.insert(class);
            } else {
                self.values.insert(class);
                if is_assigned {
                    self.missing.push((class, name.to_owned()));
                }
            }
            return;
        };
        let can_move = match member {
            Member::Method {
                uses_this,
                is_getter,
            } => !is_assigned && (!uses_this || (is_called || is_getter) && owner == class),
            // Another module can't assign it, and another class would get its own.
            Member::Field => !is_assigned || owner == class && owner.0 == self.place,
        };
        if !can_move {
            self.escaped.extend([class, owner]);
        } else if is_assigned {
            self.assigned.push((owner, name.to_owned()));
        } else if member == Member::Field && owner.0 != self.place {
            self.shared.push((owner, name.to_owned()));
        }
    }

    /// Goes through a member that is read, called or assigned, if it is one of a class.
    fn visit_member(&mut self, it: &Expression<'_>, is_called: bool) -> bool {
        let Some((object, name)) = member(it) else {
            return false;
        };
        let Some(class) = self.class_of(object) else {
            return false;
        };
        self.use_member(class, &name, is_called, false);
        true
    }

    /// Notes that the program changes a property of an object other than `this`, which is an
    /// instance here.
    fn note_changed(&mut self, it: &StaticMemberExpression<'_>) {
        if !matches!(it.object, Expression::ThisExpression(_)) {
            self.changed.insert(it.property.name.to_string());
        }
    }

    fn visit_target(&mut self, object: &Expression<'_>, name: &str) -> bool {
        let Some(class) = self.class_of(object) else {
            return false;
        };
        self.use_member(class, name, false, true);
        true
    }
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        if !self.visit_member(it, false) {
            walk::walk_expression(self, it);
        }
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        // Those of static members are found when they are changed.
        self.has_uses |= !self.module.is_library
            && !self.module.tracks_calls
            && !self.own_methods.can_tell(it)
            && named_callbacks::argument(it).is_some_and(|(function, most)| {
                matches!(function, Expression::Identifier(id)
                    if named_function(self.graph, self.links, self.place, id)
                        .is_some_and(|count| count <= most)
                        || relayed_parameter(self.module, self.own_methods, it, id, most).is_some()
                        || global_function(self.module, self.own_methods, it, id).is_some())
            });
        if it.optional || !self.visit_member(&it.callee, true) {
            walk::walk_call_expression(self, it);
            return;
        }
        for argument in &it.arguments {
            self.visit_argument(argument);
        }
    }

    /// Reading a class for nothing shows nothing of it.
    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        if self.initial.contains_key(&(self.place, it.node_id.get()))
            && let Expression::AssignmentExpression(it) = &it.expression
        {
            self.visit_expression(&it.right);
            return;
        }
        if self.class_of(&it.expression).is_none() {
            walk::walk_expression_statement(self, it);
        }
    }

    fn visit_sequence_expression(&mut self, it: &SequenceExpression<'a>) {
        let last = it.expressions.len().saturating_sub(1);
        for (index, expression) in it.expressions.iter().enumerate() {
            if index == last || self.class_of(expression).is_none() {
                self.visit_expression(expression);
            }
        }
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        if self.class_of(&it.callee).is_none() {
            walk::walk_new_expression(self, it);
            return;
        }
        for argument in &it.arguments {
            self.visit_argument(argument);
        }
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        self.visit_expression(&it.left);
        if it.operator != BinaryOperator::Instanceof || self.class_of(&it.right).is_none() {
            self.visit_expression(&it.right);
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        let is_member = match it {
            SimpleAssignmentTarget::StaticMemberExpression(it) => {
                self.visit_target(&it.object, &it.property.name)
            }
            SimpleAssignmentTarget::PrivateFieldExpression(it) => {
                self.visit_target(&it.object, &format!("#{}", it.field.name))
            }
            _ => false,
        };
        if !is_member {
            if let SimpleAssignmentTarget::StaticMemberExpression(it) = it {
                self.note_changed(it);
            }
            walk::walk_simple_assignment_target(self, it);
        }
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::Delete
            && let Expression::StaticMemberExpression(member) = &it.argument
        {
            self.escaped.extend(self.class_of(&member.object));
            self.note_changed(member);
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.values.extend(self.resolve(it));
    }

    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.values.extend(self.this);
    }

    fn visit_super(&mut self, _: &Super) {
        self.escaped.extend(self.this);
    }

    /// Those of a class by its name or `this` aren't visited.
    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        self.look_for(it.node_id.get(), &it.field.name);
        walk::walk_private_field_expression(self, it);
    }

    fn visit_private_in_expression(&mut self, it: &PrivateInExpression<'a>) {
        self.look_for(it.node_id.get(), &it.left.name);
        walk::walk_private_in_expression(self, it);
    }

    /// What this exports is known from the links between modules.
    fn visit_export_specifier(&mut self, _: &ExportSpecifier<'a>) {}

    fn visit_property_key(&mut self, it: &PropertyKey<'a>) {
        self.mentions_constructor |= it.is_specific_id("constructor");
        walk::walk_property_key(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        self.mentions_constructor |=
            it.property.name == "constructor" && !self.only_compares(it.node_id.get());
        self.mentions_descriptors |= it.property.name.starts_with("getOwnPropertyDescriptor");
        walk::walk_static_member_expression(self, it);
    }

    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        self.mentions_constructor |=
            it.value.as_str() == Some("constructor") && !self.only_compares(it.node_id.get());
    }

    /// It is the class or one that extends it.
    fn visit_new_target(&mut self, it: &NewTarget) {
        if !self.only_compares(it.node_id.get()) {
            self.values.extend(self.constructs);
        }
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let outer = (self.this.take(), self.constructs.take());
        walk::walk_function(self, it, flags);
        (self.this, self.constructs) = outer;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        walk::walk_arrow_function_expression(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let symbol = it.id.as_ref().and_then(|id| id.symbol_id.get());
        let own = symbol.map(|symbol| (self.place, symbol));
        let own = own.filter(|class| self.classes.contains_key(class));
        // The names of its private members could be the same.
        self.escaped.extend(self.within);
        for decorator in &it.decorators {
            self.visit_decorator(decorator);
        }
        if let Some(heritage) = &it.heritage
            && (own.is_none() || self.class_of(&heritage.expression).is_none())
        {
            self.visit_expression(&heritage.expression);
        }
        for element in &it.body.body {
            let outer = (self.this, self.within, self.constructs.take());
            match element {
                ClassElement::MethodDefinition(it) => {
                    if it.kind.is_constructor() {
                        self.constructs = own;
                    } else {
                        self.visit_property_key(&it.key);
                    }
                    self.this = own.filter(|_| it.r#static);
                    self.within = self.this;
                    walk::walk_function(self, &it.value, ScopeFlags::Function);
                }
                ClassElement::PropertyDefinition(it) => {
                    self.visit_property_key(&it.key);
                    self.this = own.filter(|_| it.r#static);
                    self.within = self.this;
                    if let Some(value) = &it.value {
                        self.visit_expression(value);
                    }
                }
                ClassElement::StaticBlock(it) => {
                    self.this = own;
                    self.within = own;
                    self.visit_static_block(it);
                }
                element => {
                    self.this = None;
                    walk::walk_class_element(self, element);
                }
            }
            (self.this, self.within, self.constructs) = outer;
        }
    }
}

/// Moves the static members of a module's classes, and changes what uses them.
struct Mover<'m, 'a> {
    ast: AstBuilder<'a>,
    statics: &'m Statics,
    graph: &'m Graph<'m>,
    links: &'m Links,
    place: usize,
    this: Option<Variable>,
    /// The class that has the static member that this goes through.
    within: Option<Variable>,
    /// The members of classes of other modules, by module and variable, with the names that
    /// variables here have for them.
    imported: Vec<((usize, String), String)>,
}

impl<'a> Mover<'_, 'a> {
    fn name(&self, name: &str) -> Ident<'a> {
        Ident::from_str_in(name, &self.ast)
    }

    fn resolve(&self, id: &IdentifierReference<'_>) -> Option<Variable> {
        let module = &self.graph.0[self.place];
        let variable = resolve(module, self.links, self.place, id)?;
        self.statics
            .classes
            .contains_key(&variable)
            .then_some(variable)
    }

    /// Whether reading `object.name` calls a function.
    fn is_getter(&self, object: &Expression<'_>, name: &str) -> bool {
        let class = class_of(object, self.this, |id| self.resolve(id));
        match class.and_then(|class| self.statics.owner(class, name)) {
            Some((_, Member::Method { is_getter, .. })) => is_getter,
            Some((owner, Member::Field)) => {
                owner.0 != self.place && self.statics.classes[&owner].has_reader(name)
            }
            None => false,
        }
    }

    /// How many parameters the function has that a call gives to a method of arrays by name.
    fn named_callback(&self, call: &CallExpression<'_>) -> Option<usize> {
        if self.graph.0[self.place].tracks_calls {
            return None;
        }
        if self.statics.own_methods.can_tell(call) {
            return None;
        }
        let (function, most) = named_callbacks::argument(call)?;
        if let Expression::Identifier(id) = function {
            let module = &self.graph.0[self.place];
            let own_methods = &self.statics.own_methods;
            let count = relayed_parameter(module, own_methods, call, id, most);
            let count = count.or_else(|| global_function(module, own_methods, call, id));
            if count.is_some() {
                return count;
            }
        }
        let count = match (function, member(function)) {
            (Expression::Identifier(id), _) => {
                named_function(self.graph, self.links, self.place, id)
            }
            (_, Some((object, name))) => {
                let class = class_of(object, self.this, |id| self.resolve(id))?;
                let (owner, member) = self.statics.owner(class, &name)?;
                let info = &self.statics.classes[&owner];
                let is_getter = matches!(
                    member,
                    Member::Method {
                        is_getter: true,
                        ..
                    }
                );
                let count = info.functions.get(&name).copied();
                // A function that another module's field holds is called through its reader.
                count.filter(|_| !is_getter && !info.assigned.contains(&name))
            }
            _ => None,
        };
        count.filter(|count| *count <= most)
    }

    /// The variable to use instead of `object.name`.
    fn variable(&mut self, object: &Expression<'_>, name: &str) -> Option<Ident<'a>> {
        let class = class_of(object, self.this, |id| self.resolve(id))?;
        let (owner, _) = self.statics.owner(class, name)?;
        let mut variable = variable(self.graph, owner, &self.statics.classes[&owner], name);
        if owner.0 == self.place {
            return Some(self.name(&variable));
        }
        if self.statics.classes[&owner].has_reader(name) {
            variable = reader(&variable);
        }
        let member = (owner.0, variable);
        if let Some((_, local)) = self.imported.iter().find(|(it, _)| *it == member) {
            return Some(self.name(local));
        }
        // Modules can have classes of the same name.
        let local = format!("{}.{}", owner.0, member.1);
        self.imported.push((member, local.clone()));
        Some(self.name(&local))
    }

    /// Takes the static members out of a class, as the statements that declare them before it and
    /// after it.
    fn take_members(&self, class: &mut Class<'a>) -> [Vec<Statement<'a>>; 2] {
        let [mut before, mut after] = [Vec::new(), Vec::new()];
        // Methods are there before the first field.
        let mut methods = Vec::new();
        let symbol = class.id.as_ref().and_then(|id| id.symbol_id.get());
        let own = symbol.map(|symbol| (self.place, symbol));
        let Some((own, info)) = own.and_then(|own| Some((own, self.statics.classes.get(&own)?)))
        else {
            return [before, after];
        };
        for name in &info.late {
            let variable = variable(self.graph, own, info, name);
            before.push(self.field(info, name, &variable, SPAN, None));
            if info.shared.contains(name) && info.has_reader(name) {
                after.push(self.reader(&variable));
            }
        }
        let mut rest = Vec::new();
        // What comes first and does nothing might as well be first of all: nothing sees that it
        // isn't `undefined` earlier, and methods come after it.
        let mut is_first = true;
        for element in class.body.body.take_in(&self.ast) {
            match element {
                ClassElement::MethodDefinition(mut it) if it.r#static => {
                    let name = member_name(&it.key).unwrap_or_default();
                    let variable = variable(self.graph, own, info, &name);
                    methods.extend(self.shown(own, SHOWN_METHOD, &name, &variable));
                    let name = self.name(&variable);
                    let mut function = it.value.take_in_box(&self.ast);
                    function.r#type = FunctionType::FunctionDeclaration;
                    function.id = Some(BindingIdentifier::new(it.key.span(), name, &self.ast));
                    after.push(Statement::FunctionDeclaration(function));
                }
                ClassElement::PropertyDefinition(mut it) if it.r#static => {
                    let name = member_name(&it.key).unwrap_or_default();
                    let variable = variable(self.graph, own, info, &name);
                    is_first &= it.value.as_ref().is_none_or(|it| self.does_nothing(it));
                    let list = if is_first { &mut before } else { &mut after };
                    let span = it.key.span();
                    list.push(self.field(info, &name, &variable, span, it.value.take()));
                    after.extend(self.shown(own, SHOWN, &name, &variable));
                    if info.shared.contains(&name) && info.has_reader(&name) {
                        after.push(self.reader(&variable));
                    }
                }
                ClassElement::StaticBlock(mut it) => {
                    if let [statement] = it.body.as_mut_slice() {
                        let does_nothing = matches!(&*statement, Statement::ExpressionStatement(it)
                            if matches!(&it.expression, Expression::AssignmentExpression(it)
                                if self.does_nothing(&it.right)));
                        if let Some([field, rest @ ..]) = self.take_initial(statement) {
                            is_first &= does_nothing;
                            let list = if is_first { &mut before } else { &mut after };
                            list.extend(field);
                            after.extend(rest.into_iter().flatten());
                            continue;
                        }
                    }
                    is_first = false;
                    let body = it.body.take_in(&self.ast);
                    after.push(Statement::new_block_statement(it.span, body, &self.ast));
                }
                element => rest.push(element),
            }
        }
        class.body.body = ArenaVec::from_iter_in(rest, &self.ast.allocator());
        methods.append(&mut after);
        [before, methods]
    }

    /// The statement that gives a class used as a value a property for the member in `variable`.
    fn shown(
        &self,
        class: Variable,
        start: &str,
        name: &str,
        variable: &str,
    ) -> Option<Statement<'a>> {
        if !self.statics.classes[&class].is_value || name.starts_with('#') {
            return None;
        }
        let ast = &self.ast;
        let class = self.graph.0[self.place].scoping.symbol_name(class.1);
        let class = Expression::new_identifier(SPAN, self.name(class), ast);
        let property = IdentifierName::new(SPAN, self.name(&format!("{start}{name}")), ast);
        let target =
            AssignmentTarget::new_static_member_expression(SPAN, class, property, false, ast);
        let value = Expression::new_identifier(SPAN, self.name(variable), ast);
        let assignment = Expression::new_assignment_expression(
            SPAN,
            AssignmentOperator::Assign,
            target,
            value,
            ast,
        );
        Some(Statement::new_expression_statement(SPAN, assignment, ast))
    }

    /// The declaration of a field instead of the statement that gives it its first value, that of
    /// its [`reader`] if it has one, and what [shows](Self::shown) it.
    fn take_initial(&self, statement: &mut Statement<'a>) -> Option<[Option<Statement<'a>>; 3]> {
        let Statement::ExpressionStatement(it) = statement else {
            return None;
        };
        let (class, name) = self.statics.initial.get(&(self.place, it.node_id.get()))?;
        let info = self.statics.classes.get(class)?;
        let Expression::AssignmentExpression(assignment) = &mut it.expression else {
            return None;
        };
        let variable = variable(self.graph, *class, info, name);
        let value = assignment.right.take_in(&self.ast);
        let span = assignment.left.span();
        let field = self.field(info, name, &variable, span, Some(value));
        let is_read = info.shared.contains(name) && info.has_reader(name);
        Some([
            Some(field),
            is_read.then(|| self.reader(&variable)),
            self.shown(*class, SHOWN, name, &variable),
        ])
    }

    /// The declaration of the variable for a field.
    fn field(
        &self,
        info: &ClassInfo,
        name: &str,
        variable: &str,
        span: Span,
        value: Option<Expression<'a>>,
    ) -> Statement<'a> {
        let kind = if value.is_none() || info.assigned.contains(name) {
            VariableDeclarationKind::Let
        } else {
            VariableDeclarationKind::Const
        };
        self.declaration(kind, span, self.name(variable), value)
    }

    /// Whether evaluating an expression runs no code and depends on nothing.
    fn does_nothing(&self, it: &Expression<'a>) -> bool {
        match it {
            it if it.is_literal() => !matches!(it, Expression::RegExpLiteral(_)),
            Expression::UnaryExpression(it) => {
                matches!(
                    it.operator,
                    UnaryOperator::UnaryNegation | UnaryOperator::Void
                ) && matches!(it.argument, Expression::NumericLiteral(_))
            }
            Expression::ArrayExpression(it) => it.elements.iter().all(|it| {
                it.as_expression()
                    .is_some_and(|element| self.does_nothing(element))
            }),
            Expression::ObjectExpression(it) => it.properties.iter().all(|it| {
                matches!(it, ObjectPropertyKind::ObjectProperty(it)
                    if self.does_nothing(&it.value))
            }),
            Expression::NewExpression(it) => {
                matches!(&it.callee, Expression::Identifier(id)
                    if matches!(id.name.as_str(), "Map" | "Set" | "WeakMap")
                        && resolve(&self.graph.0[self.place], self.links, self.place, id).is_none())
                    && it.arguments.is_empty()
            }
            _ => false,
        }
    }

    /// The declaration of a field's [`reader`].
    fn reader(&self, variable: &str) -> Statement<'a> {
        let ast = &self.ast;
        let value = Expression::new_identifier(SPAN, self.name(variable), ast);
        let body = FunctionBody::boxed(
            SPAN,
            [],
            [Statement::new_return_statement(SPAN, Some(value), ast)],
            ast,
        );
        let kind = FormalParameterKind::FormalParameter;
        Statement::FunctionDeclaration(Function::boxed(
            SPAN,
            FunctionType::FunctionDeclaration,
            Some(BindingIdentifier::new(
                SPAN,
                self.name(&reader(variable)),
                ast,
            )),
            false,
            false,
            false,
            None,
            None,
            FormalParameters::boxed(SPAN, kind, [], None, ast),
            None,
            Some(body),
            ast,
        ))
    }

    fn declaration(
        &self,
        kind: VariableDeclarationKind,
        span: Span,
        name: Ident<'a>,
        value: Option<Expression<'a>>,
    ) -> Statement<'a> {
        let ast = &self.ast;
        let id = BindingPattern::new_binding_identifier(span, name, ast);
        let declarator = VariableDeclarator::new(span, id, None, value, false, ast);
        Statement::from(Declaration::VariableDeclaration(
            VariableDeclaration::boxed(span, kind, [declarator], false, ast),
        ))
    }
}

/// The same as [`declared`], to change it.
fn declared_mut<'e, 'a>(it: &'e mut Statement<'a>) -> Option<&'e mut Class<'a>> {
    match it {
        Statement::ClassDeclaration(it) => Some(it),
        Statement::ExportDeclaration(it) => match &mut it.declaration {
            Declaration::ClassDeclaration(it) => Some(it),
            _ => None,
        },
        Statement::ExportDefaultDeclaration(it) => match &mut it.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(it) => Some(it),
            _ => None,
        },
        _ => None,
    }
}

/// `import { "export" as local } from "specifier";`
pub fn import<'a>(
    ast: &AstBuilder<'a>,
    specifier: &str,
    export: &str,
    local: &str,
) -> Statement<'a> {
    let name = |name: &str| Ident::from_str_in(name, ast);
    let export = StringLiteral::new(SPAN, name(export).as_str(), None, ast);
    let local = BindingIdentifier::new(SPAN, name(local), ast);
    let kind = ImportOrExportKind::Value;
    let import = ImportDeclarationSpecifier::new_import_specifier(
        SPAN,
        ModuleExportName::StringLiteral(export),
        local,
        kind,
        ast,
    );
    let source = StringLiteral::new(SPAN, name(specifier).as_str(), None, ast);
    let imports = ArenaVec::from_iter_in([import], &ast.allocator());
    Statement::from(ModuleDeclaration::new_import_declaration(
        SPAN,
        Some(imports),
        source,
        None,
        None,
        kind,
        ast,
    ))
}

impl<'a> VisitMut<'a> for Mover<'_, 'a> {
    fn visit_program(&mut self, it: &mut Program<'a>) {
        walk_mut::walk_program(self, it);
        let mut body = Vec::new();
        for mut statement in it.body.take_in(&self.ast) {
            if let Some(found) = self.take_initial(&mut statement) {
                body.extend(found.into_iter().flatten());
                continue;
            }
            let class = declared_mut(&mut statement);
            let members = class.map(|class| self.take_members(class));
            let [before, after] = members.unwrap_or_default();
            body.extend(before);
            body.push(statement);
            body.extend(after);
        }
        it.body = ArenaVec::from_iter_in(body, &self.ast.allocator());
    }

    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if let Some((object, name)) = member(it)
            && let Some(variable) = self.variable(object, &name)
        {
            let is_getter = self.is_getter(object, &name);
            let ast = &self.ast;
            let value = Expression::new_identifier(it.span(), variable, ast);
            *it = if is_getter {
                Expression::new_call_expression(it.span(), value, None, [], false, ast)
            } else {
                value
            };
            return;
        }
        if let (Expression::ThisExpression(this), Some((_, symbol))) = (&*it, self.this) {
            let name = self.graph.0[self.place].scoping.symbol_name(symbol);
            *it = Expression::new_identifier(this.span, self.name(name), &self.ast);
            return;
        }
        let callback = match it {
            Expression::CallExpression(it) => self.named_callback(it),
            _ => None,
        };
        walk_mut::walk_expression(self, it);
        if let Some(parameters) = callback
            && let Expression::CallExpression(it) = it
            && let Some(function) = it.arguments[0].as_expression_mut()
        {
            *function =
                named_callbacks::wrapped(&self.ast, function.take_in(&self.ast), parameters);
        }
    }

    fn visit_private_identifier(&mut self, it: &mut PrivateIdentifier<'a>) {
        if let Some(class) = self.within {
            it.name = self.name(&variable(
                self.graph,
                class,
                &self.statics.classes[&class],
                &it.name,
            ));
        }
    }

    fn visit_assignment_target(&mut self, it: &mut AssignmentTarget<'a>) {
        let variable = match it {
            AssignmentTarget::StaticMemberExpression(it) => {
                self.variable(&it.object, &it.property.name)
            }
            AssignmentTarget::PrivateFieldExpression(it) => {
                self.variable(&it.object, &format!("#{}", it.field.name))
            }
            _ => None,
        };
        match variable {
            Some(name) => {
                *it =
                    AssignmentTarget::new_assignment_target_identifier(it.span(), name, &self.ast);
            }
            None => walk_mut::walk_assignment_target(self, it),
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &mut SimpleAssignmentTarget<'a>) {
        let variable = match it {
            SimpleAssignmentTarget::StaticMemberExpression(it) => {
                self.variable(&it.object, &it.property.name)
            }
            SimpleAssignmentTarget::PrivateFieldExpression(it) => {
                self.variable(&it.object, &format!("#{}", it.field.name))
            }
            _ => None,
        };
        match variable {
            Some(name) => {
                *it = SimpleAssignmentTarget::new_assignment_target_identifier(
                    it.span(),
                    name,
                    &self.ast,
                );
            }
            None => walk_mut::walk_simple_assignment_target(self, it),
        }
    }

    fn visit_function(&mut self, it: &mut Function<'a>, flags: ScopeFlags) {
        let outer = self.this.take();
        walk_mut::walk_function(self, it, flags);
        self.this = outer;
    }

    fn visit_class(&mut self, it: &mut Class<'a>) {
        let symbol = it.id.as_ref().and_then(|id| id.symbol_id.get());
        let own = symbol.map(|symbol| (self.place, symbol));
        let own = own.filter(|class| self.statics.classes.contains_key(class));
        if let Some(heritage) = &mut it.heritage {
            self.visit_expression(&mut heritage.expression);
        }
        for element in &mut it.body.body {
            let outer = (self.this, self.within);
            match element {
                ClassElement::MethodDefinition(it) => {
                    self.visit_property_key(&mut it.key);
                    self.this = own.filter(|_| it.r#static);
                    self.within = self.this;
                    walk_mut::walk_function(self, &mut it.value, ScopeFlags::Function);
                }
                ClassElement::PropertyDefinition(it) => {
                    self.visit_property_key(&mut it.key);
                    self.this = own.filter(|_| it.r#static);
                    self.within = self.this;
                    if let Some(value) = &mut it.value {
                        self.visit_expression(value);
                    }
                }
                ClassElement::StaticBlock(it) => {
                    self.this = own;
                    self.within = own;
                    self.visit_static_block(it);
                }
                element => {
                    self.this = None;
                    walk_mut::walk_class_element(self, element);
                }
            }
            (self.this, self.within) = outer;
        }
    }
}

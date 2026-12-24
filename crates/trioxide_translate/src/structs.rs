//! Which classes can be Rust structs.
//!
//! This follows the instances of a class through the module. If they only ever go where their
//! type is known (variables, parameters and results of functions that are only
//! called directly, and fields of other such classes), and the module only reads and assigns
//! their declared fields, calls their methods and compares them, then nothing can tell that
//! they aren't objects.
//!
//! It starts from the assumption that every class of the right form qualifies, and drops those
//! for which something else happens, until none is dropped. What isn't listed here counts as
//! something else, so a use that this doesn't know keeps the class's objects.
//!
//! Arrays of such instances are followed in the same way, from the array literals that make
//! them. All literals that end up in the same place are one kind of list. What the module can do
//! with a list is read and assign elements by number, read `length`, call the [`ListMethod`]s
//! and go through it with `for`-`of`.

use std::cell::{Cell, RefCell};

use oxc_ast::ast::{
    ArrayExpression, ArrowFunctionExpression, AssignmentExpression, AssignmentTarget,
    BinaryExpression, BindingPattern, CallExpression, ChainElement, Class, ClassElement,
    ComputedMemberExpression, DoWhileStatement, Expression, ExpressionStatement, ForInStatement,
    ForOfStatement, ForStatement, ForStatementLeft, Function, IdentifierReference, IfStatement,
    LogicalExpression, NewExpression, Program, PropertyKey, ReturnStatement,
    SimpleAssignmentTarget, Statement, StaticMemberExpression, TaggedTemplateExpression,
    ThisExpression, TryStatement, UnaryExpression, UpdateExpression, VariableDeclaration,
    VariableDeclarator, WhileStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_syntax::{
    node::NodeId,
    operator::{AssignmentOperator, LogicalOperator, UnaryOperator},
    scope::ScopeFlags,
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::analysis::{Direct, Type, is_decorated};

/// A class whose instances are Rust structs: an index into [`Structs::all`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StructId(pub usize);

/// The type of a value that is an instance of a struct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstanceType {
    pub of: StructId,
    /// Whether it can also be `null` or `undefined`.
    pub is_nullable: bool,
}

#[derive(Debug)]
pub struct Struct {
    pub name: String,
    /// The variable of its class, which nothing else uses, or `None` for a list.
    pub symbol: Option<SymbolId>,
    /// Those of the class, or for a list one for all elements.
    pub fields: Vec<Field>,
    /// The function of its constructor, if it has one.
    pub constructor: Option<NodeId>,
    /// The functions of the methods that are called.
    pub methods: Vec<NodeId>,
    /// Whether its instances can be part of a cycle.
    pub is_cyclic: bool,
    /// Whether closures can hold its instances.
    pub is_captured: bool,
    /// The functions and field definitions in which `this` is an instance.
    pub frames: Vec<NodeId>,
}

impl Struct {
    /// The type of the elements, for a list.
    pub fn element(&self) -> Option<InstanceType> {
        match self.fields.first()?.ty {
            Type::Instance(ty) if self.symbol.is_none() => Some(ty),
            _ => None,
        }
    }
}

/// The methods of arrays that lists have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMethod {
    Push,
    Pop,
    Shift,
}

impl ListMethod {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "push" => Self::Push,
            "pop" => Self::Pop,
            "shift" => Self::Shift,
            _ => return None,
        })
    }
}

#[derive(Debug)]
pub struct Field {
    pub name: String,
    pub ty: Type,
    /// Whether it can lead back to the instance it is in.
    pub is_link: bool,
}

/// Something that gives a field a value.
#[derive(Debug, Clone, Copy)]
pub enum Assigned<'a> {
    Value(&'a Expression<'a>),
    /// `a.b += c` and so on.
    Compound(&'a AssignmentExpression<'a>),
    /// `++` and `--`.
    Update,
    Undefined,
}

/// The results for one module.
#[derive(Debug, Default)]
pub struct Structs {
    pub all: Vec<Struct>,
    pub by_class: FxHashMap<NodeId, StructId>,
    /// The classes, with their variables, that nothing uses.
    pub unused: FxHashMap<NodeId, SymbolId>,
    /// The expressions that evaluate to instances.
    pub types: FxHashMap<NodeId, InstanceType>,
    /// The variables that hold instances.
    pub variables: FxHashMap<SymbolId, InstanceType>,
    /// The functions that return instances.
    pub returns: FxHashMap<NodeId, InstanceType>,
    /// The calls and `new`s of the structs' methods and constructors, with the function.
    pub calls: Vec<(NodeId, NodeId)>,
}

/// What each field of the structs that isn't an instance is given, by the struct and its index.
pub type FieldValues<'a> = Vec<(StructId, usize, Assigned<'a>)>;

/// What is known of the rest of the module.
pub struct Context<'c, 'a> {
    pub scoping: &'c Scoping,
    /// The variables whose every value is in the source, where this sees it.
    pub tracked: &'c dyn Fn(SymbolId) -> bool,
    pub direct: &'c FxHashMap<NodeId, Direct>,
    pub direct_calls: &'c FxHashMap<NodeId, NodeId>,
    pub candidates: Vec<Candidate<'a>>,
    /// Whether closures share a variable.
    pub is_shared: &'c dyn Fn(SymbolId) -> bool,
    /// Whether they share the `this` of a function or field definition.
    pub shares_this: &'c dyn Fn(NodeId) -> bool,
    /// Whether an expression always evaluates to a Number.
    pub is_number: &'c dyn Fn(&Expression<'a>) -> bool,
    /// Whether the program may change what arrays inherit.
    pub can_change_arrays: bool,
}

/// A class of the right form.
#[derive(Debug, Clone)]
pub struct Candidate<'a> {
    pub symbol: SymbolId,
    class: &'a Class<'a>,
    fields: Vec<FieldSource<'a>>,
    pub constructor: Option<&'a Function<'a>>,
    pub methods: Vec<(&'a str, &'a Function<'a>)>,
}

#[derive(Debug, Clone)]
struct FieldSource<'a> {
    name: &'a str,
    /// Its definition and initialiser.
    initializer: Option<(NodeId, &'a Expression<'a>)>,
    /// Whether nothing can read it before it is assigned.
    is_definite: bool,
}

/// What a value can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Ty {
    undefined: bool,
    null: bool,
    /// An instance of this candidate, or a list of the kind with this number.
    class: Option<usize>,
    /// Instances of different candidates, which are something else too. Another instance doesn't
    /// change that, so that a type only ever becomes wider.
    is_mixed: bool,
    /// Anything else.
    other: bool,
}

impl Ty {
    const OTHER: Self = Self {
        undefined: false,
        null: false,
        class: None,
        is_mixed: false,
        other: true,
    };
    const UNDEFINED: Self = Self {
        undefined: true,
        null: false,
        class: None,
        is_mixed: false,
        other: false,
    };
    const NULL: Self = Self {
        undefined: false,
        null: true,
        class: None,
        is_mixed: false,
        other: false,
    };

    fn instance(class: usize) -> Self {
        Self {
            class: Some(class),
            ..Self::default()
        }
    }

    fn join(self, other: Self) -> Self {
        let differs = self.class.is_some() && other.class.is_some() && self.class != other.class;
        let is_mixed = self.is_mixed || other.is_mixed || differs;
        Self {
            undefined: self.undefined || other.undefined,
            null: self.null || other.null,
            class: if is_mixed {
                None
            } else {
                self.class.or(other.class)
            },
            is_mixed,
            other: self.other || other.other || is_mixed,
        }
    }

    /// The candidate, if it is an instance of that or nullish.
    fn only(self) -> Option<usize> {
        self.class.filter(|_| !self.other)
    }

    fn is_nullish(self) -> bool {
        (self.undefined || self.null) && self.class.is_none() && !self.other
    }

    fn nullish_part(self) -> Self {
        Self {
            class: None,
            ..self
        }
    }

    fn object_part(self) -> Self {
        Self {
            undefined: false,
            null: false,
            ..self
        }
    }
}

/// Something that holds values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Variable(SymbolId),
    Field(usize, usize),
    /// What a function returns.
    Result(NodeId),
    /// The elements of a kind of list.
    Element(usize),
}

impl<'a> Candidate<'a> {
    /// The module's classes that could be structs, going by their declarations alone.
    /// `is_simple_frame` says whether a method or initialiser uses nothing else of its caller than
    /// `this`.
    pub fn all(
        program: &'a Program<'a>,
        exported: &FxHashSet<SymbolId>,
        scoping: &Scoping,
        is_simple_frame: impl Fn(NodeId) -> bool,
    ) -> Vec<Self> {
        program
            .body
            .iter()
            .filter_map(|statement| match statement {
                Statement::ClassDeclaration(class) if !is_decorated(class) => Self::new(class),
                _ => None,
            })
            .filter(|it| {
                !exported.contains(&it.symbol)
                    && !scoping.symbol_is_mutated(it.symbol)
                    && it.frames().all(&is_simple_frame)
            })
            .collect()
    }

    /// The functions and field definitions in which `this` is an instance.
    fn frames(&self) -> impl Iterator<Item = NodeId> {
        self.methods
            .iter()
            .map(|(_, function)| *function)
            .chain(self.constructor)
            .map(|function| function.node_id.get())
            .chain(self.initializers().map(|(_, definition, _)| definition))
    }

    /// The initialisers of its fields, with the field's index and definition.
    fn initializers(&self) -> impl Iterator<Item = (usize, NodeId, &'a Expression<'a>)> {
        self.fields.iter().enumerate().filter_map(|(index, field)| {
            let (definition, initializer) = field.initializer?;
            Some((index, definition, initializer))
        })
    }

    fn new(class: &'a Class<'a>) -> Option<Self> {
        let symbol = class.id.as_ref()?.symbol_id.get()?;
        if class.heritage.is_some() {
            return None;
        }
        let mut candidate = Self {
            symbol,
            class,
            fields: Vec::new(),
            constructor: None,
            methods: Vec::new(),
        };
        for element in &class.body.body {
            match element {
                ClassElement::MethodDefinition(it) if it.kind.is_constructor() => {
                    candidate.constructor = Some(&it.value);
                }
                ClassElement::MethodDefinition(it) if it.kind.is_method() && !it.r#static => {
                    candidate.methods.push((static_name(&it.key)?, &it.value));
                }
                ClassElement::PropertyDefinition(it) if !it.r#static => {
                    let name = static_name(&it.key)?;
                    candidate.fields.push(FieldSource {
                        name,
                        initializer: it.value.as_ref().map(|value| (it.node_id.get(), value)),
                        is_definite: false,
                    });
                }
                ClassElement::TSIndexSignature(_) => {}
                _ => return None,
            }
        }
        candidate.find_definite();
        let mut names = FxHashSet::default();
        let methods = candidate.methods.iter().map(|(name, _)| *name);
        let all = candidate.fields.iter().map(|field| field.name);
        methods
            .chain(all)
            .all(|name| !matches!(name, "constructor" | "__proto__") && names.insert(name))
            .then_some(candidate)
    }

    /// Finds the fields that are assigned before anything else can see the instance, and those
    /// the class doesn't declare.
    fn find_definite(&mut self) {
        let mut definite: Vec<&'a str> = Vec::new();
        let mut is_private = true;
        for field in &self.fields {
            if let Some((_, initializer)) = field.initializer {
                is_private = is_private && initialize(initializer, &mut definite);
                if is_private {
                    definite.push(field.name);
                }
            }
        }
        let body = self.constructor.and_then(|it| it.body.as_ref());
        for statement in body.map_or(&[][..], |body| &body.statements) {
            if !is_private {
                break;
            }
            is_private = matches!(statement, Statement::ExpressionStatement(it)
                if initialize(&it.expression, &mut definite));
        }
        for name in definite {
            match self.fields.iter_mut().find(|field| field.name == name) {
                Some(field) => field.is_definite = true,
                None => self.fields.push(FieldSource {
                    name,
                    initializer: None,
                    is_definite: true,
                }),
            }
        }
    }

    fn field(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|field| field.name == name)
    }

    fn method(&self, name: &str) -> Option<&'a Function<'a>> {
        self.methods
            .iter()
            .find_map(|(method, function)| (*method == name).then_some(*function))
    }
}

/// Whether an expression that runs while an instance is made only uses `this` to assign fields,
/// which are added to `definite`, and to read those.
fn initialize<'a>(expression: &'a Expression<'a>, definite: &mut Vec<&'a str>) -> bool {
    struct Uses<'d, 'a>(&'d [&'a str], bool);
    impl<'a> Visit<'a> for Uses<'_, 'a> {
        fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
            let is_definite = matches!(it.object, Expression::ThisExpression(_))
                && self.0.contains(&it.property.name.as_str());
            if !is_definite {
                walk::walk_static_member_expression(self, it);
            }
        }

        fn visit_this_expression(&mut self, _: &ThisExpression) {
            self.1 = true;
        }

        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    }
    if let Expression::AssignmentExpression(it) = expression
        && it.operator == AssignmentOperator::Assign
        && let AssignmentTarget::StaticMemberExpression(member) = &it.left
        && matches!(member.object, Expression::ThisExpression(_))
    {
        let is_private = initialize(&it.right, definite);
        if is_private {
            definite.push(member.property.name.as_str());
        }
        return is_private;
    }
    let mut uses = Uses(definite, false);
    uses.visit_expression(expression);
    !uses.1
}

fn static_name<'a>(key: &'a PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// Finds the structs among the candidates.
pub fn find<'a>(program: &'a Program<'a>, context: &Context<'_, 'a>) -> (Structs, FieldValues<'a>) {
    let count = context.candidates.len();
    let mut literals = Literals::default();
    if count > 0 && !context.can_change_arrays {
        literals.visit_program(program);
    }
    let literals = literals.0;
    let mut dropped = vec![false; count + literals.len()];
    // Without classes there is nothing to make lists of.
    while dropped[..count].contains(&false) {
        let mut walker = Walker::new(context, &literals, &mut dropped);
        walker.solve(program);
        if !walker.has_dropped {
            return walker.finish();
        }
    }
    (Structs::default(), Vec::new())
}

/// Numbers the array literals that could be lists.
#[derive(Default)]
struct Literals(FxHashMap<NodeId, usize>);

impl<'a> Visit<'a> for Literals {
    fn visit_array_expression(&mut self, it: &ArrayExpression<'a>) {
        if it.elements.iter().all(|it| it.as_expression().is_some()) {
            let index = self.0.len();
            self.0.insert(it.node_id.get(), index);
        }
        walk::walk_array_expression(self, it);
    }
}

/// Goes through the module, repeatedly, and through those functions of the candidates that it
/// calls.
struct Walker<'w, 'c, 'a> {
    context: &'w Context<'c, 'a>,
    /// The array literals. Their numbers follow those of the candidates.
    literals: &'w FxHashMap<NodeId, usize>,
    /// For each literal, one of the same kind of list, or itself if it stands for the kind.
    kinds: RefCell<Vec<usize>>,
    /// Whether kinds of lists turned out to be the same.
    has_merged: Cell<bool>,
    /// The kinds of the literals that are evaluated, in order.
    lists: Vec<usize>,
    /// Which candidates and literals turned out not to be structs.
    dropped: &'w mut Vec<bool>,
    has_dropped: bool,
    by_symbol: FxHashMap<SymbolId, usize>,
    slots: FxHashMap<Slot, Ty>,
    /// The candidates that are constructed, and their methods that are called, in order.
    constructed: Vec<usize>,
    called: Vec<(usize, &'a Function<'a>)>,
    has_changed: bool,
    /// Whether the types are final, and what uses them is checked.
    is_checking: bool,
    /// The candidate whose method or initialiser this is in.
    this: Option<usize>,
    /// The function whose result callers get directly.
    function: Option<NodeId>,
    /// Around code whose `return`s don't leave the Rust function they are in.
    is_guarded: bool,
    types: FxHashMap<NodeId, Ty>,
    calls: Vec<(NodeId, NodeId)>,
    values: Vec<(usize, usize, Assigned<'a>)>,
}

impl<'w, 'c, 'a> Walker<'w, 'c, 'a> {
    fn new(
        context: &'w Context<'c, 'a>,
        literals: &'w FxHashMap<NodeId, usize>,
        dropped: &'w mut Vec<bool>,
    ) -> Self {
        let by_symbol = context.candidates.iter().enumerate();
        let by_symbol = by_symbol
            .filter(|(index, _)| !dropped[*index])
            .map(|(index, it)| (it.symbol, index))
            .collect();
        Self {
            context,
            literals,
            kinds: RefCell::new((0..literals.len()).collect()),
            has_merged: Cell::new(false),
            lists: Vec::new(),
            dropped,
            has_dropped: false,
            by_symbol,
            slots: FxHashMap::default(),
            constructed: Vec::new(),
            called: Vec::new(),
            has_changed: false,
            is_checking: false,
            this: None,
            function: None,
            is_guarded: false,
            types: FxHashMap::default(),
            calls: Vec::new(),
            values: Vec::new(),
        }
    }

    fn solve(&mut self, program: &'a Program<'a>) {
        loop {
            self.has_changed = false;
            self.pass(program);
            if self.has_merged.take() {
                self.merge_slots();
            } else if !self.has_changed {
                break;
            }
        }
        self.is_checking = true;
        self.pass(program);
    }

    /// The number that stands for a class or kind of list.
    fn kind(&self, class: usize) -> usize {
        let Some(mut list) = class.checked_sub(self.context.candidates.len()) else {
            return class;
        };
        let kinds = self.kinds.borrow();
        while kinds[list] != list {
            list = kinds[list];
        }
        list + self.context.candidates.len()
    }

    fn canonical(&self, ty: Ty) -> Ty {
        Ty {
            class: ty.class.map(|class| self.kind(class)),
            ..ty
        }
    }

    /// The type of what is of one of two types. Lists are of the same kind then.
    fn either(&self, a: Ty, b: Ty) -> Ty {
        let (a, b) = (self.canonical(a), self.canonical(b));
        let count = self.context.candidates.len();
        if let (Some(from), Some(to)) = (a.class, b.class)
            && from != to
            && from >= count
            && to >= count
        {
            self.kinds.borrow_mut()[from - count] = to - count;
            self.has_merged.set(true);
            return self.canonical(a).join(b);
        }
        a.join(b)
    }

    /// Has the slots use the numbers that stand for kinds of lists, after some became the same.
    fn merge_slots(&mut self) {
        for (slot, ty) in std::mem::take(&mut self.slots) {
            let slot = match slot {
                Slot::Element(list) => Slot::Element(self.kind(list)),
                slot => slot,
            };
            self.join(slot, ty);
        }
    }

    fn pass(&mut self, program: &'a Program<'a>) {
        self.visit_program(program);
        let mut index = 0;
        while let Some(&class) = self.constructed.get(index) {
            index += 1;
            let candidate = &self.context.candidates[class];
            self.this = Some(class);
            for (index, field) in candidate.fields.iter().enumerate() {
                if !field.is_definite {
                    self.join(Slot::Field(class, index), Ty::UNDEFINED);
                    self.value(class, index, Assigned::Undefined);
                }
            }
            for (field, _, initializer) in candidate.initializers() {
                self.flow(initializer, Slot::Field(class, field));
            }
            self.this = None;
            if let Some(constructor) = candidate.constructor {
                self.run(class, constructor);
            }
        }
        let mut index = 0;
        while let Some(&(class, method)) = self.called.get(index) {
            index += 1;
            self.run(class, method);
        }
    }

    /// Goes through a method or constructor.
    fn run(&mut self, class: usize, function: &'a Function<'a>) {
        self.this = Some(class);
        self.enter(function);
        self.this = None;
    }

    /// Goes through a function's body.
    fn enter(&mut self, function: &Function<'a>) {
        let id = function.node_id.get();
        let direct = self.context.direct.get(&id);
        // Methods of other classes are called through their objects.
        let known = direct.filter(|it| self.this.is_some() || !it.needs_object);
        if let Some(direct) = direct
            && known.is_none()
        {
            for parameter in direct.parameters() {
                self.join(Slot::Variable(*parameter), Ty::OTHER);
            }
        }
        let outer = std::mem::replace(&mut self.function, known.map(|_| id));
        let was_guarded = std::mem::replace(&mut self.is_guarded, false);
        if known.is_some_and(|it| it.can_complete) {
            self.join(Slot::Result(id), Ty::UNDEFINED);
        }
        self.visit_formal_parameters(&function.params);
        if let Some(body) = &function.body {
            self.visit_function_body(body);
        }
        self.function = outer;
        self.is_guarded = was_guarded;
    }

    fn finish(mut self) -> (Structs, FieldValues<'a>) {
        let mut ids: FxHashMap<usize, StructId> = FxHashMap::default();
        self.lists.sort_unstable();
        self.lists.dedup();
        for &class in self.constructed.iter().chain(&self.lists) {
            ids.insert(class, StructId(ids.len()));
        }
        // One that is never constructed has no instances.
        let instance = |ty: Ty| {
            Some(InstanceType {
                of: *ids.get(&ty.only()?)?,
                is_nullable: ty.undefined || ty.null,
            })
        };
        let mut structs = Structs::default();
        for &class in &self.constructed {
            let candidate = &self.context.candidates[class];
            let fields = candidate.fields.iter().enumerate().map(|(index, field)| {
                let ty = self.slots.get(&Slot::Field(class, index)).copied();
                Field {
                    name: field.name.to_owned(),
                    ty: ty.and_then(instance).map_or(Type::Unknown, Type::Instance),
                    is_link: false,
                }
            });
            let methods = self.called.iter().filter(|(of, _)| *of == class);
            structs
                .by_class
                .insert(candidate.class.node_id.get(), ids[&class]);
            structs.all.push(Struct {
                name: candidate
                    .class
                    .id
                    .as_ref()
                    .map_or_else(String::new, |id| id.name.to_string()),
                symbol: Some(candidate.symbol),
                fields: fields.collect(),
                constructor: candidate.constructor.map(|it| it.node_id.get()),
                methods: methods.map(|(_, method)| method.node_id.get()).collect(),
                is_cyclic: false,
                is_captured: candidate.frames().any(|it| (self.context.shares_this)(it)),
                frames: candidate.frames().collect(),
            });
        }
        for &list in &self.lists {
            let ty = self.slot(Slot::Element(list));
            structs.all.push(Struct {
                name: "List".to_owned(),
                symbol: None,
                fields: vec![Field {
                    name: "elements".to_owned(),
                    ty: instance(ty).map_or(Type::Any, Type::Instance),
                    is_link: false,
                }],
                constructor: None,
                methods: Vec::new(),
                is_cyclic: false,
                is_captured: false,
                frames: Vec::new(),
            });
        }
        for &class in self.by_symbol.values() {
            if !ids.contains_key(&class) {
                let candidate = &self.context.candidates[class];
                let node = candidate.class.node_id.get();
                structs.unused.insert(node, candidate.symbol);
            }
        }
        for (slot, ty) in &self.slots {
            let Some(ty) = instance(*ty) else { continue };
            match slot {
                Slot::Variable(symbol) => {
                    structs.all[ty.of.0].is_captured |= (self.context.is_shared)(*symbol);
                    structs.variables.insert(*symbol, ty);
                }
                Slot::Result(function) => {
                    structs.returns.insert(*function, ty);
                }
                Slot::Field(..) | Slot::Element(_) => {}
            }
        }
        for (node, ty) in std::mem::take(&mut self.types) {
            if let Some(ty) = instance(ty) {
                structs.types.insert(node, ty);
            }
        }
        structs.calls = self.calls;
        let values = self.values.into_iter();
        let values = values.map(|(class, field, value)| (ids[&class], field, value));
        (structs, values.collect())
    }

    fn drop_class(&mut self, class: Option<usize>) {
        let Some(class) = class.map(|class| self.kind(class)) else {
            return;
        };
        let count = self.context.candidates.len();
        if class < count {
            self.has_dropped |= !self.dropped[class];
            self.dropped[class] = true;
            return;
        }
        for literal in count..self.dropped.len() {
            if self.kind(literal) == class {
                self.has_dropped |= !self.dropped[literal];
                self.dropped[literal] = true;
            }
        }
    }

    /// The kind of list that is all that an expression can evaluate to besides `null` and
    /// `undefined`.
    fn list(&self, expression: &Expression<'a>) -> Option<usize> {
        let class = self.ty(expression).only()?;
        (class >= self.context.candidates.len()).then_some(class)
    }

    /// The kind of list that a literal makes.
    fn made(&self, it: &ArrayExpression<'a>) -> Option<usize> {
        let literal = self.context.candidates.len() + self.literals.get(&it.node_id.get())?;
        (!self.dropped[literal]).then(|| self.kind(literal))
    }

    /// The list whose method a call calls, and that method.
    fn list_call(&self, it: &CallExpression<'a>) -> Option<(usize, ListMethod)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let method = ListMethod::named(&member.property.name)?;
        let list = self.list(&member.object)?;
        let has_right_arguments = match method {
            ListMethod::Push => it.arguments.iter().all(|it| it.as_expression().is_some()),
            ListMethod::Pop | ListMethod::Shift => it.arguments.is_empty(),
        };
        (!it.optional && has_right_arguments).then_some((list, method))
    }

    /// The list whose element a member expression reads or assigns.
    fn element(&self, it: &ComputedMemberExpression<'a>) -> Option<usize> {
        let list = self.list(&it.object)?;
        (self.context.is_number)(&it.expression).then_some(list)
    }

    fn symbol(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        let reference = self.context.scoping.get_reference(id.reference_id.get()?);
        reference.symbol_id()
    }

    fn slot(&self, slot: Slot) -> Ty {
        self.canonical(self.slots.get(&slot).copied().unwrap_or_default())
    }

    fn join(&mut self, slot: Slot, ty: Ty) {
        let current = self.slot(slot);
        let joined = self.either(current, ty);
        if joined != current {
            self.has_changed = true;
            self.slots.insert(slot, joined);
        }
    }

    /// Notes what a field that may not hold an instance is given.
    fn value(&mut self, class: usize, field: usize, value: Assigned<'a>) {
        if self.is_checking {
            self.values.push((class, field, value));
        }
    }

    /// `expression`'s value goes to `slot`.
    fn flow(&mut self, expression: &Expression<'a>, slot: Slot) {
        let is_tracked = match slot {
            Slot::Variable(symbol) => (self.context.tracked)(symbol),
            _ => true,
        };
        if !is_tracked {
            self.visit_expression(expression);
            return;
        }
        let ty = self.ty(expression);
        self.join(slot, ty);
        self.walk(expression);
        if self.is_checking {
            let holds = self.slot(slot);
            if ty.class.is_some() && holds.only() != ty.class {
                self.drop_class(ty.class);
            }
            // Something this knows nothing of, as nothing calls what it depends on.
            if ty == Ty::default() {
                self.drop_class(holds.class);
            }
            if let Slot::Field(class, field) = slot {
                let expression = self.alloc(expression);
                self.value(class, field, Assigned::Value(expression));
            }
        }
    }

    /// The value of `expression` is one of those that `whole`, a use as a value, can have.
    fn part(&mut self, expression: &Expression<'a>, whole: Ty) {
        self.walk(expression);
        let ty = self.ty(expression);
        if self.is_checking && ty.class.is_some() && whole.only() != ty.class {
            self.drop_class(ty.class);
        }
    }

    /// A field of a candidate, or `None` for other properties.
    fn field(&self, it: &StaticMemberExpression<'a>) -> Option<(usize, usize)> {
        let class = self.ty(&it.object).only()?;
        let field = self
            .context
            .candidates
            .get(class)?
            .field(&it.property.name)?;
        Some((class, field))
    }

    /// The method of a candidate that a call runs.
    fn method(&self, it: &CallExpression<'a>) -> Option<(usize, &'a Function<'a>)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let class = self.ty(&member.object).only()?;
        let method = self
            .context
            .candidates
            .get(class)?
            .method(&member.property.name)?;
        (!it.optional && self.can_pass(method, it.arguments.len(), &it.arguments))
            .then_some((class, method))
    }

    fn can_pass(
        &self,
        function: &Function<'a>,
        count: usize,
        arguments: &[oxc_ast::ast::Argument<'a>],
    ) -> bool {
        let direct = self.context.direct.get(&function.node_id.get());
        direct.is_some_and(|it| count <= it.count())
            && arguments.iter().all(|it| it.as_expression().is_some())
    }

    /// The function a call calls directly, if all its callers do.
    fn function(&self, it: &CallExpression<'a>) -> Option<(NodeId, &'c Direct)> {
        let function = self.context.direct_calls.get(&it.node_id.get())?;
        let direct = self.context.direct.get(function)?;
        (!direct.needs_object).then_some((*function, direct))
    }

    /// What a `new` constructs.
    fn constructed(&self, it: &NewExpression<'a>) -> Option<usize> {
        let Expression::Identifier(id) = &it.callee else {
            return None;
        };
        let class = *self.by_symbol.get(&self.symbol(id)?)?;
        match self.context.candidates[class].constructor {
            Some(constructor) => self.can_pass(constructor, it.arguments.len(), &it.arguments),
            None => it.arguments.is_empty(),
        }
        .then_some(class)
    }

    fn ty(&self, expression: &Expression<'a>) -> Ty {
        match expression {
            Expression::NullLiteral(_) => Ty::NULL,
            Expression::Identifier(id) => match self.symbol(id) {
                Some(symbol) if (self.context.tracked)(symbol) => self.slot(Slot::Variable(symbol)),
                None if id.name == "undefined" => Ty::UNDEFINED,
                _ => Ty::OTHER,
            },
            Expression::UnaryExpression(it)
                if it.operator == UnaryOperator::Void && it.argument.is_literal() =>
            {
                Ty::UNDEFINED
            }
            Expression::ThisExpression(_) => self.this.map_or(Ty::OTHER, Ty::instance),
            Expression::ParenthesizedExpression(it) => self.ty(&it.expression),
            Expression::SequenceExpression(it) => {
                it.expressions.last().map_or(Ty::OTHER, |it| self.ty(it))
            }
            Expression::ConditionalExpression(it) => {
                self.either(self.ty(&it.consequent), self.ty(&it.alternate))
            }
            Expression::LogicalExpression(it) => self.ty_of_logical(it),
            Expression::AssignmentExpression(it) if it.operator == AssignmentOperator::Assign => {
                self.ty(&it.right)
            }
            Expression::AssignmentExpression(it) => match it.operator.to_logical_operator() {
                Some(operator) => self.ty_of_logical_assignment(it, operator),
                None => Ty::OTHER,
            },
            Expression::StaticMemberExpression(it) => self.ty_of_member(it),
            Expression::ComputedMemberExpression(it) => self.ty_of_element(it),
            Expression::ArrayExpression(it) => self.made(it).map_or(Ty::OTHER, Ty::instance),
            Expression::CallExpression(it) => self.ty_of_call(it),
            Expression::NewExpression(it) => self.constructed(it).map_or(Ty::OTHER, Ty::instance),
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::StaticMemberExpression(it) => self.ty_of_member(it),
                ChainElement::ComputedMemberExpression(it) => self.ty_of_element(it),
                ChainElement::CallExpression(it) => self.ty_of_call(it),
                _ => Ty::OTHER,
            }
            .join(Ty::UNDEFINED),
            _ => Ty::OTHER,
        }
    }

    fn ty_of_logical(&self, it: &LogicalExpression<'a>) -> Ty {
        let (left, right) = (self.ty(&it.left), self.ty(&it.right));
        if left.only().is_none() {
            // Lowered as values, which `walk` checks that no instance becomes.
            return if left.other {
                self.either(left, right)
            } else {
                right
            };
        }
        let left = match it.operator {
            LogicalOperator::And => left.nullish_part(),
            LogicalOperator::Or | LogicalOperator::Coalesce => left.object_part(),
        };
        self.either(left, right)
    }

    fn ty_of_logical_assignment(
        &self,
        it: &AssignmentExpression<'a>,
        operator: LogicalOperator,
    ) -> Ty {
        let left = match &it.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => match self.symbol(id) {
                Some(symbol) if (self.context.tracked)(symbol) => self.slot(Slot::Variable(symbol)),
                _ => Ty::OTHER,
            },
            AssignmentTarget::StaticMemberExpression(member) => self.ty_of_member(member),
            _ => Ty::OTHER,
        };
        let left = match operator {
            _ if left.other => left,
            LogicalOperator::And => left.nullish_part(),
            LogicalOperator::Or | LogicalOperator::Coalesce => left.object_part(),
        };
        self.either(left, self.ty(&it.right))
    }

    fn ty_of_member(&self, it: &StaticMemberExpression<'a>) -> Ty {
        match self.field(it) {
            Some((class, field)) => self.slot(Slot::Field(class, field)),
            None => self.ty_of_unknown(&it.object),
        }
    }

    fn ty_of_element(&self, it: &ComputedMemberExpression<'a>) -> Ty {
        match self.element(it) {
            Some(list) => self.slot(Slot::Element(list)).join(Ty::UNDEFINED),
            None => self.ty_of_unknown(&it.object),
        }
    }

    /// The type of a property of `object`, or its result, if it isn't a candidate's: nothing, if
    /// isn't known yet that `object` can be an object.
    fn ty_of_unknown(&self, object: &Expression<'a>) -> Ty {
        let object = self.ty(object);
        if object.class.is_some() || object.other {
            Ty::OTHER
        } else {
            Ty::default()
        }
    }

    fn ty_of_call(&self, it: &CallExpression<'a>) -> Ty {
        if let Some((_, method)) = self.method(it) {
            return self.slot(Slot::Result(method.node_id.get()));
        }
        if let Some((list, ListMethod::Pop | ListMethod::Shift)) = self.list_call(it) {
            return self.slot(Slot::Element(list)).join(Ty::UNDEFINED);
        }
        match self.function(it) {
            Some((function, _)) => self.slot(Slot::Result(function)),
            None => match &it.callee {
                Expression::StaticMemberExpression(member) => self.ty_of_unknown(&member.object),
                _ => Ty::OTHER,
            },
        }
    }

    /// Goes through an expression whose value is used in a way that instances allow.
    fn walk(&mut self, expression: &Expression<'a>) {
        if self.is_checking {
            let ty = self.ty(expression);
            if ty.class.is_some() {
                self.types.insert(expression.node_id(), ty);
            }
        }
        match expression {
            Expression::ParenthesizedExpression(it) => self.walk(&it.expression),
            Expression::SequenceExpression(it) => {
                for expression in &it.expressions {
                    self.walk(expression);
                }
            }
            Expression::ConditionalExpression(it) => {
                let ty = self.ty(expression);
                self.condition(&it.test);
                self.part(&it.consequent, ty);
                self.part(&it.alternate, ty);
            }
            Expression::LogicalExpression(it) => {
                let ty = self.ty(expression);
                if self.ty(&it.left).only().is_none() {
                    self.visit_expression(&it.left);
                    self.visit_expression(&it.right);
                    return;
                } else if it.operator == LogicalOperator::And {
                    self.walk(&it.left);
                } else {
                    self.part(&it.left, ty);
                }
                self.part(&it.right, ty);
            }
            Expression::UnaryExpression(it) => self.walk_unary(it),
            Expression::BinaryExpression(it) if self.is_comparison(it) => {
                self.walk(&it.left);
                self.walk(&it.right);
            }
            Expression::AssignmentExpression(it) => self.walk_assignment(it),
            Expression::UpdateExpression(it) => self.walk_update(it),
            Expression::StaticMemberExpression(it) => self.walk_member(it),
            Expression::ComputedMemberExpression(it) => self.walk_element(it),
            Expression::ArrayExpression(it) => self.walk_array(it),
            Expression::CallExpression(it) => self.walk_call(it),
            Expression::NewExpression(it) => self.walk_new(it),
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::StaticMemberExpression(it) => self.walk_member(it),
                ChainElement::ComputedMemberExpression(it) => self.walk_element(it),
                ChainElement::CallExpression(it) => self.walk_call(it),
                _ => walk::walk_expression(self, expression),
            },
            _ => walk::walk_expression(self, expression),
        }
    }

    /// Goes through an expression of which only `ToBoolean` matters.
    fn condition(&mut self, expression: &Expression<'a>) {
        match expression {
            Expression::ParenthesizedExpression(it) => self.condition(&it.expression),
            Expression::LogicalExpression(it) if it.operator != LogicalOperator::Coalesce => {
                self.condition(&it.left);
                self.condition(&it.right);
            }
            expression => self.walk(expression),
        }
    }

    fn walk_unary(&mut self, it: &UnaryExpression<'a>) {
        match it.operator {
            UnaryOperator::LogicalNot => self.condition(&it.argument),
            UnaryOperator::Void => self.walk(&it.argument),
            UnaryOperator::Delete => {
                self.uses_receiver(&it.argument);
                self.visit_expression(&it.argument);
            }
            _ => walk::walk_unary_expression(self, it),
        }
    }

    /// Whether this compares instances of one class, or one with `null` or `undefined`.
    fn is_comparison(&self, it: &BinaryExpression<'a>) -> bool {
        let (left, right) = (self.ty(&it.left), self.ty(&it.right));
        let is_known = |ty: Ty| ty.only().is_some() || ty.is_nullish();
        it.operator.is_equality()
            && is_known(left)
            && is_known(right)
            && self.either(left, right).only().is_some()
    }

    fn walk_member(&mut self, it: &StaticMemberExpression<'a>) {
        let class = self.ty(&it.object).only();
        if class.is_none() {
            walk::walk_static_member_expression(self, it);
            return;
        }
        self.walk(&it.object);
        let is_length = it.property.name == "length" && self.list(&it.object).is_some();
        if self.is_checking && !is_length && self.field(it).is_none() {
            self.drop_class(class);
        }
    }

    fn walk_element(&mut self, it: &ComputedMemberExpression<'a>) {
        if self.element(it).is_none() {
            walk::walk_computed_member_expression(self, it);
            return;
        }
        self.walk(&it.object);
        self.visit_expression(&it.expression);
    }

    fn walk_array(&mut self, it: &ArrayExpression<'a>) {
        let Some(list) = self.made(it) else {
            walk::walk_array_expression(self, it);
            return;
        };
        for element in it.elements.iter().filter_map(|it| it.as_expression()) {
            self.flow(element, Slot::Element(list));
        }
        if self.is_checking {
            self.lists.push(list);
            if self.slot(Slot::Element(list)).only().is_none() {
                self.drop_class(Some(list));
            }
        }
    }

    fn walk_call(&mut self, it: &CallExpression<'a>) {
        if let Some((class, method)) = self.method(it) {
            if let Expression::StaticMemberExpression(member) = &it.callee {
                self.walk(&member.object);
            }
            let id = method.node_id.get();
            if !self.called.iter().any(|(_, it)| it.node_id.get() == id) {
                self.called.push((class, method));
                self.has_changed = true;
            }
            self.pass_arguments(&self.context.direct[&id], &it.arguments);
            self.note_call(it.node_id.get(), id);
        } else if let Some((list, _)) = self.list_call(it) {
            if let Expression::StaticMemberExpression(member) = &it.callee {
                self.walk(&member.object);
            }
            for argument in it.arguments.iter().filter_map(|it| it.as_expression()) {
                self.flow(argument, Slot::Element(list));
            }
        } else if let Some((_, direct)) = self.function(it) {
            self.pass_arguments(direct, &it.arguments);
        } else {
            self.uses_receiver(&it.callee);
            walk::walk_call_expression(self, it);
        }
    }

    /// Something gets the object of a member expression, not only the property.
    fn uses_receiver(&mut self, expression: &Expression<'a>) {
        let object = match expression.get_inner_expression() {
            Expression::ChainExpression(it) => match &it.expression {
                ChainElement::StaticMemberExpression(it) => &it.object,
                ChainElement::ComputedMemberExpression(it) => &it.object,
                _ => return,
            },
            Expression::StaticMemberExpression(it) => &it.object,
            Expression::ComputedMemberExpression(it) => &it.object,
            // The object of others is a value.
            _ => return,
        };
        if self.is_checking {
            self.drop_class(self.ty(object).class);
        }
    }

    fn walk_new(&mut self, it: &NewExpression<'a>) {
        let Some(class) = self.constructed(it) else {
            walk::walk_new_expression(self, it);
            return;
        };
        if !self.constructed.contains(&class) {
            self.constructed.push(class);
            self.has_changed = true;
        }
        if let Some(constructor) = self.context.candidates[class].constructor {
            let id = constructor.node_id.get();
            self.pass_arguments(&self.context.direct[&id], &it.arguments);
            self.note_call(it.node_id.get(), id);
        }
    }

    fn note_call(&mut self, call: NodeId, function: NodeId) {
        if self.is_checking {
            self.calls.push((call, function));
        }
    }

    fn pass_arguments(&mut self, function: &Direct, arguments: &[oxc_ast::ast::Argument<'a>]) {
        for (index, parameter) in function.parameters().iter().enumerate() {
            let slot = Slot::Variable(*parameter);
            match arguments.get(index).and_then(|it| it.as_expression()) {
                Some(argument) => self.flow(argument, slot),
                None => self.join(slot, Ty::UNDEFINED),
            }
        }
    }

    fn walk_assignment(&mut self, it: &AssignmentExpression<'a>) {
        // The logical ones assign the right side or nothing.
        let is_plain = it.operator == AssignmentOperator::Assign || it.operator.is_logical();
        match &it.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => match self.symbol(id) {
                Some(symbol) if is_plain => self.flow(&it.right, Slot::Variable(symbol)),
                symbol => {
                    if let Some(symbol) = symbol {
                        self.join(Slot::Variable(symbol), Ty::OTHER);
                    }
                    self.visit_expression(&it.right);
                }
            },
            AssignmentTarget::StaticMemberExpression(member)
                if self.ty(&member.object).only().is_some() =>
            {
                self.walk_member(member);
                match self.field(member) {
                    Some((class, field)) if is_plain => {
                        self.flow(&it.right, Slot::Field(class, field));
                    }
                    Some((class, field)) => {
                        self.join(Slot::Field(class, field), Ty::OTHER);
                        self.visit_expression(&it.right);
                        let assignment = self.alloc(it);
                        self.value(class, field, Assigned::Compound(assignment));
                    }
                    None => {
                        self.assigns_other(member);
                        self.visit_expression(&it.right);
                    }
                }
            }
            AssignmentTarget::ComputedMemberExpression(member)
                if it.operator == AssignmentOperator::Assign && self.element(member).is_some() =>
            {
                self.walk_element(member);
                if let Some(list) = self.element(member) {
                    // It can leave holes.
                    self.join(Slot::Element(list), Ty::UNDEFINED);
                    self.flow(&it.right, Slot::Element(list));
                }
            }
            _ => walk::walk_assignment_expression(self, it),
        }
    }

    /// Something assigns a property that isn't a field, like `length`.
    fn assigns_other(&mut self, it: &StaticMemberExpression<'a>) {
        if self.is_checking {
            self.drop_class(self.ty(&it.object).class);
        }
    }

    fn walk_update(&mut self, it: &UpdateExpression<'a>) {
        match &it.argument {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                if let Some(symbol) = self.symbol(id) {
                    self.join(Slot::Variable(symbol), Ty::OTHER);
                }
            }
            SimpleAssignmentTarget::StaticMemberExpression(member)
                if self.ty(&member.object).only().is_some() =>
            {
                self.walk_member(member);
                if let Some((class, field)) = self.field(member) {
                    self.join(Slot::Field(class, field), Ty::OTHER);
                    self.value(class, field, Assigned::Update);
                } else {
                    self.assigns_other(member);
                }
            }
            _ => walk::walk_update_expression(self, it),
        }
    }

    /// Goes through code whose `return`s are values.
    fn guarded(&mut self, visit: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.is_guarded, true);
        visit(self);
        self.is_guarded = outer;
    }
}

/// Whatever isn't handled above ends up here, with each expression as a value.
impl<'a> Visit<'a> for Walker<'_, '_, 'a> {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        if self.is_checking {
            self.drop_class(self.ty(it).class);
        }
        self.walk(it);
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if self.is_checking
            && let Some(symbol) = self.symbol(it)
        {
            // Its class is used as an object.
            self.drop_class(self.by_symbol.get(&symbol).copied());
        }
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        self.uses_receiver(&it.tag);
        walk::walk_tagged_template_expression(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let symbol = it.id.as_ref().and_then(|id| id.symbol_id.get());
        if symbol.is_some_and(|symbol| self.by_symbol.contains_key(&symbol)) {
            // `pass` goes through what is used of it.
            return;
        }
        let this = self.this.take();
        let function = self.function.take();
        walk::walk_class(self, it);
        self.this = this;
        self.function = function;
    }

    fn visit_function(&mut self, it: &Function<'a>, _: ScopeFlags) {
        let this = self.this.take();
        self.enter(it);
        self.this = this;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let function = self.function.take();
        walk::walk_arrow_function_expression(self, it);
        self.function = function;
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if it.kind.is_using() {
            for declarator in &it.declarations {
                walk::walk_variable_declarator(self, declarator);
            }
            return;
        }
        walk::walk_variable_declaration(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.id
            && let Some(init) = &it.init
            && let Some(symbol) = id.symbol_id.get()
        {
            self.flow(init, Slot::Variable(symbol));
        } else {
            if let BindingPattern::BindingIdentifier(id) = &it.id
                && let Some(symbol) = id.symbol_id.get()
            {
                self.join(Slot::Variable(symbol), Ty::UNDEFINED);
            }
            walk::walk_variable_declarator(self, it);
        }
    }

    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        self.walk(&it.expression);
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        let function = self.function.filter(|_| !self.is_guarded);
        match (function, &it.argument) {
            (Some(function), Some(argument)) => self.flow(argument, Slot::Result(function)),
            (Some(function), None) => self.join(Slot::Result(function), Ty::UNDEFINED),
            (None, Some(argument)) => {
                self.visit_expression(argument);
                if let Some(function) = self.function {
                    self.join(Slot::Result(function), Ty::OTHER);
                }
            }
            (None, None) => {
                if let Some(function) = self.function {
                    self.join(Slot::Result(function), Ty::OTHER);
                }
            }
        }
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.condition(&it.test);
        self.visit_statement(&it.consequent);
        if let Some(alternate) = &it.alternate {
            self.visit_statement(alternate);
        }
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.condition(&it.test);
        self.visit_statement(&it.body);
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.visit_statement(&it.body);
        self.condition(&it.test);
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        if let Some(init) = &it.init {
            match init.as_expression() {
                Some(init) => self.walk(init),
                None => self.visit_for_statement_init(init),
            }
        }
        if let Some(test) = &it.test {
            self.condition(test);
        }
        if let Some(update) = &it.update {
            self.walk(update);
        }
        self.visit_statement(&it.body);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        let variable = element_variable(it);
        let ty = self.ty(&it.right);
        if let (Some(symbol), Some(list)) = (variable, self.list(&it.right)) {
            self.walk(&it.right);
            let element = self.slot(Slot::Element(list));
            let slot = Slot::Variable(symbol);
            if (self.context.tracked)(symbol) {
                self.join(slot, element);
            }
            if self.is_checking && self.slot(slot).only() != element.class {
                self.drop_class(element.class);
            }
            self.visit_statement(&it.body);
            return;
        }
        if let Some(symbol) = variable {
            if ty.class.is_some() || ty.other {
                self.join(Slot::Variable(symbol), Ty::OTHER);
            } else if self.is_checking {
                self.drop_class(self.slot(Slot::Variable(symbol)).class);
            }
        }
        self.guarded(|this| walk::walk_for_of_statement(this, it));
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.guarded(|this| walk::walk_for_in_statement(this, it));
    }

    fn visit_try_statement(&mut self, it: &TryStatement<'a>) {
        self.guarded(|this| walk::walk_try_statement(this, it));
    }

    fn visit_statements(&mut self, it: &oxc_allocator::Vec<'a, Statement<'a>>) {
        let has_using = it.iter().any(|statement| {
            matches!(statement, Statement::VariableDeclaration(it) if it.kind.is_using())
        });
        if has_using {
            self.guarded(|this| walk::walk_statements(this, it));
        } else {
            walk::walk_statements(self, it);
        }
    }
}

/// The `let` or `const` that a loop gives the elements, if that is all it does with them.
pub fn element_variable(it: &ForOfStatement<'_>) -> Option<SymbolId> {
    let ForStatementLeft::VariableDeclaration(declaration) = &it.left else {
        return None;
    };
    let BindingPattern::BindingIdentifier(id) = &declaration.declarations.first()?.id else {
        return None;
    };
    let kind = declaration.kind;
    (!it.r#await && !kind.is_var() && !kind.is_using())
        .then(|| id.symbol_id.get())
        .flatten()
}

impl Structs {
    /// Whether a variable is that of a class that has no object.
    pub fn is_class(&self, symbol: SymbolId) -> bool {
        self.all.iter().any(|it| it.symbol == Some(symbol))
            || self.unused.values().any(|unused| *unused == symbol)
    }

    /// Finds the fields that can lead back to their instance, once all have their types.
    pub fn find_cycles(&mut self) {
        // Values can lead to closures, and those to what they hold.
        let values = self.all.len();
        let target = |field: &Field| match field.ty {
            Type::Instance(ty) => Some(ty.of.0),
            Type::Any | Type::Unknown => Some(values),
            Type::Number | Type::Boolean => None,
        };
        let captured = self.all.iter().enumerate();
        let captured = captured.filter(|(_, it)| it.is_captured);
        let captured = captured.map(|(index, _)| index).collect();
        let targets: Vec<Vec<usize>> = self
            .all
            .iter()
            .map(|it| it.fields.iter().filter_map(target).collect())
            .chain([captured])
            .collect();
        let reaches = |from: usize, to: usize| {
            let mut seen = vec![false; targets.len()];
            let mut open = vec![from];
            while let Some(next) = open.pop() {
                if next == to {
                    return true;
                }
                if !std::mem::replace(&mut seen[next], true) {
                    open.extend(&targets[next]);
                }
            }
            false
        };
        for (index, it) in self.all.iter_mut().enumerate() {
            for field in &mut it.fields {
                field.is_link = target(field).is_some_and(|target| reaches(target, index));
                it.is_cyclic |= field.is_link;
            }
        }
    }
}

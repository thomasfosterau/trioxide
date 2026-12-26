//! Fields and private members of classes that were compiled for targets before ES2022.
//!
//! There `class Queue { size = 0; #items = []; }` becomes a constructor with
//! `Object.defineProperty(this, "size", { …, value: 0 })` or `__publicField(this, "size", 0)`, and
//! with `_Queue_items.set(this, [])`, where `_Queue_items` is a `WeakMap`. This turns that back
//! into the class it was, for what TypeScript and esbuild write, and for the public fields of
//! Babel and SWC. Such a class can be a struct, and private fields need no `WeakMap`.
//!
//! What doesn't look exactly like the output of those compilers stays as it is.

use oxc_allocator::{Allocator, ArenaVec, GetAllocator as _, TakeIn as _};
use oxc_ast::{
    ast::{
        Argument, AssignmentTarget, BindingPattern, CallExpression, Class, ClassElement,
        Declaration, ExportDefaultDeclarationKind, Expression, Function, FunctionBody,
        FunctionType, IdentifierReference, MethodDefinitionKind, MethodDefinitionType, NewTarget,
        ObjectExpression, ObjectPropertyKind, PrivateIdentifier, Program, PropertyDefinition,
        PropertyDefinitionType, PropertyKey, SimpleAssignmentTarget, Statement, ThisExpression,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::Scoping;
use oxc_span::{GetSpan as _, SPAN, Span};
use oxc_str::Ident;
use oxc_syntax::{
    identifier::is_identifier_name,
    operator::{AssignmentOperator, UnaryOperator},
    scope::{ScopeFlags, ScopeId},
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

/// What a function without a name is called that such a field starts with, if not like the field.
pub fn function_name(field: &PropertyDefinition<'_>) -> Option<&'static str> {
    // Nothing is `override` or optional without its types.
    if field.r#override {
        Some("value")
    } else {
        field.optional.then_some("")
    }
}

/// Turns what stands for fields back into fields.
pub fn restore<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let mentions = |name| program.source_text.contains(name);
    let has_any = mentions("defineProperty")
        || mentions("__publicField")
        || mentions("__privateAdd")
        || mentions("_define_property")
        || mentions("__classPrivateField");
    // Code in strings could use the variables that go away.
    if !has_any || !mentions("class") || mentions("eval(") {
        return;
    }
    let scoping = trioxide_js::rebuild_scoping(program);
    let mut finder = Finder {
        scoping: &scoping,
        plans: FxHashMap::default(),
        names: Vec::new(),
        members: FxHashMap::default(),
        aliases: FxHashMap::default(),
    };
    finder.visit_program(program);
    if finder.plans.is_empty() {
        return;
    }
    let Finder {
        plans,
        members,
        aliases,
        ..
    } = finder;
    let mut restorer = Restorer {
        ast: AstBuilder::from_program(allocator, program),
        scoping: &scoping,
        plans,
        members,
        aliases,
    };
    restorer.visit_program(program);
}

/// What a variable of the compiler stands for.
#[derive(Debug, Clone)]
struct Member {
    name: String,
    /// `None` for a field.
    kind: Option<MethodDefinitionKind>,
    is_static: bool,
    /// Whether it is the `WeakSet` of the instances that have the methods. It has the name of one.
    is_set: bool,
}

/// What becomes of a part of the statements after a class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Keep,
    Drop,
    /// It becomes a member of the class.
    Move,
}

/// What to do about a class.
#[derive(Debug, Default)]
struct Plan {
    /// For each statement after it, up to the next class, what becomes of its parts.
    after: Vec<Vec<Action>>,
}

/// Something that a variable without a value gets after the class.
#[derive(Clone, Copy)]
enum Value<'e, 'a> {
    /// `new WeakMap()`.
    Map,
    /// `new WeakSet()`.
    Set,
    Function(&'e Function<'a>),
    /// `{ value: … }`, for a private static field.
    Static(&'e Expression<'a>),
    /// The class itself.
    Class,
}

/// How an expression uses a private member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    Write,
    /// `#name in object`.
    Has,
    /// `__privateWrapper(object, name)._`, which can be read and written.
    Place,
}

/// A call of a helper that uses a private member.
#[derive(Debug, Clone, Copy)]
struct Use {
    access: Access,
    /// The argument that has the object.
    object: usize,
    /// The argument that has the new value.
    value: usize,
    /// The variable for the member.
    member: SymbolId,
    kind: Option<MethodDefinitionKind>,
    /// The `WeakSet`, for methods.
    brand: Option<SymbolId>,
}

/// A statement that defines a field, or adds an instance to a `WeakSet`.
#[derive(Clone, Copy)]
struct Definition<'e, 'a> {
    /// The class, or `None` for `this`.
    class: Option<SymbolId>,
    key: Key<'e>,
    value: Option<&'e Expression<'a>>,
    /// Whether a function without a name gets the name `value`.
    is_descriptor: bool,
}

#[derive(Debug, Clone, Copy)]
enum Key<'e> {
    Public(&'e str),
    Private(SymbolId),
}

fn symbol_of(scoping: &Scoping, it: &IdentifierReference<'_>) -> Option<SymbolId> {
    scoping.get_reference(it.reference_id.get()?).symbol_id()
}

fn identifier(scoping: &Scoping, it: &Expression<'_>) -> Option<SymbolId> {
    match it {
        Expression::Identifier(it) => symbol_of(scoping, it),
        _ => None,
    }
}

fn argument<'e, 'a>(call: &'e CallExpression<'a>, at: usize) -> Option<&'e Expression<'a>> {
    call.arguments.get(at)?.as_expression()
}

/// The name of a helper that a call calls. Bundlers add numbers to names that they have twice.
fn helper<'e>(scoping: &Scoping, call: &'e CallExpression<'_>) -> Option<&'e str> {
    let callee = match &call.callee {
        // `(0, tslib_1.__helper)(…)`.
        Expression::SequenceExpression(it) => it.expressions.last()?,
        callee => callee,
    };
    let name = match callee {
        // Helpers are variables, functions or imports.
        Expression::Identifier(it) => {
            symbol_of(scoping, it)?;
            it.name.as_str()
        }
        Expression::StaticMemberExpression(it) => it.property.name.as_str(),
        _ => return None,
    };
    let is_plain = !call.optional && !call.arguments.iter().any(Argument::is_spread);
    (is_plain && name.starts_with('_'))
        .then(|| name.trim_end_matches(|it: char| it.is_ascii_digit() || it == '$'))
}

fn is_true(it: &Expression<'_>) -> bool {
    match it {
        Expression::BooleanLiteral(it) => it.value,
        Expression::UnaryExpression(it) => {
            it.operator == UnaryOperator::LogicalNot
                && matches!(&it.argument, Expression::NumericLiteral(it) if it.value == 0.0)
        }
        _ => false,
    }
}

/// The value in the descriptor of a property like the ones that fields make.
fn described<'e, 'a>(it: &'e ObjectExpression<'a>) -> Option<&'e Expression<'a>> {
    let mut value = None;
    let mut flags = FxHashSet::default();
    for property in &it.properties {
        let ObjectPropertyKind::ObjectProperty(it) = property else {
            return None;
        };
        let PropertyKey::StaticIdentifier(key) = &it.key else {
            return None;
        };
        match key.name.as_str() {
            "value" => value = Some(&it.value),
            name @ ("enumerable" | "configurable" | "writable") if is_true(&it.value) => {
                flags.insert(name);
            }
            _ => return None,
        }
    }
    (flags.len() == 3 && it.properties.len() == 4).then_some(value)?
}

/// The same place in an expression for which [`definition`] found a value.
fn value_mut<'e, 'a>(it: &'e mut Expression<'a>) -> Option<&'e mut Expression<'a>> {
    let object = match it {
        Expression::AssignmentExpression(it) => match &mut it.right {
            Expression::ObjectExpression(it) => it,
            _ => return None,
        },
        Expression::CallExpression(call) => {
            let is_set = matches!(&call.callee, Expression::StaticMemberExpression(it) if it.property.name == "set");
            let at = if is_set { 1 } else { 2 };
            let is_object = matches!(&call.callee, Expression::StaticMemberExpression(it) if it.property.name == "defineProperty");
            let argument = call.arguments.get_mut(at)?;
            if !is_object {
                return argument.as_expression_mut();
            }
            let Argument::ObjectExpression(it) = argument else {
                return None;
            };
            it
        }
        _ => return None,
    };
    object.properties.iter_mut().find_map(|it| match it {
        ObjectPropertyKind::ObjectProperty(it)
            if matches!(&it.key, PropertyKey::StaticIdentifier(key) if key.name == "value") =>
        {
            Some(&mut it.value)
        }
        _ => None,
    })
}

/// The field that an expression defines.
fn definition<'e, 'a>(scoping: &Scoping, it: &'e Expression<'a>) -> Option<Definition<'e, 'a>> {
    let Expression::CallExpression(call) = it else {
        return None;
    };
    let target = |at| match argument(call, at)? {
        Expression::ThisExpression(_) => Some(None),
        it => Some(Some(identifier(scoping, it)?)),
    };
    let public = |at| match argument(call, at)? {
        Expression::StringLiteral(it) => {
            let name = it.value.as_str()?;
            (!matches!(name, "constructor" | "__proto__" | "prototype")).then_some(name)
        }
        _ => None,
    };
    if let Expression::StaticMemberExpression(callee) = &call.callee {
        if call.optional || callee.optional {
            return None;
        }
        let Expression::Identifier(object) = &callee.object else {
            return None;
        };
        let owner = symbol_of(scoping, object);
        return match (callee.property.name.as_str(), owner, &call.arguments[..]) {
            ("defineProperty", None, [_, _, Argument::ObjectExpression(it)])
                if object.name == "Object" =>
            {
                Some(Definition {
                    class: target(0)?,
                    key: Key::Public(public(1)?),
                    value: Some(described(it)?),
                    is_descriptor: true,
                })
            }
            ("set", Some(owner), [Argument::ThisExpression(_), _]) => Some(Definition {
                class: None,
                key: Key::Private(owner),
                value: Some(argument(call, 1)?),
                is_descriptor: false,
            }),
            ("add", Some(owner), [Argument::ThisExpression(_)]) => Some(Definition {
                class: None,
                key: Key::Private(owner),
                value: None,
                is_descriptor: false,
            }),
            _ => None,
        };
    }
    let key = match (helper(scoping, call)?, call.arguments.len()) {
        ("__publicField", 2 | 3) | ("_defineProperty" | "_define_property", 3) => {
            Key::Public(public(1)?)
        }
        ("__privateAdd", 2 | 3) => Key::Private(identifier(scoping, argument(call, 1)?)?),
        _ => return None,
    };
    Some(Definition {
        class: target(0)?,
        key,
        value: argument(call, 2),
        is_descriptor: false,
    })
}

/// The private member that a call uses.
fn private_use(scoping: &Scoping, call: &CallExpression<'_>) -> Option<Use> {
    let name = helper(scoping, call)?;
    let symbol = |at| identifier(scoping, argument(call, at)?);
    let field = |access, member| Use {
        access,
        object: 0,
        value: 2,
        member,
        kind: None,
        brand: None,
    };
    let has = || {
        Some(Use {
            object: 1,
            ..field(Access::Has, symbol(0)?)
        })
    };
    let count = call.arguments.len();
    Some(match name {
        "__classPrivateFieldGet" | "__classPrivateFieldSet" => {
            let is_write = name.ends_with("Set");
            let (access, at) = if is_write {
                (Access::Write, 3)
            } else {
                (Access::Read, 2)
            };
            let Expression::StringLiteral(kind) = argument(call, at)? else {
                return None;
            };
            let kind = match (kind.value.as_str()?, is_write) {
                ("f", _) => None,
                ("m", false) => Some(MethodDefinitionKind::Method),
                ("a", false) => Some(MethodDefinitionKind::Get),
                ("a", true) => Some(MethodDefinitionKind::Set),
                _ => return None,
            };
            match (kind, count - at) {
                (None, 1) => field(access, symbol(1)?),
                (_, 2) => Use {
                    kind,
                    brand: Some(symbol(1)?),
                    ..field(access, symbol(at + 1)?)
                },
                _ => return None,
            }
        }
        "__classPrivateFieldIn" | "__privateIn" if count == 2 => has()?,
        "__privateGet" if count == 2 => field(Access::Read, symbol(1)?),
        "__privateSet" if count == 3 => field(Access::Write, symbol(1)?),
        "__privateWrapper" if count == 2 => field(Access::Place, symbol(1)?),
        "__privateGet" | "__privateMethod" if count == 3 => Use {
            kind: Some(if name == "__privateGet" {
                MethodDefinitionKind::Get
            } else {
                MethodDefinitionKind::Method
            }),
            brand: Some(symbol(1)?),
            ..field(Access::Read, symbol(2)?)
        },
        "__privateSet" if count == 4 => Use {
            kind: Some(MethodDefinitionKind::Set),
            brand: Some(symbol(1)?),
            ..field(Access::Write, symbol(3)?)
        },
        _ => return None,
    })
}

/// The class that a statement declares, if it has a name.
fn declared<'e, 'a>(it: &'e Statement<'a>) -> Option<&'e Class<'a>> {
    let class = match it {
        Statement::ClassDeclaration(it) => it,
        Statement::ExportDeclaration(it) => match &it.declaration {
            Declaration::ClassDeclaration(it) => it,
            _ => return None,
        },
        Statement::ExportDefaultDeclaration(it) => match &it.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(it) => it,
            _ => return None,
        },
        _ => return None,
    };
    (class.id.is_some() && class.decorators.is_empty()).then_some(class)
}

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

fn class_symbol(it: &Class<'_>) -> Option<SymbolId> {
    it.id.as_ref()?.symbol_id.get()
}

/// The expressions that a statement evaluates one after the other.
fn parts<'e, 'a>(it: &'e Statement<'a>) -> &'e [Expression<'a>] {
    let Statement::ExpressionStatement(it) = it else {
        return &[];
    };
    match &it.expression {
        Expression::SequenceExpression(it) => &it.expressions,
        expression => std::slice::from_ref(expression),
    }
}

/// The variable that an expression assigns, and what.
fn assigned<'e, 'a>(
    scoping: &Scoping,
    it: &'e Expression<'a>,
) -> Option<(SymbolId, &'e Expression<'a>)> {
    match it {
        Expression::AssignmentExpression(it) if it.operator == AssignmentOperator::Assign => {
            match &it.left {
                AssignmentTarget::AssignmentTargetIdentifier(id) => {
                    Some((symbol_of(scoping, id)?, &it.right))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn constructor<'e, 'a>(class: &'e Class<'a>) -> Option<&'e Function<'a>> {
    class.body.body.iter().find_map(|it| match it {
        ClassElement::MethodDefinition(it) if it.kind.is_constructor() => Some(&*it.value),
        _ => None,
    })
}

fn is_anonymous(it: &Expression<'_>) -> bool {
    match it {
        Expression::ArrowFunctionExpression(_) => true,
        Expression::FunctionExpression(it) => it.id.is_none(),
        Expression::ClassExpression(it) => it.id.is_none(),
        _ => false,
    }
}

/// Whether evaluating something early makes no difference.
fn is_inert(it: &Expression<'_>) -> bool {
    match it {
        Expression::ArrayExpression(it) => it.elements.is_empty(),
        Expression::ObjectExpression(it) => it.properties.is_empty(),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
        it => it.is_literal() || is_undefined(it),
    }
}

fn is_super(it: &Statement<'_>) -> bool {
    matches!(it, Statement::ExpressionStatement(it)
        if matches!(&it.expression, Expression::CallExpression(it) if matches!(it.callee, Expression::Super(_))))
}

/// Finds out whether an expression needs the function that it is in.
struct Free<'s> {
    scoping: &'s Scoping,
    /// The scope of the constructor.
    scope: Option<ScopeId>,
    /// Whether `this` counts.
    is_static: bool,
    depth: usize,
    is_found: bool,
}

impl<'a> Visit<'a> for Free<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.is_found |= match symbol_of(self.scoping, it) {
            Some(symbol) => Some(self.scoping.symbol_scope_id(symbol)) == self.scope,
            None => self.depth == 0 && it.name == "arguments",
        };
    }

    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.is_found |= self.is_static && self.depth == 0;
    }

    fn visit_new_target(&mut self, _: &NewTarget) {
        self.is_found |= self.depth == 0;
    }

    fn visit_await_expression(&mut self, it: &oxc_ast::ast::AwaitExpression<'a>) {
        self.is_found |= self.is_static;
        walk::walk_await_expression(self, it);
    }

    fn visit_yield_expression(&mut self, it: &oxc_ast::ast::YieldExpression<'a>) {
        self.is_found |= self.is_static;
        walk::walk_yield_expression(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.depth += 1;
        walk::walk_function(self, it, flags);
        self.depth -= 1;
    }
}

/// Whether an initialiser can move out of the constructor, or into the class if `scope` is `None`.
fn can_move(scoping: &Scoping, scope: Option<ScopeId>, it: &Expression<'_>) -> bool {
    let mut free = Free {
        scoping,
        scope,
        is_static: scope.is_none(),
        depth: 0,
        is_found: false,
    };
    free.visit_expression(it);
    !free.is_found
}

/// Where the fields of a class are at the start of its constructor.
fn first_field(class: &Class<'_>, constructor: &Function<'_>) -> Option<usize> {
    struct Supers(usize);

    impl<'a> Visit<'a> for Supers {
        fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
            self.0 += usize::from(matches!(it.callee, Expression::Super(_)));
            walk::walk_call_expression(self, it);
        }

        fn visit_class(&mut self, _: &Class<'a>) {}
    }

    if class.heritage.is_none() {
        return Some(0);
    }
    let mut supers = Supers(0);
    supers.visit_function(constructor, ScopeFlags::Function);
    let statements = &constructor.body.as_ref()?.statements;
    let at = statements.iter().position(is_super)?;
    (supers.0 == 1).then_some(at + 1)
}

/// Whether a statement only declares variables without a value.
fn is_blank(it: &Statement<'_>) -> bool {
    matches!(it, Statement::VariableDeclaration(it)
        if it.kind.is_var() && it.declarations.iter().all(|it| it.init.is_none()))
}

/// Finds the classes to change.
struct Finder<'s> {
    scoping: &'s Scoping,
    plans: FxHashMap<SymbolId, Plan>,
    /// The private names in use, with the classes that have them.
    names: Vec<(Span, String)>,
    members: FxHashMap<SymbolId, Member>,
    /// The variables that stand for a class, and its name.
    aliases: FxHashMap<SymbolId, String>,
}

/// Counts the uses of private members that have the form of a compiler's.
struct Uses<'s> {
    scoping: &'s Scoping,
    counts: FxHashMap<SymbolId, usize>,
    kinds: FxHashMap<SymbolId, Option<MethodDefinitionKind>>,
    /// Each method with its `WeakSet`.
    brands: FxHashSet<(SymbolId, SymbolId)>,
    /// Those that are used in a way that has no other form.
    odd: FxHashSet<SymbolId>,
}

impl Uses<'_> {
    fn count(&mut self, symbol: SymbolId) {
        *self.counts.entry(symbol).or_default() += 1;
    }
}

impl<'a> Visit<'a> for Uses<'_> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Some(found) = private_use(self.scoping, it) {
            self.count(found.member);
            if let Some(brand) = found.brand {
                self.count(brand);
                self.brands.insert((brand, found.member));
            }
            if found.access != Access::Has {
                let kind = *self.kinds.entry(found.member).or_insert(found.kind);
                if kind != found.kind {
                    self.odd.insert(found.member);
                }
            }
        }
        walk::walk_call_expression(self, it);
    }
}

impl Finder<'_> {
    fn references(&self, symbol: SymbolId) -> usize {
        self.scoping.get_resolved_reference_ids(symbol).len()
    }

    /// The variables that a list of statements declares without a value.
    fn blanks(statements: &[Statement<'_>]) -> FxHashSet<SymbolId> {
        let mut blanks = FxHashSet::default();
        for statement in statements {
            if let Statement::VariableDeclaration(it) = statement
                && !it.kind.is_const()
            {
                blanks.extend(it.declarations.iter().filter_map(|it| match &it.id {
                    BindingPattern::BindingIdentifier(id) if it.init.is_none() => {
                        id.symbol_id.get()
                    }
                    _ => None,
                }));
            }
        }
        blanks
    }

    fn visit_list(&mut self, statements: &[Statement<'_>]) {
        let mut blanks = None;
        for (at, statement) in statements.iter().enumerate() {
            let Some(class) = declared(statement) else {
                continue;
            };
            let blanks = blanks.get_or_insert_with(|| Self::blanks(statements));
            let after = &statements[at + 1..];
            let next = after.iter().position(|it| declared(it).is_some());
            self.find(class, &after[..next.unwrap_or(after.len())], blanks);
        }
    }

    fn value<'e, 'a>(
        &self,
        class: SymbolId,
        it: &'e Expression<'a>,
        blanks: &FxHashSet<SymbolId>,
    ) -> Option<(SymbolId, Value<'e, 'a>)> {
        let (symbol, value) = assigned(self.scoping, it)?;
        let mutations = self.scoping.get_resolved_references(symbol);
        if !blanks.contains(&symbol) || mutations.filter(|it| it.is_write()).count() != 1 {
            return None;
        }
        let value = match value {
            Expression::NewExpression(it) if it.arguments.is_empty() => match &it.callee {
                Expression::Identifier(id) if symbol_of(self.scoping, id).is_none() => {
                    match id.name.as_str() {
                        "WeakMap" => Value::Map,
                        "WeakSet" => Value::Set,
                        _ => return None,
                    }
                }
                _ => return None,
            },
            Expression::FunctionExpression(it) => Value::Function(it),
            Expression::ObjectExpression(it) => match &it.properties[..] {
                [ObjectPropertyKind::ObjectProperty(it)] if matches!(&it.key, PropertyKey::StaticIdentifier(key) if key.name == "value") => {
                    Value::Static(&it.value)
                }
                _ => return None,
            },
            it if identifier(self.scoping, it) == Some(class) => Value::Class,
            _ => return None,
        };
        Some((symbol, value))
    }

    /// Decides what to do about a class, which `after` follows.
    fn find(&mut self, class: &Class<'_>, after: &[Statement<'_>], blanks: &FxHashSet<SymbolId>) {
        let Some((id, own)) = class.id.as_ref().zip(class_symbol(class)) else {
            return;
        };
        if self.scoping.symbol_is_mutated(own) {
            return;
        }
        let mut values: Vec<(SymbolId, Value<'_, '_>)> = Vec::new();
        for part in after.iter().flat_map(parts) {
            values.extend(self.value(own, part, blanks));
        }
        let is_only_name = {
            let mut names = self.scoping.symbol_names();
            names.by_ref().filter(|it| *it == id.name.as_str()).count() == 1
        };
        let aliases: FxHashSet<SymbolId> = values
            .iter()
            .filter(|(_, value)| is_only_name && matches!(value, Value::Class))
            .map(|(symbol, _)| *symbol)
            .collect();
        let own_symbols = |it: SymbolId| it == own || aliases.contains(&it);

        let mut uses = Uses {
            scoping: self.scoping,
            counts: FxHashMap::default(),
            kinds: FxHashMap::default(),
            brands: FxHashSet::default(),
            odd: FxHashSet::default(),
        };
        uses.visit_class(class);
        for (symbol, value) in &values {
            uses.count(*symbol);
            match value {
                Value::Function(it) => uses.visit_function(it, ScopeFlags::Function),
                Value::Static(it) => uses.visit_expression(it),
                _ => {}
            }
        }
        // Where the constructor gives instances their fields and methods.
        let statements = constructor(class).and_then(|it| it.body.as_ref());
        let statements = statements.map_or(&[][..], |it| &it.statements);
        let mut given: FxHashMap<SymbolId, bool> = FxHashMap::default();
        for statement in statements {
            if let [part] = parts(statement)
                && let Some(Definition {
                    class: None,
                    key: Key::Private(symbol),
                    ..
                }) = definition(self.scoping, part)
            {
                uses.count(symbol);
                if given.insert(symbol, false).is_some() {
                    uses.odd.insert(symbol);
                }
            }
        }
        let actions = self.actions(own, after, &aliases, &values, &mut given, &mut uses);

        let inner = |value: &Value<'_, '_>| match value {
            Value::Function(it) => it.id.as_ref().and_then(|it| it.symbol_id.get()),
            _ => None,
        };
        // A function that has a name uses itself by that.
        for (symbol, value) in &values {
            let Some(inner) = inner(value) else { continue };
            let count = uses.counts.remove(&inner).unwrap_or_default();
            if count != self.references(inner) {
                uses.odd.insert(*symbol);
            }
            if let Some(kind) = uses.kinds.remove(&inner)
                && *uses.kinds.entry(*symbol).or_insert(kind) != kind
            {
                uses.odd.insert(*symbol);
            }
            let brands: Vec<_> = uses.brands.iter().copied().collect();
            for (brand, member) in brands {
                if member == inner {
                    uses.brands.remove(&(brand, member));
                    uses.brands.insert((brand, *symbol));
                }
            }
        }
        let mut accepted: FxHashMap<SymbolId, Member> = FxHashMap::default();
        for (symbol, value) in &values {
            let count = uses.counts.get(symbol).copied().unwrap_or_default();
            if uses.odd.contains(symbol) || count != self.references(*symbol) {
                continue;
            }
            let kind = uses.kinds.get(symbol).copied().flatten();
            let (kind, is_static) = match value {
                Value::Map if kind.is_none() && given.contains_key(symbol) => (None, given[symbol]),
                Value::Set if given.contains_key(symbol) => (None, given[symbol]),
                Value::Function(it)
                    if !it.params.items.is_empty() || kind != Some(MethodDefinitionKind::Set) =>
                {
                    let mut brands = uses.brands.iter().filter(|(_, member)| member == symbol);
                    let is_static = brands.next().is_some_and(|(brand, _)| {
                        own_symbols(*brand) || given.get(brand).copied().unwrap_or_default()
                    });
                    (
                        Some(kind.unwrap_or(MethodDefinitionKind::Method)),
                        is_static,
                    )
                }
                Value::Static(_) if kind.is_none() && actions.moved.contains(symbol) => {
                    (None, true)
                }
                _ => continue,
            };
            let name = String::new();
            accepted.insert(
                *symbol,
                Member {
                    name,
                    kind,
                    is_static,
                    is_set: matches!(value, Value::Set),
                },
            );
        }
        // A method needs its `WeakSet` and the other way around.
        loop {
            let before = accepted.len();
            for (brand, member) in &uses.brands {
                let is_known = own_symbols(*brand) || accepted.contains_key(brand);
                if !is_known || !accepted.contains_key(member) {
                    accepted.remove(brand);
                    accepted.remove(member);
                }
            }
            if accepted.len() == before {
                break;
            }
        }
        // `#name in object` needs a name, which only a method can give for a `WeakSet`.
        let mut symbols: Vec<SymbolId> = accepted.keys().copied().collect();
        symbols.sort_unstable();
        for symbol in symbols {
            if accepted[&symbol].is_set {
                continue;
            }
            let name = self.private_name(class, symbol, &accepted);
            if let Some(member) = accepted.get_mut(&symbol) {
                member.name = name;
            }
        }
        for (symbol, _) in &values {
            if accepted.get(symbol).is_some_and(|it| it.is_set) {
                let method = uses.brands.iter().find(|(brand, _)| brand == symbol);
                let name = method.and_then(|(_, method)| Some(accepted.get(method)?.name.clone()));
                if let (Some(name), Some(member)) = (name, accepted.get_mut(symbol)) {
                    member.name = name;
                }
            }
        }
        let mut inners = Vec::new();
        for (symbol, value) in &values {
            if let (Some(inner), Some(member)) = (inner(value), accepted.get(symbol)) {
                inners.push((inner, member.clone()));
            }
        }

        let kept = |it: &Expression<'_>| {
            let symbol = assigned(self.scoping, it).map(|it| it.0);
            let symbol = symbol.or_else(|| match definition(self.scoping, it)?.key {
                Key::Private(symbol) => Some(symbol),
                Key::Public(_) => None,
            });
            symbol.is_some_and(|it| !accepted.contains_key(&it) && !aliases.contains(&it))
        };
        let mut after_actions = actions.all;
        for (statement, actions) in after.iter().zip(&mut after_actions) {
            for (part, action) in parts(statement).iter().zip(actions) {
                if kept(part) {
                    *action = Action::Keep;
                } else if *action == Action::Keep
                    && self.value(own, part, blanks).is_some_and(|(it, value)| {
                        accepted.contains_key(&it) && matches!(value, Value::Function(_))
                    })
                {
                    *action = Action::Move;
                }
            }
        }
        for symbol in aliases {
            self.aliases.insert(symbol, id.name.to_string());
        }
        self.members.extend(accepted);
        self.members.extend(inners);
        self.plans.insert(
            own,
            Plan {
                after: after_actions,
            },
        );
    }

    /// What can become of what follows a class.
    fn actions(
        &self,
        own: SymbolId,
        after: &[Statement<'_>],
        aliases: &FxHashSet<SymbolId>,
        values: &[(SymbolId, Value<'_, '_>)],
        given: &mut FxHashMap<SymbolId, bool>,
        uses: &mut Uses<'_>,
    ) -> Actions {
        let mut all = Vec::new();
        let mut moved = FxHashSet::default();
        // Whether static fields can still move into the class without going past anything.
        let mut is_next = true;
        let can_move = |it: Option<&Expression<'_>>| {
            it.is_none_or(|it| !is_anonymous(it) && can_move(self.scoping, None, it))
        };
        for statement in after {
            let mut actions = Vec::new();
            is_next &= matches!(statement, Statement::ExpressionStatement(_));
            for part in parts(statement) {
                let assigned = assigned(self.scoping, part).map(|it| it.0);
                let value = assigned.and_then(|it| values.iter().find(|(symbol, _)| *symbol == it));
                let action = match value {
                    Some((symbol, Value::Static(value))) => {
                        if is_next && can_move(Some(value)) {
                            moved.insert(*symbol);
                            Action::Move
                        } else {
                            is_next = false;
                            Action::Keep
                        }
                    }
                    Some((_, Value::Function(_))) => Action::Move,
                    Some((symbol, Value::Class)) if !aliases.contains(symbol) => {
                        is_next = false;
                        Action::Keep
                    }
                    Some(_) => Action::Drop,
                    None => match definition(self.scoping, part) {
                        Some(it)
                            if it
                                .class
                                .is_some_and(|it| it == own || aliases.contains(&it)) =>
                        {
                            let is_moved = is_next && can_move(it.value);
                            is_next &= is_moved;
                            if let Key::Private(symbol) = it.key
                                && is_moved
                            {
                                uses.count(symbol);
                                if let Some(it) = it.value {
                                    uses.visit_expression(it);
                                }
                                if given.insert(symbol, true).is_some() {
                                    uses.odd.insert(symbol);
                                }
                            }
                            if is_moved { Action::Move } else { Action::Keep }
                        }
                        _ => {
                            is_next &= self.does_nothing(part);
                            Action::Keep
                        }
                    },
                };
                actions.push(action);
            }
            all.push(actions);
        }
        Actions { all, moved }
    }

    /// Whether static fields may go past this: `_a = Symbol.toStringTag`, `exports.C = C`.
    fn does_nothing(&self, it: &Expression<'_>) -> bool {
        let is =
            |it: &Expression<'_>, name| matches!(it, Expression::Identifier(it) if it.name == name);
        if let Some((_, Expression::StaticMemberExpression(it))) = assigned(self.scoping, it) {
            return is(&it.object, "Symbol");
        }
        matches!(it, Expression::AssignmentExpression(it)
            if it.operator == AssignmentOperator::Assign
                && matches!(it.right, Expression::Identifier(_))
                && matches!(&it.left, AssignmentTarget::StaticMemberExpression(it) if is(&it.object, "exports")))
    }

    /// A private name for a variable, which no class around or in this one has.
    fn private_name(
        &mut self,
        class: &Class<'_>,
        symbol: SymbolId,
        accepted: &FxHashMap<SymbolId, Member>,
    ) -> String {
        let variable = self.scoping.symbol_name(symbol);
        let member = &accepted[&symbol];
        let prefix = class.id.as_ref().map(|it| format!("_{}_", it.name));
        let name = prefix.and_then(|it| variable.strip_prefix(&it));
        let name = name.unwrap_or_else(|| variable.trim_start_matches('_'));
        let suffix = match member.kind {
            Some(MethodDefinitionKind::Get) => "_get",
            Some(MethodDefinitionKind::Set) => "_set",
            Some(_) => "_fn",
            None => "",
        };
        let name = name.strip_suffix(suffix).unwrap_or(name);
        let mut name = if is_identifier_name(name) && name != "constructor" {
            name.to_owned()
        } else {
            format!("_{name}")
        };
        let is_accessor = |it: Option<MethodDefinitionKind>| {
            matches!(
                it,
                Some(MethodDefinitionKind::Get | MethodDefinitionKind::Set)
            )
        };
        // Both accessors of a property have the same name.
        let is_pair = accepted.values().any(|it| {
            it.name == name
                && it.is_static == member.is_static
                && is_accessor(it.kind)
                && is_accessor(member.kind)
                && it.kind != member.kind
        });
        if is_pair {
            return name;
        }
        let is_near =
            |it: &Span| it.contains_inclusive(class.span) || class.span.contains_inclusive(*it);
        while self
            .names
            .iter()
            .any(|(span, it)| *it == name && is_near(span))
        {
            name.push('_');
        }
        self.names.push((class.span, name.clone()));
        name
    }
}

struct Actions {
    all: Vec<Vec<Action>>,
    /// The private static fields that can move.
    moved: FxHashSet<SymbolId>,
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_program(&mut self, it: &Program<'a>) {
        // Names that the program has itself come first.
        let mut names = Names::default();
        names.visit_program(it);
        self.names = names.found;
        self.visit_list(&it.body);
        walk::walk_program(self, it);
    }

    fn visit_function_body(&mut self, it: &FunctionBody<'a>) {
        self.visit_list(&it.statements);
        walk::walk_function_body(self, it);
    }
}

/// Finds the private names in a program.
#[derive(Default)]
struct Names {
    classes: Vec<Span>,
    found: Vec<(Span, String)>,
}

impl<'a> Visit<'a> for Names {
    fn visit_class(&mut self, it: &Class<'a>) {
        self.classes.push(it.span);
        walk::walk_class(self, it);
        self.classes.pop();
    }

    fn visit_private_identifier(&mut self, it: &PrivateIdentifier<'a>) {
        if let Some(class) = self.classes.last() {
            self.found.push((*class, it.name.to_string()));
        }
    }
}

struct Restorer<'s, 'a> {
    ast: AstBuilder<'a>,
    scoping: &'s Scoping,
    plans: FxHashMap<SymbolId, Plan>,
    members: FxHashMap<SymbolId, Member>,
    aliases: FxHashMap<SymbolId, String>,
}

impl<'a> Restorer<'_, 'a> {
    fn name(&self, name: &str) -> Ident<'a> {
        Ident::from_str_in(name, &self.ast)
    }

    fn private(&self, name: &str) -> PrivateIdentifier<'a> {
        PrivateIdentifier::new(SPAN, self.name(name), &self.ast)
    }

    fn argument(&self, call: &mut CallExpression<'a>, at: usize) -> Option<Expression<'a>> {
        let argument = call.arguments.get_mut(at)?.as_expression_mut()?;
        Some(argument.take_in(&self.ast))
    }

    fn found(&self, it: &Expression<'a>) -> Option<Use> {
        let Expression::CallExpression(call) = it else {
            return None;
        };
        let found = private_use(self.scoping, call)?;
        self.members.contains_key(&found.member).then_some(found)
    }

    fn references(&self, symbol: SymbolId) -> usize {
        self.scoping.get_resolved_reference_ids(symbol).len()
    }

    /// Whether two expressions are the same variable or `this`.
    fn is_same(&self, one: &Expression<'_>, other: &Expression<'_>) -> bool {
        match (one, other) {
            (Expression::ThisExpression(_), Expression::ThisExpression(_)) => true,
            (one, other) => {
                let one = identifier(self.scoping, one);
                one.is_some() && one == identifier(self.scoping, other)
            }
        }
    }

    /// The method call that `helper(object, set, "m", method).call(object, …)` stands for.
    fn method_call(&self, it: &mut Expression<'a>) -> Option<()> {
        let Expression::CallExpression(call) = it else {
            return None;
        };
        let call = &mut **call;
        let Expression::StaticMemberExpression(callee) = &mut call.callee else {
            return None;
        };
        if callee.property.name != "call" || callee.optional || call.optional {
            return None;
        }
        let found = self.found(&callee.object)?;
        let Expression::CallExpression(getter) = &mut callee.object else {
            return None;
        };
        if found.kind != Some(MethodDefinitionKind::Method) {
            return None;
        }
        let receiver = call.arguments.first()?.as_expression()?;
        let object = argument(getter, found.object)?;
        let object = if self.is_same(object, receiver) {
            self.argument(getter, found.object)?
        } else {
            // `helper((_a = object), set, "m", method).call(_a, …)`.
            let (variable, _) = assigned(self.scoping, object)?;
            let is_temporary = identifier(self.scoping, receiver) == Some(variable)
                && self.references(variable) == 2;
            let Some(Argument::AssignmentExpression(it)) = getter.arguments.get_mut(found.object)
            else {
                return None;
            };
            if !is_temporary {
                return None;
            }
            it.right.take_in(&self.ast)
        };
        let field = self.private(&self.members[&found.member].name);
        call.callee =
            Expression::new_private_field_expression(call.span, object, field, false, &self.ast);
        call.arguments.remove(0);
        Some(())
    }

    /// Whether a value is `(_a = object.#name, _a++, _a)`, or with `_b = _a++` if `result` is `_b`.
    /// It can also be `(_a = object.#name, ++_a)`. It has the operator then.
    fn update(
        &self,
        found: &Use,
        call: &CallExpression<'a>,
        result: Option<SymbolId>,
    ) -> Option<oxc_syntax::operator::UpdateOperator> {
        let Expression::SequenceExpression(value) = argument(call, found.value)? else {
            return None;
        };
        let (read, update, last) = match &value.expressions[..] {
            [read, update, last] => (read, update, Some(last)),
            [read, update] if result.is_none() => (read, update, None),
            _ => return None,
        };
        let (temporary, read) = assigned(self.scoping, read)?;
        let source = self.found(read)?;
        let Expression::CallExpression(read) = read else {
            return None;
        };
        let update = match result {
            Some(result) => {
                let (symbol, update) = assigned(self.scoping, update)?;
                if symbol != result || self.references(result) != 2 {
                    return None;
                }
                update
            }
            None => update,
        };
        let Expression::UpdateExpression(update) = update else {
            return None;
        };
        let SimpleAssignmentTarget::AssignmentTargetIdentifier(target) = &update.argument else {
            return None;
        };
        let object = argument(call, found.object)?;
        let source_object = argument(read, source.object)?;
        // `helper(_c = object, name, (_a = helper(_c, name), …))`.
        let is_same_object = match assigned(self.scoping, object) {
            Some((kept, _)) => {
                identifier(self.scoping, source_object) == Some(kept) && self.references(kept) == 2
            }
            None => self.is_same(object, source_object),
        };
        let is_last = match last {
            Some(last) => identifier(self.scoping, last) == Some(temporary),
            None => update.prefix,
        };
        let is_same = found.access == Access::Write
            && found.kind.is_none()
            && source.member == found.member
            && source.access == Access::Read
            && is_same_object
            && is_last
            && symbol_of(self.scoping, target) == Some(temporary)
            && self.references(temporary) == 2 + usize::from(last.is_some())
            && (result.is_none() || !update.prefix);
        is_same.then_some(update.operator)
    }

    /// `object.#name++` or `++object.#name` for what stands for them.
    fn updated(&self, it: &mut Expression<'a>) -> Option<()> {
        // `(helper(object, name, (_a = …, _b = _a++, _a), "f"), _b)` has the value from before.
        let result = match &*it {
            Expression::SequenceExpression(it) => match &it.expressions[..] {
                [_, last] => Some(identifier(self.scoping, last)?),
                _ => return None,
            },
            _ => None,
        };
        let write = match &mut *it {
            Expression::SequenceExpression(it) => &mut it.expressions[0],
            it => it,
        };
        let found = self.found(write)?;
        let Expression::CallExpression(call) = write else {
            return None;
        };
        let operator = self.update(&found, call, result)?;
        let span = call.span;
        let mut object = self.argument(call, found.object)?;
        if let Expression::AssignmentExpression(it) = &mut object {
            object = it.right.take_in(&self.ast);
        }
        let field = self.private(&self.members[&found.member].name);
        let target = SimpleAssignmentTarget::new_private_field_expression(
            span, object, field, false, &self.ast,
        );
        let is_prefix = result.is_none();
        *it = Expression::new_update_expression(span, operator, is_prefix, target, &self.ast);
        Some(())
    }

    /// Replaces a call of a helper.
    fn access(&self, it: &mut Expression<'a>) -> Option<()> {
        // `__privateWrapper(object, name)._`.
        if let Expression::StaticMemberExpression(member) = it {
            let found = self.found(&member.object)?;
            if found.access != Access::Place || member.property.name != "_" {
                return None;
            }
            let Expression::CallExpression(call) = &mut member.object else {
                return None;
            };
            let object = self.argument(call, found.object)?;
            let field = self.private(&self.members[&found.member].name);
            *it = Expression::new_private_field_expression(
                member.span,
                object,
                field,
                false,
                &self.ast,
            );
            return Some(());
        }
        let found = self.found(it)?;
        let Expression::CallExpression(call) = it else {
            return None;
        };
        let span = call.span;
        let field = self.private(&self.members[&found.member].name);
        if found.access == Access::Place {
            return None;
        }
        let object = self.argument(call, found.object)?;
        *it = match found.access {
            Access::Has => Expression::new_private_in_expression(span, field, object, &self.ast),
            Access::Write => {
                let value = self.argument(call, found.value)?;
                let target = AssignmentTarget::new_private_field_expression(
                    span, object, field, false, &self.ast,
                );
                let operator = AssignmentOperator::Assign;
                Expression::new_assignment_expression(span, operator, target, value, &self.ast)
            }
            _ => Expression::new_private_field_expression(span, object, field, false, &self.ast),
        };
        Some(())
    }

    fn key(&self, key: Key<'_>) -> Option<PropertyKey<'a>> {
        Some(match key {
            Key::Public(name) if is_identifier_name(name) => {
                PropertyKey::new_static_identifier(SPAN, self.name(name), &self.ast)
            }
            Key::Public(name) => PropertyKey::from(Expression::new_string_literal(
                SPAN,
                self.name(name),
                None,
                &self.ast,
            )),
            Key::Private(symbol) => {
                let name = &self.members.get(&symbol)?.name;
                PropertyKey::new_private_identifier(SPAN, self.name(name), &self.ast)
            }
        })
    }

    fn field(
        &self,
        span: Span,
        key: PropertyKey<'a>,
        value: Option<Expression<'a>>,
        is_static: bool,
        name: Option<&str>,
    ) -> ClassElement<'a> {
        ClassElement::new_property_definition(
            span,
            PropertyDefinitionType::PropertyDefinition,
            ArenaVec::new_in(&self.ast),
            key,
            None,
            value,
            is_static,
            false,
            name == Some("value"),
            name == Some(""),
            false,
            false,
            None,
            &self.ast,
        )
    }

    /// Moves the fields that a constructor defines into the class.
    fn constructor(&self, class: &mut Class<'a>) {
        let Some(function) = constructor(class) else {
            return;
        };
        let start = first_field(class, function);
        let scope = function.scope_id.get();
        let mut fields = Vec::new();
        let mut is_first = start.is_some();
        let mut is_open = false;
        let has_heritage = class.heritage.is_some();
        let Some((at, function)) =
            class
                .body
                .body
                .iter_mut()
                .enumerate()
                .find_map(|(at, it)| match it {
                    ClassElement::MethodDefinition(it) if it.kind.is_constructor() => {
                        Some((at, &mut it.value))
                    }
                    _ => None,
                })
        else {
            return;
        };
        let has_parameters = !function.params.items.is_empty() || function.params.rest.is_some();
        let Some(body) = &mut function.body else {
            return;
        };
        let mut rest = Vec::new();
        for (index, mut statement) in body.statements.take_in(&self.ast).into_iter().enumerate() {
            if start.is_none_or(|it| index < it)
                && !matches!(parts(&statement), [it] if self.is_private(it))
            {
                rest.push(statement);
                continue;
            }
            let found = match parts(&statement) {
                [part] => definition(self.scoping, part).filter(|it| it.class.is_none()),
                _ => None,
            };
            let Some(found) = found else {
                is_first &= is_blank(&statement);
                rest.push(statement);
                continue;
            };
            let is_private = matches!(found.key, Key::Private(_));
            if matches!(found.key, Key::Private(symbol) if self.is_set(symbol)) {
                continue;
            }
            let is_function = found.value.is_some_and(is_anonymous);
            let is_free = found
                .value
                .is_none_or(|it| can_move(self.scoping, scope, it));
            is_open |= !is_free || !is_first;
            // What does nothing can go past what has to stay.
            let stays = is_open && !(is_first && is_free && found.value.is_none_or(is_inert));
            let is_kept =
                !is_private && (!is_first || (stays && is_function && found.is_descriptor));
            let key = if is_kept { None } else { self.key(found.key) };
            let Some(key) = key else {
                is_first = false;
                rest.push(statement);
                continue;
            };
            let name = is_function.then_some(if found.is_descriptor { "value" } else { "" });
            let target = match found.key {
                Key::Public(name) if is_identifier_name(name) => Ok((self.name(name), false)),
                Key::Public(name) => Err(self.name(name)),
                Key::Private(symbol) => Ok((self.name(&self.members[&symbol].name), true)),
            };
            let span = statement.span();
            let Statement::ExpressionStatement(it) = &mut statement else {
                continue;
            };
            let value = value_mut(&mut it.expression).map(|it| it.take_in(&self.ast));
            let value = value.filter(|it| !is_undefined(it));
            if !stays {
                fields.push(self.field(span, key, value, false, name));
                continue;
            }
            fields.push(self.field(span, key, None, false, None));
            let Some(value) = value else { continue };
            let this = Expression::new_this_expression(SPAN, &self.ast);
            let target = match target {
                Ok((name, true)) => AssignmentTarget::new_private_field_expression(
                    span,
                    this,
                    PrivateIdentifier::new(SPAN, name, &self.ast),
                    false,
                    &self.ast,
                ),
                Ok((name, false)) => AssignmentTarget::new_static_member_expression(
                    span,
                    this,
                    oxc_ast::ast::IdentifierName::new(SPAN, name, &self.ast),
                    false,
                    &self.ast,
                ),
                Err(name) => AssignmentTarget::new_computed_member_expression(
                    span,
                    this,
                    Expression::new_string_literal(SPAN, name, None, &self.ast),
                    false,
                    &self.ast,
                ),
            };
            it.expression = Expression::new_assignment_expression(
                span,
                AssignmentOperator::Assign,
                target,
                value,
                &self.ast,
            );
            rest.push(statement);
        }
        // What is left can be what a class without a constructor does.
        let is_default = !has_parameters
            && !fields.is_empty()
            && match &rest[..] {
                [] => !has_heritage,
                [it] => has_heritage && passes_all(self.scoping, it),
                _ => false,
            };
        body.statements = ArenaVec::from_iter_in(rest, &self.ast.allocator());
        let elements = &mut class.body.body;
        if is_default {
            elements.remove(at);
        }
        let last = elements
            .iter()
            .rposition(|it| matches!(it, ClassElement::PropertyDefinition(it) if !it.r#static));
        let place = last.map_or(0, |it| it + 1);
        for (offset, field) in fields.into_iter().enumerate() {
            elements.insert(place + offset, field);
        }
    }

    /// Whether a variable is the `WeakSet` for the methods of a class.
    fn is_set(&self, symbol: SymbolId) -> bool {
        self.members.get(&symbol).is_some_and(|it| it.is_set)
    }

    fn is_private(&self, it: &Expression<'a>) -> bool {
        matches!(
            definition(self.scoping, it),
            Some(Definition { class: None, key: Key::Private(symbol), .. })
                if self.members.contains_key(&symbol)
        )
    }

    /// Makes a member of a class of a part of what followed it.
    fn member(&self, mut it: Expression<'a>) -> Option<ClassElement<'a>> {
        let span = it.span();
        if let Some(symbol) = assigned(self.scoping, &it).map(|it| it.0) {
            let member = self.members.get(&symbol)?;
            let key = self.key(Key::Private(symbol))?;
            let Some(kind) = member.kind else {
                let value = value_mut(&mut it)?.take_in(&self.ast);
                return Some(self.field(span, key, Some(value), true, None));
            };
            let Expression::AssignmentExpression(it) = &mut it else {
                return None;
            };
            let Expression::FunctionExpression(function) = &mut it.right else {
                return None;
            };
            let mut function = function.take_in_box(&self.ast);
            function.id = None;
            function.r#type = FunctionType::FunctionExpression;
            return Some(ClassElement::new_method_definition(
                span,
                MethodDefinitionType::MethodDefinition,
                ArenaVec::new_in(&self.ast),
                key,
                function,
                kind,
                member.is_static,
                false,
                false,
                None,
                &self.ast,
            ));
        }
        let found = definition(self.scoping, &it)?;
        if let Key::Private(symbol) = found.key
            && self.is_set(symbol)
        {
            return None;
        }
        let key = self.key(found.key)?;
        let value = value_mut(&mut it).map(|it| it.take_in(&self.ast));
        Some(self.field(span, key, value, true, None))
    }

    fn restore(&mut self, statements: &mut ArenaVec<'a, Statement<'a>>) {
        let is_planned = |it: &Statement<'a>| {
            declared(it)
                .and_then(class_symbol)
                .is_some_and(|it| self.plans.contains_key(&it))
        };
        if !statements.iter().any(is_planned) {
            return;
        }
        let mut all: Vec<Statement<'a>> = Vec::new();
        // The last class, and what is left to do after it.
        let mut current = None;
        for mut statement in statements.take_in(&self.ast) {
            if let Some(symbol) = declared(&statement).and_then(class_symbol) {
                current = None;
                if let Some(plan) = self.plans.remove(&symbol) {
                    if let Some(class) = declared_mut(&mut statement) {
                        self.constructor(class);
                    }
                    current = Some((all.len(), plan.after.into_iter()));
                }
                all.push(statement);
                continue;
            }
            let actions = current.as_mut().and_then(|(_, after)| after.next());
            let actions = actions.unwrap_or_default();
            if !self.forget(&mut statement) {
                continue;
            }
            if actions.iter().all(|it| *it == Action::Keep) {
                all.push(statement);
                continue;
            }
            let Statement::ExpressionStatement(mut it) = statement else {
                all.push(statement);
                continue;
            };
            let parts = match it.expression.take_in(&self.ast) {
                Expression::SequenceExpression(it) => it.unbox().expressions,
                expression => ArenaVec::from_array_in([expression], &self.ast),
            };
            let mut rest = Vec::new();
            for (part, action) in parts.into_iter().zip(actions) {
                match action {
                    Action::Keep => rest.push(part),
                    Action::Drop => {}
                    Action::Move => {
                        let member = self.member(part);
                        let place = current.as_ref().map(|it| it.0);
                        if let Some(member) = member
                            && let Some(class) = place.and_then(|it| declared_mut(&mut all[it]))
                        {
                            class.body.body.push(member);
                        }
                    }
                }
            }
            it.expression = match rest.len() {
                0 => continue,
                1 => rest.remove(0),
                _ => Expression::new_sequence_expression(
                    it.span,
                    ArenaVec::from_iter_in(rest, &self.ast.allocator()),
                    &self.ast,
                ),
            };
            all.push(Statement::ExpressionStatement(it));
        }
        *statements = ArenaVec::from_iter_in(all, &self.ast.allocator());
    }

    /// Removes the variables that nothing needs now. Returns whether any are left.
    fn forget(&self, it: &mut Statement<'a>) -> bool {
        let Statement::VariableDeclaration(it) = it else {
            return true;
        };
        it.declarations.retain(|it| match &it.id {
            BindingPattern::BindingIdentifier(id) => id.symbol_id.get().is_none_or(|it| {
                !self.members.contains_key(&it) && !self.aliases.contains_key(&it)
            }),
            _ => true,
        });
        !it.declarations.is_empty()
    }
}

/// Whether an expression is `void 0` or `undefined`.
fn is_undefined(it: &Expression<'_>) -> bool {
    match it {
        Expression::Identifier(it) => it.name == "undefined",
        Expression::UnaryExpression(it) => {
            it.operator == UnaryOperator::Void
                && matches!(it.argument, Expression::NumericLiteral(_))
        }
        _ => false,
    }
}

/// Whether a statement is `super(...arguments);`.
fn passes_all(scoping: &Scoping, it: &Statement<'_>) -> bool {
    let [Expression::CallExpression(call)] = parts(it) else {
        return false;
    };
    let is_all = matches!(&call.arguments[..], [Argument::SpreadElement(it)]
        if matches!(&it.argument, Expression::Identifier(it)
            if it.name == "arguments" && symbol_of(scoping, it).is_none()));
    is_super(it) && is_all
}

impl<'a> VisitMut<'a> for Restorer<'_, 'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        let _ = self.method_call(it);
        if self.updated(it).is_none() {
            let _ = self.access(it);
        }
        walk_mut::walk_expression(self, it);
    }

    fn visit_simple_assignment_target(&mut self, it: &mut SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::StaticMemberExpression(member) = it
            && let Some(found) = self.found(&member.object)
            && found.access == Access::Place
            && let Expression::CallExpression(call) = &mut member.object
            && let Some(object) = self.argument(call, found.object)
        {
            let field = self.private(&self.members[&found.member].name);
            *it = SimpleAssignmentTarget::new_private_field_expression(
                member.span,
                object,
                field,
                false,
                &self.ast,
            );
        }
        walk_mut::walk_simple_assignment_target(self, it);
    }

    fn visit_identifier_reference(&mut self, it: &mut IdentifierReference<'a>) {
        let name = symbol_of(self.scoping, it).and_then(|it| self.aliases.get(&it));
        // An assignment to it goes away, and has to be found for that.
        if let Some(name) = name
            && let Some(reference) = it.reference_id.get()
            && self.scoping.get_reference(reference).is_read()
        {
            it.name = self.name(name);
        }
    }

    fn visit_program(&mut self, it: &mut Program<'a>) {
        walk_mut::walk_program(self, it);
        self.restore(&mut it.body);
    }

    fn visit_function_body(&mut self, it: &mut FunctionBody<'a>) {
        walk_mut::walk_function_body(self, it);
        self.restore(&mut it.statements);
    }
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;
    use oxc_codegen::Codegen;
    use oxc_parser::{ParseOptions, Parser};
    use oxc_span::SourceType;

    /// The classes of a file of the fixture `older-fields`, without the helpers before them.
    fn restored(name: &str) -> String {
        let fixture = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/native/fixtures/older-fields"
        );
        let source = std::fs::read_to_string(format!("{fixture}/{name}.js")).unwrap();
        let allocator = Allocator::default();
        let options = ParseOptions {
            preserve_parens: false,
            ..ParseOptions::default()
        };
        let parser = Parser::new(&allocator, &source, SourceType::mjs()).with_options(options);
        let mut program = parser.parse().program;
        super::restore(&allocator, &mut program);
        let code = Codegen::new().build(&program).code;
        code[code
            .find("class Queue")
            .or(code.find("class Meter"))
            .unwrap()..]
            .to_owned()
    }

    #[test]
    fn restores_what_typescript_writes() {
        insta::assert_snapshot!(restored("typescript"));
    }

    #[test]
    fn restores_what_esbuild_writes() {
        insta::assert_snapshot!(restored("esbuild"));
    }
}

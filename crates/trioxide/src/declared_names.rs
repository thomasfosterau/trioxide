//! Types for variables that are declared to be Numbers, Strings or Booleans.
//!
//! The JS passes print plain JavaScript, so what a program declares is written into the names of
//! its variables before them, which the passes keep: `amount: number` becomes `amount$trioxide_n`.
//! `trioxide_translate::declared` reads these names.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, AssignmentExpression, AssignmentTarget, AssignmentTargetPropertyIdentifier,
    BinaryExpression, BindingIdentifier, BindingProperty, CallExpression, Class, ClassBody,
    ClassElement, Expression, ForOfStatement, ForStatementLeft, FormalParameter,
    IdentifierReference, LogicalExpression, NewExpression, ObjectProperty, PrivateIdentifier,
    Program, PropertyKey, TSAccessibility, TSNamespaceDeclaration, TSTypePredicateName,
    UnaryExpression, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan as _, SourceType, Span};
use oxc_syntax::{
    operator::{LogicalOperator, UnaryOperator},
    symbol::{SymbolFlags, SymbolId},
};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::ModuleId;
use trioxide_project::Module;
use trioxide_translate::{instance_name, letter_of, typed_name};
use trioxide_types::{ClassId, Type, TypeOracle};

use crate::originals::Originals;

/// The classes whose instances nothing else can stand in for, by their names: those with private
/// members. None if the program makes proxies that could.
pub(crate) struct Classes(FxHashMap<ClassId, String>);

impl Classes {
    pub(crate) fn of(oracle: &mut dyn TypeOracle, modules: &[Module]) -> Self {
        let mut finder = ClassFinder::default();
        for module in modules {
            let allocator = Allocator::default();
            let parsed = Parser::new(&allocator, &module.source, module.source_type).parse();
            // This gives the nodes their numbers.
            let _semantic = SemanticBuilder::new()
                .with_build_nodes(true)
                .build(&parsed.program);
            finder.module = Some(module.id);
            finder.visit_program(&parsed.program);
        }
        let mut targets = finder.targets.into_iter();
        if finder.has_proxies
            || targets.any(|(module, target)| {
                let ty = oracle.type_at(module, target);
                ty.is_none_or(|ty| can_be_instance(&ty))
            })
        {
            finder.found.clear();
        }
        let counts = finder.counts;
        finder.found.retain(|_, name| counts[&*name] == 1);
        Self(finder.found)
    }

    /// The class of the only instances that something of this type can be, besides `null` and
    /// `undefined`.
    fn only(&self, ty: &Type) -> Option<&str> {
        match ty {
            Type::Instance(class) => self.0.get(class).map(String::as_str),
            Type::Union(members) => {
                let mut others = members
                    .iter()
                    .filter(|it| !matches!(it, Type::Undefined | Type::Null));
                match (others.next(), others.next()) {
                    (Some(ty), None) => self.only(ty),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

#[derive(Default)]
struct ClassFinder {
    module: Option<ModuleId>,
    found: FxHashMap<ClassId, String>,
    /// How many classes have each name.
    counts: FxHashMap<String, usize>,
    /// What it makes proxies for.
    targets: Vec<(ModuleId, Span)>,
    /// Whether it uses `Proxy` in another way.
    has_proxies: bool,
}

/// Whether something of this type could be an instance of a class.
fn can_be_instance(ty: &Type) -> bool {
    match ty {
        Type::Unknown | Type::Instance(_) => true,
        Type::Union(members) => members.iter().any(can_be_instance),
        _ => false,
    }
}

impl<'a> Visit<'a> for ClassFinder {
    fn visit_class(&mut self, it: &Class<'a>) {
        if let (Some(id), Some(module)) = (&it.id, self.module) {
            let name = id.name.to_string();
            *self.counts.entry(name.clone()).or_default() += 1;
            if it.body.body.iter().any(is_private) {
                let node = it.node_id.get();
                self.found.insert(ClassId { module, node }, name);
            }
        }
        walk::walk_class(self, it);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        if it.callee.is_specific_id("Proxy")
            && let Some(module) = self.module
            && let Some(target) = it.arguments.first().and_then(Argument::as_expression)
        {
            self.targets.push((module, target.span()));
            self.visit_arguments(&it.arguments);
        } else {
            walk::walk_new_expression(self, it);
        }
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.has_proxies |= it.name == "Proxy";
    }
}

/// Whether no other class or object can have such a member.
fn is_private(it: &ClassElement<'_>) -> bool {
    let is_private =
        |it: Option<TSAccessibility>| it.is_some_and(|it| it != TSAccessibility::Public);
    match it {
        ClassElement::PropertyDefinition(it) => {
            !it.r#static && (is_private(it.accessibility) || it.key.is_private_identifier())
        }
        ClassElement::MethodDefinition(it) => {
            let mut parameters = it.value.params.items.iter();
            !it.r#static && (is_private(it.accessibility) || it.key.is_private_identifier())
                || it.kind.is_constructor() && parameters.any(|it| is_private(it.accessibility))
        }
        _ => false,
    }
}

/// The source of a module with the types of its variables in their names, if it has any.
pub(crate) fn describe_variables(
    oracle: &mut dyn TypeOracle,
    classes: &Classes,
    module: ModuleId,
    source: &str,
    source_type: SourceType,
) -> Option<String> {
    if !source_type.is_typescript() {
        return None;
    }
    describe(source, source_type, Some(classes), &mut |span| {
        oracle.symbol_type_at(module, span)
    })
}

/// The same for a module that a bundler made.
pub(crate) fn describe_bundled(
    originals: &mut Originals,
    module: ModuleId,
    source: &str,
    source_type: SourceType,
) -> Option<String> {
    if !originals.has(module) {
        return None;
    }
    describe(source, source_type, None, &mut |span| {
        originals.symbol_type_at(module, span)
    })
}

fn describe(
    source: &str,
    source_type: SourceType,
    classes: Option<&Classes>,
    type_at: &mut dyn FnMut(Span) -> Option<Type>,
) -> Option<String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    let semantic = SemanticBuilder::new().build(&parsed.program).semantic;
    let scoping = semantic.scoping();
    let finder = Finder::of(&parsed.program, scoping);
    if finder.has_namespaces {
        return None;
    }
    let mut names: FxHashMap<SymbolId, String> = FxHashMap::default();
    for symbol in scoping.symbol_ids() {
        let name = scoping.symbol_name(symbol);
        // Other modules can use those of the module itself.
        let is_known = scoping
            .symbol_flags(symbol)
            .intersects(SymbolFlags::Variable)
            && scoping.symbol_scope_id(symbol) != scoping.root_scope_id()
            && scoping.symbol_redeclarations(symbol).is_empty()
            && !finder.doubted.contains(&symbol)
            && !finder.named.contains(name);
        if is_known && let Some(ty) = type_at(scoping.symbol_span(symbol)) {
            if let Some(class) = classes.and_then(|it| it.only(&ty)) {
                names.insert(symbol, instance_name(name, class));
            } else if let Some(letter) = letter(&ty)
                && !finder.compared.contains(&symbol)
                && (letter == 'b' || !finder.tested.contains(&symbol))
            {
                names.insert(symbol, typed_name(name, letter));
            }
        }
    }
    let mut places = Vec::new();
    for (start, symbol) in finder.places {
        if let Some(typed) = names.get(&symbol) {
            places.push((start, scoping.symbol_name(symbol).to_owned(), typed.clone()));
        }
    }
    if let Some(classes) = classes {
        for field in finder.fields.iter().filter(|it| !it.is_doubted) {
            if let Some(ty) = field.declared.and_then(&mut *type_at)
                && let Some(class) = classes.only(&ty)
            {
                let (name, typed) = (&field.name, instance_name(&field.name, class));
                let typed = |start: &u32| (*start, format!("#{name}"), format!("#{typed}"));
                places.extend(field.places.iter().map(typed));
            }
        }
    }
    places.sort_unstable();
    let mut out = String::new();
    let mut done = 0;
    for (start, name, typed) in places {
        out.push_str(&source[done..start as usize]);
        done = start as usize + name.len();
        // One with escapes.
        if source.get(start as usize..done) != Some(&name) {
            return None;
        }
        if finder.shorthands.contains(&start) {
            out.push_str(&name);
            out.push_str(": ");
        }
        out.push_str(&typed);
    }
    (done > 0).then(|| out + &source[done..])
}

/// Where the variables of a program are named first, of those whose declared types can be trusted.
pub(crate) fn trusted_variables(program: &Program<'_>) -> Vec<Span> {
    let semantic = SemanticBuilder::new().build(program).semantic;
    let scoping = semantic.scoping();
    let finder = Finder::of(program, scoping);
    scoping
        .symbol_ids()
        .filter(|&it| {
            let flags = scoping.symbol_flags(it);
            flags.intersects(SymbolFlags::Variable)
                && !finder.doubted.contains(&it)
                && !finder.compared.contains(&it)
        })
        .map(|it| scoping.symbol_span(it))
        .collect()
}

/// How a name says that its variable is of this type, or `undefined`.
fn letter(ty: &Type) -> Option<char> {
    match ty {
        Type::TypedArray(kind) => letter_of(*kind),
        Type::Number(_) => Some('n'),
        Type::Boolean => Some('b'),
        Type::String => Some('s'),
        Type::Union(members) => {
            let mut others = members.iter().filter(|it| !matches!(it, Type::Undefined));
            match (others.next(), others.next()) {
                (Some(ty), None) if !matches!(ty, Type::TypedArray(_)) => letter(ty),
                _ => None,
            }
        }
        _ => None,
    }
}

/// A private name of a class.
#[derive(Default)]
struct PrivateField {
    /// Without the `#`.
    name: String,
    /// Where a field that isn't static is declared.
    declared: Option<Span>,
    places: Vec<u32>,
    /// Whether the program only guesses the type of what is assigned.
    is_doubted: bool,
}

/// Finds where variables are named.
struct Finder<'s> {
    scoping: &'s Scoping,
    /// The start of each name.
    places: Vec<(u32, SymbolId)>,
    /// Those that name a property too.
    shorthands: FxHashSet<u32>,
    /// The variables that the program checks the type of itself, or whose type it only guesses.
    doubted: FxHashSet<SymbolId>,
    /// Those that it compares with `null`.
    compared: FxHashSet<SymbolId>,
    /// Those that the program tests for a falsy value, which is how many look for `null` too.
    tested: FxHashSet<SymbolId>,
    /// The private names of classes.
    fields: Vec<PrivateField>,
    /// Those of the classes around, by name.
    around: Vec<FxHashMap<String, usize>>,
    /// Names that mean something else as well.
    named: FxHashSet<String>,
    /// The parentheses that a comment before them gives another type, as `as` does.
    casts: FxHashSet<u32>,
    has_namespaces: bool,
}

impl<'s> Finder<'s> {
    fn of(program: &Program<'_>, scoping: &'s Scoping) -> Self {
        let casts = program
            .comments
            .iter()
            .filter(|it| {
                let text = it.content_span().source_text(program.source_text);
                it.is_jsdoc() && text.contains("@type")
            })
            .map(|it| it.attached_to)
            .collect();
        let mut finder = Self {
            scoping,
            places: Vec::new(),
            shorthands: FxHashSet::default(),
            doubted: FxHashSet::default(),
            compared: FxHashSet::default(),
            tested: FxHashSet::default(),
            fields: Vec::new(),
            around: Vec::new(),
            named: FxHashSet::default(),
            casts,
            has_namespaces: false,
        };
        finder.visit_program(program);
        finder
    }
}

impl Finder<'_> {
    fn doubt(&mut self, it: &Expression<'_>) {
        if let Expression::Identifier(id) = it.get_inner_expression() {
            self.doubted.extend(self.symbol(id));
        }
    }

    fn compare(&mut self, it: &Expression<'_>) {
        if let Expression::Identifier(id) = it.get_inner_expression() {
            self.compared.extend(self.symbol(id));
        }
    }

    fn test(&mut self, it: &Expression<'_>) {
        if let Expression::Identifier(id) = it.get_inner_expression() {
            self.tested.extend(self.symbol(id));
        }
    }

    /// Whether this makes a timer, which is a Number in browsers and an object in Node. Only one of
    /// them agrees with the types that the program was checked with.
    fn is_timer(&self, it: &Expression<'_>) -> bool {
        matches!(it.get_inner_expression(), Expression::CallExpression(it)
            if matches!(self.global(&it.callee), Some("setTimeout" | "setInterval")))
    }

    /// Whether this is, or is in, what a `catch` caught or what an `as` gives another type. The
    /// program can only guess these types.
    fn is_guessed(&self, it: &Expression<'_>) -> bool {
        match it {
            Expression::TSAsExpression(_) | Expression::TSTypeAssertion(_) => true,
            Expression::Identifier(id) => self.symbol(id).is_some_and(|symbol| {
                let flags = self.scoping.symbol_flags(symbol);
                flags.contains(SymbolFlags::CatchVariable)
            }),
            Expression::ParenthesizedExpression(it) => {
                self.casts.contains(&it.span.start) || self.is_guessed(&it.expression)
            }
            Expression::TSNonNullExpression(it) => self.is_guessed(&it.expression),
            Expression::TSSatisfiesExpression(it) => self.is_guessed(&it.expression),
            Expression::ChainExpression(it) => {
                let member = it.expression.as_member_expression();
                member.is_some_and(|it| self.is_guessed(it.object()))
            }
            it => {
                let member = it.as_member_expression();
                member.is_some_and(|it| self.is_guessed(it.object()))
            }
        }
    }

    /// The name of a global, or of a property of `window` or `globalThis`.
    fn global<'e>(&self, it: &'e Expression<'_>) -> Option<&'e str> {
        match it.get_inner_expression() {
            Expression::Identifier(id) if self.symbol(id).is_none() => Some(id.name.as_str()),
            Expression::StaticMemberExpression(it) => self
                .global(&it.object)
                .is_some_and(|name| matches!(name, "window" | "globalThis"))
                .then_some(it.property.name.as_str()),
            _ => None,
        }
    }

    fn symbol(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        self.scoping
            .get_reference(id.reference_id.get()?)
            .symbol_id()
    }
}

impl Finder<'_> {
    fn field(&self, name: &str) -> Option<usize> {
        let mut around = self.around.iter().rev();
        around.find_map(|it| it.get(name).copied())
    }
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_class_body(&mut self, it: &ClassBody<'a>) {
        let mut own = FxHashMap::default();
        for element in &it.body {
            if let Some(PropertyKey::PrivateIdentifier(key)) = element.property_key() {
                let name = key.name.to_string();
                let index = *own.entry(name.clone()).or_insert_with(|| {
                    self.fields.push(PrivateField {
                        name,
                        ..PrivateField::default()
                    });
                    self.fields.len() - 1
                });
                if let ClassElement::PropertyDefinition(it) = element
                    && !it.r#static
                {
                    self.fields[index].declared = Some(key.span);
                    let is_guessed = it.value.as_ref().is_some_and(|it| self.is_guessed(it));
                    self.fields[index].is_doubted |= is_guessed;
                }
            }
        }
        self.around.push(own);
        walk::walk_class_body(self, it);
        self.around.pop();
    }

    fn visit_private_identifier(&mut self, it: &PrivateIdentifier<'a>) {
        if let Some(field) = self.field(&it.name) {
            self.fields[field].places.push(it.span.start);
        }
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        let symbol = it.symbol_id.get();
        self.places
            .extend(symbol.map(|symbol| (it.span.start, symbol)));
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let symbol = self.symbol(it);
        self.places
            .extend(symbol.map(|symbol| (it.span.start, symbol)));
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand {
            self.shorthands.insert(it.value.span().start);
        }
        walk::walk_object_property(self, it);
    }

    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        if it.shorthand {
            self.shorthands.insert(it.value.span().start);
        }
        walk::walk_binding_property(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.shorthands.insert(it.binding.span.start);
        walk::walk_assignment_target_property_identifier(self, it);
    }

    fn visit_formal_parameter(&mut self, it: &FormalParameter<'a>) {
        if it.accessibility.is_some() || it.readonly || it.r#override {
            // It is a property too.
            for id in it.pattern.get_binding_identifiers() {
                self.doubted.extend(id.symbol_id.get());
            }
        }
        walk::walk_formal_parameter(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        match it.operator {
            UnaryOperator::Typeof => self.doubt(&it.argument),
            UnaryOperator::LogicalNot => self.test(&it.argument),
            _ => {}
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        if it.operator.is_equality() {
            if matches!(it.right, Expression::NullLiteral(_)) {
                self.compare(&it.left);
            }
            if matches!(it.left, Expression::NullLiteral(_)) {
                self.compare(&it.right);
            }
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        if it.operator == LogicalOperator::Coalesce {
            self.compare(&it.left);
        } else {
            self.test(&it.left);
        }
        walk::walk_logical_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let [argument] = &it.arguments[..]
            && let Some(argument) = argument.as_expression()
            && let Some("Number" | "String" | "Boolean" | "clearTimeout" | "clearInterval") =
                self.global(&it.callee)
        {
            self.doubt(argument);
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if it
            .init
            .as_ref()
            .is_some_and(|it| self.is_timer(it) || self.is_guessed(it))
        {
            for id in it.id.get_binding_identifiers() {
                self.doubted.extend(id.symbol_id.get());
            }
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        if self.is_guessed(&it.right)
            && let ForStatementLeft::VariableDeclaration(left) = &it.left
        {
            for declarator in &left.declarations {
                for id in declarator.id.get_binding_identifiers() {
                    self.doubted.extend(id.symbol_id.get());
                }
            }
        }
        walk::walk_for_of_statement(self, it);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &it.left
            && (self.is_timer(&it.right) || self.is_guessed(&it.right))
        {
            self.doubted.extend(self.symbol(id));
        }
        if let AssignmentTarget::PrivateFieldExpression(target) = &it.left
            && self.is_guessed(&it.right)
            && let Some(field) = self.field(&target.field.name)
        {
            self.fields[field].is_doubted = true;
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_ts_type_predicate_name(&mut self, it: &TSTypePredicateName<'a>) {
        if let TSTypePredicateName::Identifier(id) = it {
            self.named.insert(id.name.to_string());
        }
    }

    fn visit_ts_namespace_declaration(&mut self, _: &TSNamespaceDeclaration<'a>) {
        self.has_namespaces = true;
    }
}

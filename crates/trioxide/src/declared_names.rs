//! Types for variables and results that are declared to be Numbers, Strings or Booleans.
//!
//! The JS passes print plain JavaScript, so what a program declares is written into the names of
//! its variables before them, which the passes keep: `amount: number` becomes `amount$trioxide_n`.
//! `trioxide_translate::declared` reads these names. For results, there are directives.

use std::cell::RefCell;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrowFunctionBody, ArrowFunctionExpression, AssignmentExpression, AssignmentTarget,
    AssignmentTargetPropertyIdentifier, BinaryExpression, BindingIdentifier, BindingPattern,
    BindingProperty, CallExpression, ChainElement, Class, ClassBody, ClassElement, Declaration,
    ExportDeclaration, ExportSpecifier, Expression, ForOfStatement, ForStatementLeft,
    FormalParameter, Function, FunctionBody, IdentifierReference, LogicalExpression,
    MethodDefinition, ModuleExportName, NewExpression, ObjectProperty, PrivateIdentifier, Program,
    PropertyDefinition, PropertyKey, ReturnStatement, TSAccessibility, TSNamespaceDeclaration,
    TSThisParameter, TSType, TSTypeName, TSTypePredicateName, UnaryExpression, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan as _, SourceType, Span};
use oxc_syntax::{
    operator::{LogicalOperator, UnaryOperator},
    scope::ScopeFlags,
    symbol::{SymbolFlags, SymbolId},
};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_analysis::{Facts, Trust};
use trioxide_common::{ModuleId, NodeRef};
use trioxide_project::Module;
use trioxide_translate::{
    OBJECTS, any_receiver, declared_list, declared_value, declared_value_as, instance_name,
    instance_result, letter_of, letter_of_class, primitive_result, typed_fields, typed_name,
    typed_property, written_key,
};
use trioxide_types::{ClassId, Type, TypeOracle, Written, is_primitive_property};

use crate::{
    calculated_names::{self, Target},
    declared_lists,
    declared_properties::Doubts,
    declared_values::{self, Value},
    originals::Originals,
};

/// The classes whose instances nothing else can stand in for, by their names: those with private
/// members. None if the program makes proxies that could.
pub(crate) struct Classes {
    names: FxHashMap<ClassId, String>,
    /// The properties whose declared types can't be trusted.
    doubts: Doubts,
    /// See [`Parents::made_by_language`].
    made_by_language: FxHashSet<String>,
}

/// The names of the classes that others extend, by the names of those.
#[derive(Default)]
struct Parents(Vec<(String, String)>);

impl Parents {
    /// The classes whose constructor the language runs, with arguments of its own: `map` of an
    /// array makes an instance of the array's class, with a length.
    fn made_by_language(&self) -> FxHashSet<String> {
        let mut found: FxHashSet<String> = FxHashSet::default();
        loop {
            let count = found.len();
            let children = self.0.iter().filter(|(_, parent)| {
                let is_own = matches!(&**parent, "Promise" | "RegExp" | "SharedArrayBuffer");
                is_own
                    || parent.ends_with("Array")
                    || parent == "ArrayBuffer"
                    || found.contains(parent)
            });
            let children: Vec<String> = children.map(|(name, _)| name.clone()).collect();
            found.extend(children);
            if found.len() == count {
                return found;
            }
        }
    }
}

impl<'a> Visit<'a> for Parents {
    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let Some((name, class)) = class_of_variable(it)
            && let Some(heritage) = &class.heritage
            && let Expression::Identifier(parent) = heritage.expression.get_inner_expression()
        {
            self.0.push((name.to_owned(), parent.name.to_string()));
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        if let (Some(id), Some(heritage)) = (&it.id, &it.heritage)
            && let Expression::Identifier(parent) = heritage.expression.get_inner_expression()
        {
            self.0.push((id.name.to_string(), parent.name.to_string()));
        }
        walk::walk_class(self, it);
    }
}

/// The class without a name of its own that a variable gets, and so its name. Bundlers write
/// classes like this.
fn class_of_variable<'b, 'a>(it: &'b VariableDeclarator<'a>) -> Option<(&'b str, &'b Class<'a>)> {
    match (&it.id, &it.init) {
        (BindingPattern::BindingIdentifier(id), Some(Expression::ClassExpression(class)))
            if class.id.is_none() =>
        {
            Some((id.name.as_str(), class))
        }
        _ => None,
    }
}

impl Classes {
    /// The same for the classes of the files that bundles among `modules` were made of. `names`
    /// are what the bundles call the [classes with a `#name`](classes_with_private_names), and
    /// `sources` the texts of the files.
    ///
    /// A `#name` can't be read from a proxy of an instance, so what is declared to be one isn't a
    /// proxy in a program that works.
    pub(crate) fn of_originals<'s>(
        mut names: FxHashMap<ClassId, String>,
        sources: impl Iterator<Item = (&'s str, SourceType)>,
        modules: &[Module],
    ) -> Self {
        let mut doubts = Doubts::default();
        for (source, source_type) in sources {
            let allocator = Allocator::default();
            let parsed = Parser::new(&allocator, source, source_type).parse();
            doubts.visit_program(&parsed.program);
        }
        let mut finder = ClassFinder::default();
        let mut parents = Parents::default();
        for module in modules {
            let allocator = Allocator::default();
            let parsed = Parser::new(&allocator, &module.source, module.source_type).parse();
            finder.visit_program(&parsed.program);
            parents.visit_program(&parsed.program);
        }
        names.retain(|_, name| finder.counts.get(name) == Some(&1));
        Self {
            names,
            doubts,
            made_by_language: parents.made_by_language(),
        }
    }

    pub(crate) fn of(oracle: &mut dyn TypeOracle, modules: &[Module]) -> Self {
        let mut finder = ClassFinder::default();
        let mut doubts = Doubts::default();
        let mut parents = Parents::default();
        for module in modules {
            let allocator = Allocator::default();
            let parsed = Parser::new(&allocator, &module.source, module.source_type).parse();
            // This gives the nodes their numbers.
            let _semantic = SemanticBuilder::new()
                .with_build_nodes(true)
                .build(&parsed.program);
            finder.module = Some(module.id);
            finder.visit_program(&parsed.program);
            doubts.visit_program(&parsed.program);
            parents.visit_program(&parsed.program);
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
        Self {
            names: finder.found,
            doubts,
            made_by_language: parents.made_by_language(),
        }
    }

    /// The class of the only instances that something of this type can be, besides `null` and
    /// `undefined`.
    fn only(&self, ty: &Type) -> Option<&str> {
        match ty {
            Type::Instance(class) => self.names.get(class).map(String::as_str),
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
        if let Some(id) = &it.id {
            let name = id.name.to_string();
            *self.counts.entry(name.clone()).or_default() += 1;
            if let Some(module) = self.module
                && it.body.body.iter().any(is_private)
            {
                let node = it.node_id.get();
                self.found.insert(ClassId { module, node }, name);
            }
        }
        walk::walk_class(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let Some((name, _)) = class_of_variable(it) {
            *self.counts.entry(name.to_owned()).or_default() += 1;
        }
        walk::walk_variable_declarator(self, it);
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

/// Where a program names its classes that have a `#name`.
pub(crate) fn classes_with_private_names(program: &Program<'_>) -> Vec<Span> {
    #[derive(Default)]
    struct Found(Vec<Span>);

    impl<'a> Visit<'a> for Found {
        fn visit_class(&mut self, it: &Class<'a>) {
            let mut keys = it.body.body.iter().filter_map(ClassElement::property_key);
            if keys.any(PropertyKey::is_private_identifier) {
                self.0.extend(it.id.as_ref().map(|id| id.span));
            }
            walk::walk_class(self, it);
        }
    }

    let mut found = Found::default();
    found.visit_program(program);
    found.0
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
    facts: &Facts,
) -> Option<String> {
    if !source_type.is_typescript() {
        return None;
    }
    let oracle = RefCell::new(oracle);
    let type_at = |at| match at {
        At::Name(span) => oracle.borrow_mut().symbol_type_at(module, span),
        At::Value(span) => oracle.borrow_mut().type_at(module, span),
    };
    describe(
        source,
        source_type,
        classes,
        false,
        &mut { type_at },
        &|target| oracle.borrow_mut().written_at(module, target.span),
        &|it| is_unknown(facts, module, it),
        &|it| {
            let ty = oracle.borrow_mut().type_at(module, it.span)?;
            it.can_trust(&classes.doubts, &ty, &mut { type_at })
                .then_some(ty)
        },
    )
}

/// The same for a module that a bundler made. `classes` are those of the originals.
pub(crate) fn describe_bundled(
    originals: &mut Originals,
    classes: &Classes,
    module: ModuleId,
    source: &str,
    source_type: SourceType,
    facts: &Facts,
) -> Option<String> {
    if !originals.has(module) {
        return None;
    }
    let originals = RefCell::new(originals);
    describe(
        source,
        source_type,
        classes,
        true,
        &mut |at| match at {
            At::Name(span) => {
                let mut originals = originals.borrow_mut();
                originals.symbol_type_at(module, span).or_else(|| {
                    let ty = originals.holder_type_at(module, span);
                    ty.filter(|ty| classes.only(ty).is_some())
                })
            }
            At::Value(_) => None,
        },
        &|target| originals.borrow_mut().written_at(module, target),
        &|it| is_unknown(facts, module, it),
        &|it| {
            originals
                .borrow_mut()
                .value_type(module, it, &classes.doubts)
        },
    )
}

/// Whether nothing is proven of the value of an expression that a program makes no object for.
fn is_unknown(facts: &Facts, module: ModuleId, it: &Expression<'_>) -> bool {
    let at = |node| NodeRef { module, node };
    let has_sites = |it: &Expression<'_>| {
        let sites = facts.points_to(at(it.node_id()));
        sites.value.is_some_and(|it| !it.is_empty())
    };
    if facts.ty(at(it.node_id())).trust == Trust::Proven || has_sites(it) {
        return false;
    }
    let inner = match it {
        Expression::LogicalExpression(it) => {
            return is_unknown(facts, module, &it.left) || is_unknown(facts, module, &it.right);
        }
        Expression::ChainExpression(it) => it.expression.as_member_expression(),
        it => it.as_member_expression(),
    };
    inner.is_none_or(|it| !has_sites(it.object()))
}

/// The list that a chain of methods starts with: `list` in `list.map(…).filter(…)`.
fn first_list<'e, 'a>(it: &'e Expression<'a>) -> &'e Expression<'a> {
    let mut it = it.get_inner_expression();
    while let Expression::CallExpression(call) = it
        && let Expression::StaticMemberExpression(callee) = &call.callee
        && matches!(
            callee.property.name.as_str(),
            "concat"
                | "copyWithin"
                | "fill"
                | "filter"
                | "flat"
                | "flatMap"
                | "map"
                | "reverse"
                | "slice"
                | "sort"
                | "splice"
                | "toReversed"
                | "toSorted"
                | "toSpliced"
                | "with"
        )
    {
        it = callee.object.get_inner_expression();
    }
    it
}

/// The expressions of a program that [`declared_values`] finds whose declared types can be trusted.
pub(crate) fn trusted_values(program: &Program<'_>) -> Vec<Value> {
    let semantic = SemanticBuilder::new().build(program).semantic;
    let finder = Finder::of(program, semantic.scoping());
    let mut found = Vec::new();
    declared_values::find(program, &mut |it| {
        found.extend(finder.value(it));
    });
    found
}

/// What has a type.
#[derive(Debug, Clone, Copy)]
pub(crate) enum At {
    /// What is named here.
    Name(Span),
    /// The expression here.
    Value(Span),
}

#[expect(
    clippy::too_many_arguments,
    reason = "what a module and a bundle do differently"
)]
fn describe(
    source: &str,
    source_type: SourceType,
    classes: &Classes,
    is_bundle: bool,
    type_at: &mut dyn FnMut(At) -> Option<Type>,
    written_at: &dyn Fn(&Target) -> Option<Written>,
    is_unknown: &dyn Fn(&Expression<'_>) -> bool,
    value_type: &dyn Fn(&Value) -> Option<Type>,
) -> Option<String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    // The nodes get the numbers that the analysis gave them.
    let semantic = SemanticBuilder::new()
        .with_enum_eval(true)
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    let scoping = semantic.scoping();
    let mut finder = Finder::of(&parsed.program, scoping);
    let Finder {
        exports, exported, ..
    } = &mut finder;
    exports.retain(|(span, symbols)| {
        let is_plain = span.source_text(source).starts_with("export ");
        if !is_plain {
            exported.extend(symbols);
        }
        is_plain
    });
    if finder.has_namespaces {
        return None;
    }
    // `var`s that also name the variable of a `catch` around them, so their names stay the same.
    let of_catches: FxHashSet<Span> = scoping
        .symbol_ids()
        .filter(|&it| scoping.symbol_flags(it).is_catch_variable())
        .flat_map(|it| scoping.symbol_redeclarations(it))
        .map(|it| it.span)
        .collect();
    let made_by_language = |name: &String| classes.made_by_language.contains(name);
    let constructors = finder.constructors.iter();
    let constructors = constructors.filter(|(class, _)| made_by_language(class));
    let constructors: Vec<Span> = constructors.map(|(_, span)| *span).collect();
    let mut names: FxHashMap<SymbolId, String> = FxHashMap::default();
    for symbol in scoping.symbol_ids() {
        let name = scoping.symbol_name(symbol);
        let is_known = scoping
            .symbol_flags(symbol)
            .intersects(SymbolFlags::Variable)
            && !finder.exported.contains(&symbol)
            && scoping.symbol_redeclarations(symbol).is_empty()
            && !of_catches.contains(&scoping.symbol_span(symbol))
            && !finder.doubted.contains(&symbol)
            && !finder.named.contains(name)
            && !constructors
                .iter()
                .any(|it| it.contains_inclusive(scoping.symbol_span(symbol)));
        if is_known && let Some(ty) = type_at(At::Name(scoping.symbol_span(symbol))) {
            let guesses = finder.guesses.get(&symbol);
            if let Some(class) = classes.only(&ty) {
                if guesses.is_none_or(|it| it.are_only(class, classes, type_at)) {
                    names.insert(symbol, instance_name(name, class));
                }
            } else if guesses.is_none()
                && let Some(letter) = letter(&ty)
                && !finder.compared.contains(&symbol)
                && (letter == 'b' || !finder.tested.contains(&symbol))
            {
                names.insert(symbol, typed_name(name, letter));
            } else if guesses.is_none() && finder.parameters.contains(&symbol) && is_object(&ty) {
                names.insert(symbol, typed_name(name, OBJECTS));
            }
        }
    }
    let mut places = Vec::new();
    for (symbol, start) in &finder.properties {
        if let Some(typed) = names.remove(symbol) {
            places.push((*start, 0, String::new(), typed_property(&typed)));
        }
    }
    for &(start, symbol) in &finder.places {
        if let Some(typed) = names.get(&symbol) {
            places.push((
                start,
                0,
                scoping.symbol_name(symbol).to_owned(),
                typed.clone(),
            ));
        }
    }
    // `export const a = 1` becomes `const typed = 1; export { typed as a };`.
    for (span, symbols) in &finder.exports {
        if !symbols.iter().any(|it| names.contains_key(it)) {
            continue;
        }
        let exports = symbols.iter().map(|it| {
            let name = scoping.symbol_name(*it);
            match names.get(it) {
                Some(typed) => format!("{typed} as {name}"),
                None => name.to_owned(),
            }
        });
        let exports: Vec<String> = exports.collect();
        places.push((span.start, 0, "export ".to_owned(), String::new()));
        let text = format!("\nexport {{ {} }};", exports.join(", "));
        // After what ends there and before what starts there, as `nesting` orders them.
        places.push((span.end, -(1 << 39), String::new(), text));
    }
    for field in &finder.fields {
        if made_by_language(&field.class) {
            continue;
        }
        let Some(ty) = field.declared.and_then(|it| type_at(At::Name(it))) else {
            continue;
        };
        let name = &field.name;
        let typed = match classes.only(&ty) {
            Some(class) if field.guesses.are_only(class, classes, type_at) => {
                Some(instance_name(name, class))
            }
            Some(_) => None,
            None => letter(&ty)
                .filter(|it| classes.doubts.allow(&format!("#{name}"), *it != 'b'))
                .map(|it| typed_name(name, it)),
        };
        if let Some(typed) = typed {
            let typed = |start: &u32| (*start, 0, format!("#{name}"), format!("#{typed}"));
            places.extend(field.places.iter().map(typed));
        }
    }
    for result in &finder.results {
        let ty = match type_at(At::Name(result.name)) {
            Some(Type::Function(signature, _)) => signature.ret.clone(),
            Some(ty) if result.is_getter => ty,
            _ => continue,
        };
        let directive = if let Some(class) = classes.only(&ty) {
            let is_known = result.guesses.are_only(class, classes, type_at);
            is_known.then(|| instance_result(class))
        } else {
            let is_known = finder.is_known(result);
            let letter = letter(&ty).filter(|it| is_known && matches!(it, 'n' | 's' | 'b'));
            letter.map(primitive_result)
        };
        places.extend(directive.map(|it| (result.start, 0, String::new(), it)));
    }
    for (start, class, fields) in &finder.public_fields {
        if made_by_language(class) {
            continue;
        }
        let typed = fields.iter().filter_map(|(name, declared)| {
            let ty = type_at(At::Name(*declared))?;
            if let Some(class) = classes.only(&ty) {
                let is_known = !classes.doubts.are_guessed(name);
                return is_known.then(|| instance_name(name, class));
            }
            let letter = letter(&ty)?;
            let is_known = classes.doubts.allow(name, letter != 'b');
            is_known.then(|| typed_name(name, letter))
        });
        let typed: Vec<String> = typed.collect();
        if !typed.is_empty() {
            places.push((*start, 0, String::new(), typed_fields(&typed)));
        }
    }
    // In a bundle, the original file says which types can be trusted.
    let is_trusted =
        |it: &Expression<'_>, has_path: bool| is_bundle || finder.is_trusted(it, has_path, source);
    for target in calculated_names::find(&parsed.program, &is_trusted) {
        if let Some(call) = written_at(&target).as_ref().and_then(written_key) {
            let Span { start, end, .. } = target.key;
            let (opens, closes) = nesting(target.key, true);
            places.push((start, opens, String::new(), call));
            places.push((end, closes, String::new(), ")".to_owned()));
        }
    }
    declared_values::find(&parsed.program, &mut |it| {
        let is_named = matches!(it, Expression::Identifier(id)
            if finder.symbol(id).is_some_and(|it| names.contains_key(&it)));
        // In a bundle, the original file says this too.
        if is_named || !is_unknown(it) {
            return;
        }
        let value = if is_bundle {
            Some(Value::of(it, false))
        } else {
            finder.value(it)
        };
        let Some(ty) = value.and_then(|it| value_type(&it)) else {
            return;
        };
        let letter = letter(&ty).filter(|it| matches!(it, 'n' | 's' | 'b'));
        let Some(letter) = letter else {
            return;
        };
        let is_optional = ty.members().contains(&Type::Undefined);
        let (before, after) = if source_type.is_typescript() {
            declared_value_as(letter, is_optional)
        } else {
            declared_value(letter)
        };
        let Span { start, end, .. } = it.span();
        let is_short = finder.shorthands.contains(&start);
        let name = if is_short {
            it.span().source_text(source)
        } else {
            ""
        };
        let separator = if is_short { ": " } else { "" };
        let (opens, closes) = nesting(it.span(), false);
        let before = format!("{name}{separator}{before}");
        places.push((start, opens, String::new(), before));
        places.push((end, closes, String::new(), after));
    });
    declared_lists::find(&parsed.program, scoping, &mut |it| {
        let Some(array) = it
            .callee
            .as_member_expression()
            .map(oxc_ast::ast::MemberExpression::object)
        else {
            return;
        };
        let is_known = |ty: &Type| !matches!(ty, Type::Unknown);
        let mut is_list = |span| matches!(type_at(At::Value(span)), Some(Type::Array(element)) if is_known(&element));
        if is_unknown(array)
            && is_unknown(first_list(array))
            && is_list(array.span())
            && is_list(it.span)
        {
            let (opens, closes) = nesting(array.span(), true);
            let (before, after) = declared_list();
            let Span { start, end, .. } = array.span();
            places.push((start, opens, String::new(), before));
            places.push((end, closes, String::new(), after));
        }
    });
    let marks = finder.any_receivers.iter();
    places.extend(marks.map(|start| (*start, 0, String::new(), any_receiver())));
    places.sort_unstable();
    let mut out = String::new();
    let mut done = 0;
    for (start, _, name, typed) in places {
        out.push_str(&source[done..start as usize]);
        done = start as usize + name.len();
        // One with escapes.
        if source.get(start as usize..done) != Some(&name) {
            return None;
        }
        if finder.shorthands.contains(&start) && !name.is_empty() {
            out.push_str(&name);
            out.push_str(": ");
        }
        out.push_str(&typed);
    }
    (done > 0).then(|| out + &source[done..])
}

/// Of what goes before and after code, how early each goes among all that goes in the same place:
/// first what ends there, the inner before the outer, and then what starts there, the outer first.
/// `is_outer` is for one of two around the same code.
fn nesting(code: Span, is_outer: bool) -> (i64, i64) {
    let size = 2 * i64::from(code.size()) + i64::from(is_outer);
    (-size, size - (1 << 40))
}

/// Where the variables and functions of a program are named first, of those whose declared types
/// can be trusted. Of functions, that is what they return.
pub(crate) fn trusted_names(program: &Program<'_>) -> Vec<Span> {
    let semantic = SemanticBuilder::new().build(program).semantic;
    let scoping = semantic.scoping();
    let finder = Finder::of(program, scoping);
    let results = finder.results.iter().filter(|it| finder.is_known(it));
    let variables = scoping
        .symbol_ids()
        .filter(|&it| {
            let flags = scoping.symbol_flags(it);
            flags.intersects(SymbolFlags::Variable)
                && !finder.doubted.contains(&it)
                && !finder.properties.contains_key(&it)
                && !finder.compared.contains(&it)
                && !finder.guesses.contains_key(&it)
        })
        .map(|it| scoping.symbol_span(it));
    variables.chain(results.map(|it| it.name)).collect()
}

/// The same of variables and fields that can be trusted to hold instances of the class that they are
/// declared to hold, or fields of what else they are declared to.
pub(crate) fn trusted_holders(program: &Program<'_>) -> Vec<Span> {
    let semantic = SemanticBuilder::new().build(program).semantic;
    let scoping = semantic.scoping();
    let finder = Finder::of(program, scoping);
    let variables = scoping
        .symbol_ids()
        .filter(|it| {
            let flags = scoping.symbol_flags(*it);
            flags.intersects(SymbolFlags::Variable)
                && !finder.doubted.contains(it)
                && !finder.properties.contains_key(it)
                && !finder.guesses.contains_key(it)
        })
        .map(|it| scoping.symbol_span(it));
    let private = finder.fields.iter().filter(|it| it.guesses.are_none());
    let private = private.filter_map(|it| it.declared);
    let public = finder
        .public_fields
        .iter()
        .flat_map(|(_, _, fields)| fields);
    let public = public.map(|(_, declared)| *declared);
    variables.chain(private).chain(public).collect()
}

/// The assignments of a program to properties whose names it calculates, of objects whose declared
/// types can be trusted.
pub(crate) fn trusted_targets(program: &Program<'_>) -> Vec<Target> {
    let semantic = SemanticBuilder::new().build(program).semantic;
    let finder = Finder::of(program, semantic.scoping());
    let is_trusted =
        |it: &Expression<'_>, has_path: bool| finder.is_trusted(it, has_path, program.source_text);
    calculated_names::find(program, &is_trusted)
}

/// Whether only objects, `null` and `undefined` are of a type.
fn is_object(ty: &Type) -> bool {
    match ty {
        // A String can go to `{ length: number }`.
        Type::Object(shape) => shape
            .properties
            .iter()
            .any(|(name, _)| !is_primitive_property(name)),
        Type::Instance(_) | Type::Array(_) | Type::Tuple(_) | Type::TypedArray(_) => true,
        Type::Union(members) => {
            let is_nullish = |it: &&Type| matches!(it, Type::Undefined | Type::Null);
            let mut others = members.iter().filter(|it| !is_nullish(it)).peekable();
            others.peek().is_some() && others.all(is_object)
        }
        _ => false,
    }
}

/// How a name says that its variable is of this type, or `undefined`.
pub(crate) fn letter(ty: &Type) -> Option<char> {
    match ty {
        Type::TypedArray(kind) => letter_of(*kind),
        Type::BuiltIn(class) => letter_of_class(*class),
        Type::Number(_) => Some('n'),
        Type::Boolean => Some('b'),
        Type::String => Some('s'),
        Type::Union(members) => {
            // Objects of these classes can be missing in both ways.
            let is_object = members.iter().any(|it| matches!(it, Type::BuiltIn(_)));
            let mut others = members.iter().filter(|it| match it {
                Type::Undefined => false,
                Type::Null => !is_object,
                _ => true,
            });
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
    /// The name of the class.
    class: String,
    /// Without the `#`.
    name: String,
    /// Where a field that isn't static is declared.
    declared: Option<Span>,
    places: Vec<u32>,
    guesses: Guesses,
}

/// The values of something whose types the program only guesses.
#[derive(Default)]
struct Guesses {
    /// What it gives another type with `as`. That is no guess if it is an instance of the class
    /// already, with other type arguments.
    casts: Vec<Span>,
    has_others: bool,
}

impl Guesses {
    /// Notes a value, if it is one.
    fn note(&mut self, finder: &Finder<'_>, value: &Expression<'_>) {
        if !finder.is_guessed(value) {
            return;
        }
        let mut inner = value.get_inner_expression();
        while let Expression::ChainExpression(it) = inner
            && let ChainElement::TSNonNullExpression(it) = &it.expression
        {
            inner = it.expression.get_inner_expression();
        }
        if finder.is_guessed(inner) || finder.has_casts(value) {
            self.has_others = true;
        } else {
            self.casts.push(inner.span());
        }
    }

    fn are_none(&self) -> bool {
        self.casts.is_empty() && !self.has_others
    }

    /// Whether all are instances of a class, `null` or `undefined` anyway.
    fn are_only(
        &self,
        class: &str,
        classes: &Classes,
        type_at: &mut dyn FnMut(At) -> Option<Type>,
    ) -> bool {
        let mut casts = self.casts.iter();
        !self.has_others
            && casts.all(|it| {
                let ty = type_at(At::Value(*it));
                ty.is_some_and(|ty| classes.only(&ty) == Some(class))
            })
    }
}

/// Where the statements of a method of a class start, the name of the class, and the names of its
/// fields with where it declares them.
type PublicFields = (u32, String, Vec<(String, Span)>);

/// What a function returns.
struct ResultOf {
    /// The name of the function.
    name: Span,
    is_getter: bool,
    /// Where its statements start.
    start: u32,
    guesses: Guesses,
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
    /// Those of them whose type it only guesses.
    guessed: FxHashSet<SymbolId>,
    /// The guesses that others get.
    guesses: FxHashMap<SymbolId, Guesses>,
    /// Those that it compares with `null`.
    compared: FxHashSet<SymbolId>,
    /// Those that the program tests for a falsy value, which is how many look for `null` too.
    tested: FxHashSet<SymbolId>,
    /// The private names of classes.
    fields: Vec<PrivateField>,
    /// The names of other fields of each class with where it declares them, by where the statements
    /// of one of its methods start and the name of the class.
    public_fields: Vec<PublicFields>,
    /// Those of the classes around, by name.
    around: Vec<FxHashMap<String, usize>>,
    /// Those of functions with statements and a name.
    results: Vec<ResultOf>,
    /// The names of functions whose results the program checks the type of itself.
    doubted_results: FxHashSet<Span>,
    /// Where the statements start of methods that are declared to be called on other things too.
    any_receivers: Vec<u32>,
    /// Where the statements of the last constructor start.
    constructor: Option<u32>,
    /// The constructors of classes with a name.
    constructors: Vec<(String, Span)>,
    /// The names of the classes around.
    classes: Vec<String>,
    /// The parameters that are properties too, with where the statements of their constructors
    /// start.
    properties: FxHashMap<SymbolId, u32>,
    /// The names of functions by where these start, and whether they are getters.
    functions: FxHashMap<u32, (Span, bool)>,
    /// Those of `results` that the functions around have.
    returning: Vec<Option<usize>>,
    /// The parameters without a default value that patterns don't take apart.
    parameters: FxHashSet<SymbolId>,
    /// Names that mean something else as well.
    named: FxHashSet<String>,
    /// The parentheses that a comment before them gives another type, as `as` does.
    casts: FxHashSet<u32>,
    has_namespaces: bool,
    /// The variables that `export { name }` names.
    exported: FxHashSet<SymbolId>,
    /// Where each `export const` starts and ends, and its variables.
    exports: Vec<(Span, Vec<SymbolId>)>,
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
            guessed: FxHashSet::default(),
            guesses: FxHashMap::default(),
            compared: FxHashSet::default(),
            tested: FxHashSet::default(),
            fields: Vec::new(),
            public_fields: Vec::new(),
            around: Vec::new(),
            results: Vec::new(),
            doubted_results: FxHashSet::default(),
            any_receivers: Vec::new(),
            constructor: None,
            constructors: Vec::new(),
            exported: FxHashSet::default(),
            exports: Vec::new(),
            classes: Vec::new(),
            properties: FxHashMap::default(),
            functions: FxHashMap::default(),
            returning: Vec::new(),
            parameters: FxHashSet::default(),
            named: FxHashSet::default(),
            casts,
            has_namespaces: false,
        };
        finder.visit_program(program);
        finder
    }
}

/// Whether a parameter of a constructor is a field too.
fn is_property(it: &FormalParameter<'_>) -> bool {
    it.accessibility.is_some() || it.readonly || it.r#override
}

/// Whether a `this` parameter allows only instances of the class, or says that there is none.
fn is_own_receiver(this: &TSThisParameter<'_>, class: &Class<'_>) -> bool {
    match this.type_annotation.as_ref().map(|it| &it.type_annotation) {
        Some(TSType::TSThisType(_) | TSType::TSVoidKeyword(_)) => true,
        Some(TSType::TSTypeReference(it)) => {
            let TSTypeName::IdentifierReference(name) = &it.type_name else {
                return false;
            };
            class.id.as_ref().is_some_and(|id| id.name == name.name)
        }
        _ => false,
    }
}

impl Finder<'_> {
    /// Whether a function returns primitive values of the type that it is declared to return.
    fn is_known(&self, result: &ResultOf) -> bool {
        result.guesses.are_none() && !self.doubted_results.contains(&result.name)
    }

    /// Whether this is a variable that holds what it is declared to hold. `{} as Errors` is a new
    /// object, whatever its type says. And while `state as Record<string, string>` is a way to assign
    /// any property of `state`, nobody declares another type for the sake of `other.errors[key]`.
    fn is_trusted(&self, it: &Expression<'_>, has_path: bool, source: &str) -> bool {
        let Expression::Identifier(id) = it else {
            return false;
        };
        self.symbol(id).is_some_and(|symbol| {
            let guesses = self.guesses.get(&symbol);
            !self.doubted.contains(&symbol)
                && (has_path
                    || guesses.is_none_or(|it| {
                        let mut casts = it.casts.iter();
                        !it.has_others && casts.all(|it| it.source_text(source) == "{}")
                    }))
        })
    }

    /// An expression whose type is one that the program declares, not one that it guesses.
    fn value(&self, it: &Expression<'_>) -> Option<Value> {
        let Expression::Identifier(id) = it.get_inner_expression() else {
            return self.can_trust(it).then(|| Value::of(it, false));
        };
        let symbol = self.symbol(id);
        let is_in = |all: &FxHashSet<SymbolId>| symbol.is_some_and(|it| all.contains(&it));
        let has_guesses = symbol.is_some_and(|it| self.guesses.contains_key(&it));
        if self.is_guessed(it) || has_guesses || is_in(&self.guessed) {
            return None;
        }
        let is_checked = is_in(&self.doubted) || is_in(&self.compared) || is_in(&self.tested);
        Some(Value::of(it, is_checked))
    }

    /// The same as a question. A program that checks a variable doubts it.
    fn can_trust(&self, it: &Expression<'_>) -> bool {
        if self.is_guessed(it) || self.is_timer(it) {
            return false;
        }
        if let Expression::LogicalExpression(it) = it {
            return [&it.left, &it.right].into_iter().all(|it| match it {
                // It is compared, but that is what this does.
                Expression::Identifier(id) => {
                    let symbol = self.symbol(id);
                    symbol.is_none_or(|it| !self.doubted.contains(&it))
                }
                it => self.can_trust(it),
            });
        }
        let mut root = it.get_inner_expression();
        if let Expression::Identifier(_) = root {
            return self.value(root).is_some_and(|it| !it.is_checked);
        }
        loop {
            root = match root {
                Expression::ChainExpression(it) => match it.expression.as_member_expression() {
                    Some(it) => it.object(),
                    None => return true,
                },
                Expression::AwaitExpression(it) => &it.argument,
                Expression::CallExpression(it) => &it.callee,
                Expression::Identifier(id) => {
                    return self.symbol(id).is_none_or(|it| !self.doubted.contains(&it));
                }
                it => match it.as_member_expression() {
                    Some(it) => it.object(),
                    None => return true,
                },
            }
            .get_inner_expression();
        }
    }

    fn doubt(&mut self, it: &Expression<'_>) {
        if let Expression::Identifier(id) = it.get_inner_expression() {
            self.doubted.extend(self.symbol(id));
        }
        self.doubt_result(it);
    }

    fn compare(&mut self, it: &Expression<'_>) {
        if let Expression::Identifier(id) = it.get_inner_expression() {
            self.compared.extend(self.symbol(id));
        }
        self.doubt_result(it);
    }

    fn doubt_result(&mut self, it: &Expression<'_>) {
        if let Expression::CallExpression(call) = it.get_inner_expression()
            && let Expression::Identifier(id) = call.callee.get_inner_expression()
        {
            let function = self.symbol(id).map(|it| self.scoping.symbol_span(it));
            self.doubted_results.extend(function);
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

    /// Notes the fields of a class that aren't private names.
    fn note_public_fields(&mut self, class: &ClassBody<'_>) {
        let mut start = None;
        let mut fields = Vec::new();
        for element in &class.body {
            match element {
                ClassElement::PropertyDefinition(it) if !it.r#static => {
                    if let PropertyKey::StaticIdentifier(name) = &it.key {
                        fields.push((name.name.to_string(), name.span));
                    }
                }
                ClassElement::MethodDefinition(it) => {
                    let body = it.value.body.as_ref();
                    start = start.or(body.map(|body| body.span.start + 1));
                    let parameters = it.value.params.items.iter();
                    for parameter in parameters.filter(|it| is_property(it)) {
                        let names = parameter.pattern.get_binding_identifiers().into_iter();
                        fields.extend(names.map(|it| (it.name.to_string(), it.span)));
                    }
                }
                _ => {}
            }
        }
        if let Some(start) = start.filter(|_| !fields.is_empty()) {
            self.public_fields.push((start, self.class(), fields));
        }
    }

    /// The name of the class around.
    fn class(&self) -> String {
        self.classes.last().cloned().unwrap_or_default()
    }

    /// Notes a value that a private field gets.
    fn guess_field(&mut self, field: usize, value: &Expression<'_>) {
        let mut guesses = std::mem::take(&mut self.fields[field].guesses);
        guesses.note(self, value);
        self.fields[field].guesses = guesses;
    }

    /// Notes a value that a variable gets.
    fn guess_variable(&mut self, symbol: SymbolId, value: &Expression<'_>) {
        if self.is_guessed(value) {
            let mut guesses = self.guesses.remove(&symbol).unwrap_or_default();
            guesses.note(self, value);
            self.guesses.insert(symbol, guesses);
        }
    }

    /// Whether a comment gives a part of this another type.
    fn has_casts(&self, it: &Expression<'_>) -> bool {
        let span = it.span();
        self.casts
            .iter()
            .any(|at| (span.start..span.end).contains(at))
    }

    /// Notes the name of a function, if that is what a variable or field gets.
    fn note_function(&mut self, name: Span, value: Option<&Expression<'_>>) {
        let start = match value {
            Some(Expression::ArrowFunctionExpression(it)) => it.span.start,
            Some(Expression::FunctionExpression(it)) => it.span.start,
            _ => return,
        };
        self.functions.insert(start, (name, false));
    }

    /// Notes that a function starts, whose body follows. Generators and async functions return
    /// something else than their code does.
    fn enter(&mut self, function: Span, body: Option<&FunctionBody<'_>>, is_plain: bool) {
        let name = self.functions.get(&function.start).filter(|_| is_plain);
        let result = name.zip(body).map(|(&(name, is_getter), body)| {
            self.results.push(ResultOf {
                name,
                is_getter,
                start: body.span.start + 1,
                guesses: Guesses::default(),
            });
            self.results.len() - 1
        });
        self.returning.push(result);
    }
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        if let Declaration::VariableDeclaration(variables) = &it.declaration {
            let declarations = variables.declarations.iter();
            let ids = declarations.flat_map(|it| it.id.get_binding_identifiers());
            let symbols = ids.filter_map(|it| it.symbol_id.get()).collect();
            if variables.declare {
                self.exported.extend::<Vec<_>>(symbols);
            } else {
                self.exports.push((it.span, symbols));
            }
        }
        walk::walk_export_declaration(self, it);
    }

    fn visit_export_specifier(&mut self, it: &ExportSpecifier<'a>) {
        if let ModuleExportName::IdentifierReference(id) = &it.local {
            let reference = id.reference_id.get();
            let symbol = reference.and_then(|it| self.scoping.get_reference(it).symbol_id());
            self.exported.extend(symbol);
        }
        walk::walk_export_specifier(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        for element in &it.body.body {
            if let ClassElement::MethodDefinition(method) = element
                && !method.r#static
                && let Some(this) = &method.value.this_param
                && !is_own_receiver(this, it)
                && let Some(body) = &method.value.body
            {
                self.any_receivers.push(body.span.start + 1);
            }
        }
        let name = it.id.as_ref().map(|id| id.name.to_string());
        self.classes.push(name.unwrap_or_default());
        walk::walk_class(self, it);
        self.classes.pop();
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if let Some(id) = &it.id {
            self.functions.insert(it.span.start, (id.span, false));
        }
        self.enter(it.span, it.body.as_deref(), !it.generator && !it.r#async);
        walk::walk_function(self, it, flags);
        self.returning.pop();
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let body = match &it.body {
            ArrowFunctionBody::FunctionBody(body) => Some(&**body),
            _ => None,
        };
        self.enter(it.span, body, !it.r#async);
        walk::walk_arrow_function_expression(self, it);
        self.returning.pop();
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if let Some(Some(result)) = self.returning.last()
            && let Some(value) = &it.argument
        {
            let mut guesses = std::mem::take(&mut self.results[*result].guesses);
            guesses.note(self, value);
            guesses.has_others |= self.is_timer(value);
            self.results[*result].guesses = guesses;
        }
        walk::walk_return_statement(self, it);
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        if it.kind.is_constructor() {
            self.constructor = it.value.body.as_ref().map(|body| body.span.start + 1);
            self.constructors.push((self.class(), it.span));
        }
        if it.key.is_identifier() && !it.kind.is_constructor() && !it.kind.is_set() {
            let name = (it.key.span(), it.kind.is_get());
            self.functions.insert(it.value.span.start, name);
        }
        walk::walk_method_definition(self, it);
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        if it.key.is_identifier() {
            self.note_function(it.key.span(), it.value.as_ref());
        }
        walk::walk_property_definition(self, it);
    }

    fn visit_class_body(&mut self, it: &ClassBody<'a>) {
        self.note_public_fields(it);
        let mut own = FxHashMap::default();
        for element in &it.body {
            if let Some(PropertyKey::PrivateIdentifier(key)) = element.property_key() {
                let name = key.name.to_string();
                let index = *own.entry(name.clone()).or_insert_with(|| {
                    let class = self.classes.last().cloned().unwrap_or_default();
                    self.fields.push(PrivateField {
                        class,
                        name,
                        ..PrivateField::default()
                    });
                    self.fields.len() - 1
                });
                if let ClassElement::PropertyDefinition(it) = element
                    && !it.r#static
                {
                    self.fields[index].declared = Some(key.span);
                    if let Some(value) = &it.value {
                        self.guess_field(index, value);
                    }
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
        if is_property(it) {
            // It is a property too, which keeps its name.
            for symbol in it.pattern.get_binding_identifiers() {
                if let (Some(symbol), Some(body)) = (symbol.symbol_id.get(), self.constructor) {
                    self.properties.insert(symbol, body);
                }
            }
        }
        if it.initializer.is_none()
            && let BindingPattern::BindingIdentifier(id) = &it.pattern
        {
            self.parameters.extend(id.symbol_id.get());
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
        if let BindingPattern::BindingIdentifier(id) = &it.id {
            self.note_function(id.span, it.init.as_ref());
        }
        if let Some(init) = &it.init {
            let is_timer = self.is_timer(init);
            match &it.id {
                BindingPattern::BindingIdentifier(id) if !is_timer => {
                    if let Some(symbol) = id.symbol_id.get() {
                        self.guess_variable(symbol, init);
                    }
                }
                id if is_timer || self.is_guessed(init) => {
                    for id in id.get_binding_identifiers() {
                        self.doubted.extend(id.symbol_id.get());
                        self.guessed.extend(id.symbol_id.get());
                    }
                }
                _ => {}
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
                    self.guessed.extend(id.symbol_id.get());
                }
            }
        }
        walk::walk_for_of_statement(self, it);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &it.left
            && let Some(symbol) = self.symbol(id)
        {
            if self.is_timer(&it.right) {
                self.doubted.insert(symbol);
                self.guessed.insert(symbol);
            }
            self.guess_variable(symbol, &it.right);
        }
        if let AssignmentTarget::PrivateFieldExpression(target) = &it.left
            && let Some(field) = self.field(&target.field.name)
        {
            self.guess_field(field, &it.right);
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

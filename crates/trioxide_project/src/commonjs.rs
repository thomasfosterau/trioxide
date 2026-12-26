//! `CommonJS` files as ES modules, for programs that are compiled whole.
//!
//! A file `a.js` becomes two modules. `a?commonjs.js` has its code in the function that Node
//! wraps it in, and only registers it, so that `require` decides when it runs. `a.js` itself,
//! which is what ES modules import, runs it and exports `module.exports`, and the names that Node
//! finds in the source.
//!
//! The file that a program starts with runs at once, so if its code means the same there, it is at
//! the top of `a.js`: what is known of a module's functions and classes isn't of a function's.

use std::{fmt::Write as _, path::Path};

use crate::call_targets::has_target;
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrowFunctionExpression, AssignmentExpression, AssignmentTarget, BindingPattern,
    CallExpression, Class, ClassElement, Expression, Function, IdentifierReference,
    ImportSpecifier, NewTarget, ObjectExpression, ObjectMethodKind, ObjectPropertyKind, Program,
    PropertyKey, ReturnStatement, Statement, StaticMemberExpression, ThisExpression,
    VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::SourceType;
use oxc_syntax::{
    module_record::ExportExportName, reference::ReferenceId, scope::ScopeFlags, symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::{
    IMPORT_TYPES,
    sloppy::{SLOPPY_CODE, SLOPPY_START},
};

/// What the wrapper gives the code of a `CommonJS` file.
const PARAMETERS: [&str; 5] = ["exports", "require", "module", "__filename", "__dirname"];

/// The modules that are part of Node, which win over packages with their names.
const BUILT_IN: &[&str] = &[
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "dns/promises",
    "domain",
    "events",
    "fs",
    "fs/promises",
    "http",
    "http2",
    "https",
    "inspector",
    "inspector/promises",
    "module",
    "net",
    "os",
    "path",
    "path/posix",
    "path/win32",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "readline/promises",
    "repl",
    "stream",
    "stream/consumers",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "sys",
    "timers",
    "timers/promises",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "util/types",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];

/// The name of one of Node's modules, without `node:`.
pub(crate) fn built_in(specifier: &str) -> Option<&str> {
    match specifier.strip_prefix("node:") {
        Some(name) => Some(name),
        None => BUILT_IN.contains(&specifier).then_some(specifier),
    }
}

/// What a file requires, and what it exports.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// The constant specifiers that it requires, in source order.
    pub requires: Vec<String>,
    /// The names that Node lets ES modules import.
    pub names: Vec<String>,
    /// What it passes on the names of.
    pub reexports: Vec<String>,
    /// Whether its code isn't strict.
    pub is_sloppy: bool,
    /// Where the code says `this` for its exports, if it can be at the top of an ES module.
    pub at_top: Option<Vec<u32>>,
}

/// What stands for `this` at the top of an entry. It is as long, so that nothing moves.
const TOP_THIS: &str = "$ths";

/// Looks for what only means something in the function that Node wraps a file in.
struct Top {
    /// Where `this` is.
    this: Vec<u32>,
    /// How many arrow functions are around, which have what they return for themselves.
    arrows: u32,
    needs_function: bool,
}

impl<'a> Visit<'a> for Top {
    fn visit_this_expression(&mut self, it: &ThisExpression) {
        self.this.push(it.span.start);
    }
    fn visit_return_statement(&mut self, _: &ReturnStatement<'a>) {
        self.needs_function |= self.arrows == 0;
    }
    fn visit_new_target(&mut self, _: &NewTarget) {
        self.needs_function = true;
    }
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.needs_function |= it.name == "arguments";
    }
    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.arrows += 1;
        walk::walk_arrow_function_expression(self, it);
        self.arrows -= 1;
    }
    fn visit_class(&mut self, it: &Class<'a>) {
        self.visit_decorators(&it.decorators);
        if let Some(heritage) = &it.heritage {
            self.visit_class_heritage(heritage);
        }
        for element in &it.body.body {
            // Its fields and static blocks have a `this` of their own.
            match element {
                ClassElement::MethodDefinition(it) => {
                    self.visit_decorators(&it.decorators);
                    self.visit_property_key(&it.key);
                }
                ClassElement::PropertyDefinition(it) => {
                    self.visit_decorators(&it.decorators);
                    self.visit_property_key(&it.key);
                }
                ClassElement::AccessorProperty(it) => {
                    self.visit_decorators(&it.decorators);
                    self.visit_property_key(&it.key);
                }
                ClassElement::StaticBlock(_) | ClassElement::TSIndexSignature(_) => {}
            }
        }
    }
}

fn is_required(program: &Program<'_>) -> bool {
    struct Finder {
        found: bool,
    }
    impl<'a> Visit<'a> for Finder {
        fn visit_this_expression(&mut self, _: &ThisExpression) {
            self.found = true;
        }
        fn visit_return_statement(&mut self, _: &ReturnStatement<'a>) {
            self.found = true;
        }
        fn visit_new_target(&mut self, _: &NewTarget) {
            self.found = true;
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_class_body(&mut self, _: &oxc_ast::ast::ClassBody<'a>) {}
    }
    let mut finder = Finder { found: false };
    finder.visit_program(program);
    finder.found
}

/// What a file has of `CommonJS`, if it is one. `is_entry` says whether the program starts with
/// it: such a file is only wrapped if that makes a difference.
pub(crate) fn find(
    source: &str,
    source_type: SourceType,
    has_module_extension: bool,
    is_entry: bool,
) -> Option<Found> {
    if has_module_extension {
        return None;
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type.with_unambiguous(true))
        .with_options(ParseOptions {
            build_module_record: true,
            ..ParseOptions::default()
        })
        .parse();
    let has_module_syntax = parsed.module_record.is_some_and(|it| it.has_module_syntax)
        || parsed.program.body.iter().any(|statement| {
            matches!(
                statement,
                Statement::TSImportEqualsDeclaration(_) | Statement::TSExportAssignment(_)
            )
        });
    if has_module_syntax {
        return None;
    }
    let parsed = Parser::new(&allocator, source, source_type.with_commonjs(true)).parse();
    let semantic = SemanticBuilder::new().build(&parsed.program).semantic;
    let unresolved = semantic.scoping().root_unresolved_references();
    let is_used = PARAMETERS
        .iter()
        .chain(&["arguments"])
        .any(|name| unresolved.contains_key(*name))
        || has_parameter(semantic.scoping(), true);
    // What compilers make of TypeScript is strict.
    let is_sloppy = !source_type.is_typescript()
        && !parsed
            .program
            .directives
            .iter()
            .any(oxc_ast::ast::Directive::is_use_strict);
    if (is_entry || source_type.is_typescript())
        && !is_used
        && !is_required(&parsed.program)
        && !(is_sloppy && needs_sloppy(source, source_type, &parsed.program, semantic.scoping()))
    {
        return None;
    }
    let require = unresolved.get("require");
    let require = require.into_iter().flatten().copied().collect();
    let at_top = (is_entry && !is_sloppy)
        .then(|| top_this(source, source_type, &parsed.program, semantic.scoping()))
        .flatten();
    Some(Found {
        is_sloppy,
        at_top,
        ..scan(&parsed.program, require, true)
    })
}

/// Whether the code declares a name that the wrapper has too, or a `var`, which keeps its value.
fn has_parameter(scoping: &Scoping, is_var: bool) -> bool {
    let own = scoping.get_bindings(scoping.root_scope_id());
    own.iter().any(|(name, symbol)| {
        PARAMETERS.iter().any(|parameter| name == parameter)
            && (!is_var
                || scoping
                    .symbol_flags(*symbol)
                    .is_function_scoped_declaration())
    })
}

/// Where strict code says `this` for its exports, if it means the same at the top of an ES module
/// that has what the wrapper gives as variables.
fn top_this(
    source: &str,
    source_type: SourceType,
    program: &Program<'_>,
    scoping: &Scoping,
) -> Option<Vec<u32>> {
    if OWN_NAMES.iter().any(|name| source.contains(name))
        || has_parameter(scoping, false)
        || !is_module_code(source, source_type)
    {
        return None;
    }
    let mut top = Top {
        this: Vec::new(),
        arrows: 0,
        needs_function: false,
    };
    top.visit_program(program);
    (!top.needs_function).then_some(top.this)
}

/// Whether a file without anything of `CommonJS` obviously needs sloppy mode: it is no strict code,
/// makes global variables, or asks for what called a function, which strict ones don't say.
fn needs_sloppy(
    source: &str,
    source_type: SourceType,
    program: &Program<'_>,
    scoping: &Scoping,
) -> bool {
    let mut unresolved = scoping.root_unresolved_references().values().flatten();
    if unresolved.any(|id| scoping.get_reference(*id).is_write()) || source.contains(".caller") {
        return true;
    }
    let mut calls = CallArguments {
        scoping,
        functions: FxHashSet::default(),
        read: Vec::new(),
    };
    if source.contains(".arguments") {
        calls.visit_program(program);
    }
    calls.read.iter().any(|it| calls.functions.contains(it))
        || has_target(source)
        || !is_module_code(source, source_type)
}

/// Finds `f.arguments` of functions. Other objects often have such a property too.
struct CallArguments<'s> {
    scoping: &'s Scoping,
    functions: FxHashSet<SymbolId>,
    /// The variables that `arguments` is read of.
    read: Vec<SymbolId>,
}

impl<'a> Visit<'a> for CallArguments<'_> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let id = it.id.as_ref().and_then(|id| id.symbol_id.get());
        self.functions.extend(id);
        walk::walk_function(self, it, flags);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(Expression::FunctionExpression(_))) =
            (&it.id, &it.init)
        {
            self.functions.extend(id.symbol_id.get());
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if it.property.name == "arguments"
            && let Expression::Identifier(object) = &it.object
        {
            let reference = object.reference_id.get();
            let symbol = reference.and_then(|it| self.scoping.get_reference(it).symbol_id());
            self.read.extend(symbol);
        }
        walk::walk_static_member_expression(self, it);
    }
}

/// Whether the code of a file is allowed in an ES module.
fn is_module_code(source: &str, source_type: SourceType) -> bool {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type.with_module(true)).parse();
    let semantic = SemanticBuilder::new().with_check_syntax_error(true);
    parsed.diagnostics.is_empty() && semantic.build(&parsed.program).diagnostics.is_empty()
}

/// What an ES module requires with functions that `createRequire` made for it, or takes from
/// `process.getBuiltinModule`.
pub(crate) fn find_created(source: &str, source_type: SourceType) -> Vec<String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    scan(&parsed.program, FxHashSet::default(), false).requires
}

fn scan(program: &Program<'_>, require: FxHashSet<ReferenceId>, is_commonjs: bool) -> Found {
    let mut scanner = Scanner {
        is_commonjs,
        require,
        makers: FxHashSet::from_iter(["createRequire".to_owned()]),
        created: FxHashSet::default(),
        givers: FxHashSet::default(),
        variables: FxHashMap::default(),
        found: Found::default(),
    };
    scanner.visit_program(program);
    scanner.found
}

struct Scanner {
    is_commonjs: bool,
    /// The uses of the wrapper's `require`.
    require: FxHashSet<ReferenceId>,
    /// What the file calls `createRequire`.
    makers: FxHashSet<String>,
    /// The variables with functions that `createRequire` made.
    created: FxHashSet<String>,
    /// The functions that return one of those, as bundlers write to make it when it is needed.
    givers: FxHashSet<String>,
    /// The variables that hold a required module, for Babel's `export *`.
    variables: FxHashMap<String, String>,
    found: Found,
}

fn constant(argument: Option<&Argument<'_>>) -> Option<String> {
    match argument?.as_expression()?.get_inner_expression() {
        Expression::StringLiteral(it) => Some(it.value.as_str()?.to_owned()),
        Expression::TemplateLiteral(it) if it.expressions.is_empty() => {
            Some(it.quasis.first()?.value.cooked?.as_str()?.to_owned())
        }
        _ => None,
    }
}

/// The name of a property, unless it's computed.
fn static_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(it) => Some(it.name.to_string()),
        PropertyKey::StaticStringLiteral(it) => Some(it.value.as_str()?.to_owned()),
        _ => None,
    }
}

fn is_name(expression: &Expression<'_>, name: &str) -> bool {
    matches!(expression, Expression::Identifier(it) if it.name == name)
}

/// `exports` or `module.exports`.
fn is_exports(expression: &Expression<'_>) -> bool {
    match expression {
        Expression::StaticMemberExpression(it) => {
            it.property.name == "exports" && is_name(&it.object, "module")
        }
        expression => is_name(expression, "exports"),
    }
}

fn callee_name<'e>(call: &'e CallExpression<'_>) -> Option<&'e str> {
    match call.callee.get_inner_expression() {
        Expression::Identifier(it) => Some(&it.name),
        Expression::StaticMemberExpression(it) => Some(&it.property.name),
        // `(0, tslib.__exportStar)(…)`
        Expression::SequenceExpression(it) => match it.expressions.last()? {
            Expression::StaticMemberExpression(it) => Some(&it.property.name),
            _ => None,
        },
        _ => None,
    }
}

/// Whether an object describes a property whose value Node's scanner trusts to be there.
fn is_plain_descriptor(object: &ObjectExpression<'_>) -> bool {
    let mut properties = object.properties.iter();
    let mut next = properties.next();
    if let Some(ObjectPropertyKind::ObjectProperty(it)) = next
        && static_name(&it.key).as_deref() == Some("enumerable")
        && matches!(&it.value, Expression::BooleanLiteral(it) if it.value)
    {
        next = properties.next();
    }
    let Some(property) = next else {
        return false;
    };
    match property {
        ObjectPropertyKind::ObjectProperty(it) => match static_name(&it.key).as_deref() {
            Some("value") => true,
            Some("get") => {
                matches!(&it.value, Expression::FunctionExpression(it) if returns_member(it))
            }
            _ => false,
        },
        ObjectPropertyKind::MethodProperty(it) => {
            it.kind == ObjectMethodKind::Method
                && static_name(&it.key).as_deref() == Some("get")
                && returns_member(&it.value)
        }
        ObjectPropertyKind::SpreadProperty(_) => false,
    }
}

/// Whether a function only returns a variable or a property of one.
fn returns_member(function: &Function<'_>) -> bool {
    let body = function.body.as_ref().map(|body| &body.statements[..]);
    let Some([Statement::ReturnStatement(it)]) = body else {
        return false;
    };
    match &it.argument {
        Some(Expression::Identifier(_)) => true,
        Some(Expression::StaticMemberExpression(it)) => {
            matches!(it.object, Expression::Identifier(_))
        }
        Some(Expression::ComputedMemberExpression(it)) => {
            matches!(it.object, Expression::Identifier(_))
                && matches!(it.expression, Expression::StringLiteral(_))
        }
        _ => false,
    }
}

impl Scanner {
    fn name(&mut self, name: impl Into<String>) {
        let name = name.into();
        if !self.found.names.contains(&name) {
            self.found.names.push(name);
        }
    }

    fn is_require(&self, callee: &Expression<'_>) -> bool {
        match callee.get_inner_expression() {
            Expression::Identifier(it) => self.is_require_name(it),
            Expression::StaticMemberExpression(it) => match &*it.property.name {
                // Of `module`, whatever the file calls it.
                "require" => self.is_commonjs,
                "resolve" => self.is_require(&it.object),
                _ => false,
            },
            Expression::CallExpression(it) => self.is_created(it),
            _ => false,
        }
    }

    /// Whether a call gives a function that `createRequire` made.
    fn is_created(&self, call: &CallExpression<'_>) -> bool {
        callee_name(call).is_some_and(|name| self.makers.contains(name))
            || matches!(call.callee.get_inner_expression(), Expression::Identifier(it)
                if self.givers.contains(&*it.name))
    }

    fn is_require_name(&self, it: &IdentifierReference<'_>) -> bool {
        it.reference_id
            .get()
            .is_some_and(|id| self.require.contains(&id))
            || self.created.contains(&*it.name)
    }

    /// The specifier of `require("…")`, or of what a helper of Babel's or TypeScript's wraps.
    fn required(&self, expression: &Expression<'_>) -> Option<String> {
        let Expression::CallExpression(call) = expression.get_inner_expression() else {
            return None;
        };
        if self.is_require(&call.callee) {
            return constant(call.arguments.first());
        }
        self.required(call.arguments.first()?.as_expression()?)
    }

    /// The names of `module.exports = { a, b, c: 1 }`, up to the first with a value of its own,
    /// which is where Node's scanner stops.
    fn names_of_object(&mut self, object: &ObjectExpression<'_>) {
        for property in &object.properties {
            match property {
                ObjectPropertyKind::ObjectProperty(it) => {
                    let Some(name) = static_name(&it.key) else {
                        return;
                    };
                    self.name(name);
                    if !it.shorthand {
                        return;
                    }
                }
                ObjectPropertyKind::MethodProperty(it) => {
                    if it.kind == ObjectMethodKind::Method
                        && let Some(name) = static_name(&it.key)
                    {
                        self.name(name);
                    }
                    return;
                }
                ObjectPropertyKind::SpreadProperty(it) => match &it.argument {
                    Expression::Identifier(_) => {}
                    other => match self.required(other) {
                        Some(specifier) => self.found.reexports.push(specifier),
                        None => return,
                    },
                },
            }
        }
    }

    /// `Object.keys(x).forEach(key => { … exports[key] = x[key] })`, Babel's `export *`.
    fn names_of_keys(&mut self, call: &CallExpression<'_>) {
        if let Expression::StaticMemberExpression(callee) = &call.callee
            && callee.property.name == "forEach"
            && let Expression::CallExpression(keys) = &callee.object
            && callee_name(keys) == Some("keys")
            && let Some(Argument::Identifier(from)) = keys.arguments.first()
            && let Some(specifier) = self.variables.get(&*from.name)
            && let Some(Argument::FunctionExpression(function)) = call.arguments.first()
            && let Some(body) = &function.body
        {
            let mut finder = CopyFinder { found: false };
            finder.visit_function_body(body);
            if finder.found {
                self.found.reexports.push(specifier.clone());
            }
        }
    }
}

/// Finds what gives `exports` a property with a computed name.
struct CopyFinder {
    found: bool,
}

impl<'a> Visit<'a> for CopyFinder {
    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if let AssignmentTarget::ComputedMemberExpression(target) = &it.left {
            self.found |= is_exports(&target.object);
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if callee_name(it) == Some("defineProperty")
            && let Some(object) = it.arguments.first().and_then(Argument::as_expression)
        {
            self.found |= is_exports(object);
        }
        walk::walk_call_expression(self, it);
    }
}

impl<'a> Visit<'a> for Scanner {
    fn visit_import_specifier(&mut self, it: &ImportSpecifier<'a>) {
        if it.imported.name() == "createRequire" {
            self.makers.insert(it.local.name.to_string());
        }
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        walk::walk_function(self, it, flags);
        let returned = it.body.iter().flat_map(|body| &body.statements);
        let mut returned = returned.filter_map(|statement| match statement {
            Statement::ReturnStatement(it) => it.argument.as_ref(),
            _ => None,
        });
        if let Some(id) = &it.id
            && returned.any(|it| match it.get_inner_expression() {
                Expression::Identifier(it) => self.created.contains(&*it.name),
                Expression::CallExpression(it) => self.is_created(it),
                _ => false,
            })
        {
            self.givers.insert(id.name.to_string());
        }
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.id
            && let Some(init) = &it.init
        {
            if let Expression::CallExpression(call) = init.get_inner_expression()
                && self.is_created(call)
            {
                self.created.insert(id.name.to_string());
            } else if let Some(specifier) = self.required(init) {
                self.variables.insert(id.name.to_string(), specifier);
            }
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if self.is_require(&it.callee)
            && let Some(specifier) = constant(it.arguments.first())
            && !self.found.requires.contains(&specifier)
        {
            self.found.requires.push(specifier);
        }
        match callee_name(it) {
            Some("getBuiltinModule")
                if let Some(specifier) = constant(it.arguments.first())
                    && built_in(&specifier).is_some()
                    && !self.found.requires.contains(&specifier) =>
            {
                self.found.requires.push(specifier);
            }
            Some("__exportStar" | "__export")
                if let Some(first) = it.arguments.first().and_then(Argument::as_expression)
                    && let Some(specifier) = self.required(first) =>
            {
                self.found.reexports.push(specifier);
            }
            Some("defineProperty")
                if let [object, name, Argument::ObjectExpression(descriptor)] =
                    &it.arguments[..]
                    && object.as_expression().is_some_and(is_exports)
                    && let Some(name) = constant(Some(name))
                    && is_plain_descriptor(descriptor) =>
            {
                self.name(name);
            }
            Some("forEach") => self.names_of_keys(it),
            _ => {}
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if it.operator.is_assign() {
            match &it.left {
                AssignmentTarget::StaticMemberExpression(target)
                    if target.property.name == "exports" && is_name(&target.object, "module") =>
                {
                    match &it.right {
                        Expression::ObjectExpression(object) => {
                            self.found.reexports.clear();
                            self.names_of_object(object);
                        }
                        right => {
                            self.found.reexports.clear();
                            if let Expression::CallExpression(call) = right
                                && self.is_require(&call.callee)
                                && let Some(specifier) = constant(call.arguments.first())
                            {
                                self.found.reexports.push(specifier);
                            }
                        }
                    }
                }
                AssignmentTarget::StaticMemberExpression(target) if is_exports(&target.object) => {
                    self.name(target.property.name.to_string());
                }
                AssignmentTarget::ComputedMemberExpression(target)
                    if is_exports(&target.object) =>
                {
                    if let Expression::StringLiteral(name) = &target.expression
                        && let Some(name) = name.value.as_str()
                    {
                        self.name(name);
                    }
                }
                _ => {}
            }
        }
        walk::walk_assignment_expression(self, it);
    }
}

/// What a `require` with a constant specifier gives.
#[derive(Debug)]
pub(crate) enum Required {
    /// A module of Node's, if the program can have it.
    BuiltIn(String),
    /// The module that registers a `CommonJS` file.
    Wrapped(String),
    /// An ES module, and where it is from the directory of the file that requires it.
    Module { path: String, relative: String },
}

/// The start of a module: imports of what it requires, and code that tells the runtime of them.
pub(crate) fn links(required: &[(String, Required)]) -> (String, String) {
    let mut imports = String::new();
    let mut wrapped = String::new();
    let mut modules = String::new();
    let mut built_in = String::new();
    for (index, (specifier, required)) in required.iter().enumerate() {
        let specifier = quote(specifier);
        let _ = match required {
            Required::BuiltIn(name) => {
                let _ = write!(
                    imports,
                    "import $commonjs{index} from{};",
                    quote(&format!("{REQUIRE}{name}"))
                );
                write!(built_in, "{}:()=>$commonjs{index},", quote(name))
            }
            Required::Wrapped(path) => {
                let _ = write!(
                    imports,
                    "import{{$module as $commonjs{index}}}from{};",
                    quote(path)
                );
                write!(wrapped, "{specifier}:()=>$commonjs{index},")
            }
            Required::Module { path, relative } => write!(
                modules,
                "{specifier}:[{},()=>import({})],",
                quote(relative),
                quote(&format!("{REQUIRE}{path}"))
            ),
        };
    }
    (
        imports,
        format!("{{{wrapped}}},{{{modules}}},{{{built_in}}}"),
    )
}

/// What the translation to Rust knows the specifiers of `require` by.
pub(crate) const REQUIRE: &str = "require:";
const RUNTIME: &str = "global:internal/commonjs";
/// What an entry's module calls what the runtime made for it.
const ENTRY: &str = "$entry";
/// What the names start with that an entry's module has besides its code's.
const OWN_NAMES: [&str; 7] = [
    TOP_THIS,
    ENTRY,
    "$enter",
    "$pick",
    "$exports",
    "$name",
    "$commonjs",
];

/// The module that registers the file. Nothing comes before the code but on its first line.
/// Returns how long that is, too.
pub(crate) fn wrap(
    source: &str,
    required: &[(String, Required)],
    is_sloppy: bool,
) -> (String, u32) {
    let (imports, links) = links(required);
    let (start, define) = if is_sloppy {
        (SLOPPY_START, "$sloppy")
    } else {
        ("import{define as $define}from", "$define")
    };
    let start = format!(
        "{start}\"{RUNTIME}\";{imports}export const $module={define}(\
         import.meta.filename,{links},{SLOPPY_CODE}"
    );
    let source = without_hashbang(source);
    let length = u32::try_from(start.len()).expect("a program is smaller than 4 GB");
    (format!("{start}{source}\n}});\n"), length)
}

/// The ES module that stands for the file.
pub(crate) fn facade(wrapped: &str, names: &[String], is_entry: bool) -> String {
    let pick = if names.is_empty() {
        ""
    } else {
        ",pick as $pick"
    };
    let start = format!(
        "import{{evaluate{pick}}}from\"{RUNTIME}\";import{{$module}}from{};\nconst \
         $exports=evaluate($module,{is_entry});\n",
        quote(wrapped)
    );
    export(start, names)
}

/// The ES module that stands for the file that a program starts with, if its code can be at the
/// top of it. Returns how much comes before the code, too.
pub(crate) fn entry(
    source: &str,
    this: &[u32],
    required: &[(String, Required)],
    names: &[String],
) -> (String, u32) {
    let (imports, links) = links(required);
    let pick = if names.is_empty() {
        ""
    } else {
        ",pick as $pick"
    };
    let start = format!(
        "import{{enter as $enter{pick}}}from\"{RUNTIME}\";{imports}\
         const {ENTRY}=$enter(import.meta.filename,{links}),{TOP_THIS}={ENTRY}.exports;\
         let{{{}}}={ENTRY};",
        PARAMETERS.join(",")
    );
    let length = u32::try_from(start.len()).expect("a program is smaller than 4 GB");
    let mut code = source.to_owned();
    for &at in this {
        let at = at as usize;
        code.replace_range(at..at + TOP_THIS.len(), TOP_THIS);
    }
    let code = without_hashbang(&code);
    let end = format!("{start}{code}\nconst $exports={ENTRY}.finish();\n");
    (export(end, names), length)
}

/// Adds the exports of `$exports` to a module.
fn export(mut module: String, names: &[String]) -> String {
    module.push_str("export default $exports;\n");
    for (index, name) in names.iter().enumerate() {
        let name = quote(name);
        let _ = writeln!(
            module,
            "const $name{index}=$pick($exports,{name});export{{$name{index} as {name}}};"
        );
    }
    module
}

/// An ES module that requires without being `CommonJS`, with what it does.
pub(crate) fn link(source: &str, required: &[(String, Required)]) -> (String, u32) {
    let (imports, links) = links(required);
    let start = format!(
        "import{{link as $link}}from\"{RUNTIME}\";{imports}$link(import.meta.filename,{links});"
    );
    let source = without_hashbang(source);
    let length = u32::try_from(start.len()).expect("a program is smaller than 4 GB");
    (format!("{start}{source}"), length)
}

/// The code of the file that JSON would be.
pub(crate) fn json(source: &str) -> String {
    let source = source.trim_start_matches('\u{feff}');
    format!("module.exports=JSON.parse({});", quote(source))
}

/// What `require` gives of an ES module that says nothing of being one: its exports, and that.
pub(crate) fn marked(path: &str) -> String {
    let path = quote(path);
    format!("export*from{path};export{{default}}from{path};export const __esModule=true;\n")
}

/// The module that only has the default export of another.
pub(crate) fn same_default(path: &str) -> String {
    format!("export{{default}}from{};\n", quote(path))
}

/// The names an ES module exports itself, and whether it does more than that.
pub(crate) fn needs_mark(source: &str, source_type: SourceType) -> bool {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type)
        .with_options(ParseOptions {
            build_module_record: true,
            ..ParseOptions::default()
        })
        .parse();
    let Some(record) = parsed.module_record else {
        return false;
    };
    let has = |name: &str| {
        let local = record.local_export_entries.iter();
        let mut entries = local.chain(&record.indirect_export_entries);
        entries.any(|entry| match &entry.export_name {
            ExportExportName::Name(own) => own.name == name,
            ExportExportName::Default(_) => name == "default",
            ExportExportName::Null => false,
        })
    };
    has("default") && !has("__esModule") && !has("module.exports")
}

fn without_hashbang(source: &str) -> String {
    let source = source.trim_start_matches('\u{feff}');
    match source.strip_prefix("#!") {
        Some(rest) => format!("//{rest}"),
        None => source.to_owned(),
    }
}

fn quote(text: &str) -> String {
    serde_json::to_string(text)
        .expect("text is JSON")
        // Line ends in JSON, but not everything that reads JavaScript knows.
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

const MARK: &str = "?commonjs";
const MARKED_MODULE: &str = "?module";

fn with_mark(path: &Path, mark: &str) -> std::path::PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let name = match &*extension {
        "json" => format!("{stem}?commonjs.json.js"),
        extension => format!("{stem}{mark}.{extension}"),
    };
    path.with_file_name(name)
}

/// The path of the module that registers a file.
pub(crate) fn wrapped_path(path: &Path) -> std::path::PathBuf {
    with_mark(path, MARK)
}

/// The path of [`marked`].
pub(crate) fn marked_path(path: &Path) -> std::path::PathBuf {
    with_mark(path, MARKED_MODULE)
}

/// The path of the module that an import with the attribute `type` gives.
pub(crate) fn typed_path(path: &Path, kind: &str) -> std::path::PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{name}?{kind}.js"))
}

/// The module that an import with the attribute `type` gives of a file.
pub(crate) fn typed(kind: &str, content: &[u8]) -> String {
    let text = String::from_utf8_lossy(content);
    let text = text.trim_start_matches('\u{feff}');
    match kind {
        "json" => format!("export default JSON.parse({});\n", quote(text)),
        "text" => format!("export default {};\n", quote(text)),
        _ => {
            let mut digits = String::new();
            for byte in content {
                let _ = write!(digits, "{byte:02x}");
            }
            format!(
                "export default new Uint8Array(Uint8Array.fromHex(\"{digits}\").buffer.transferToImmutable());\n"
            )
        }
    }
}

/// Which file a module stands for that only the program has.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Virtual {
    /// The code of a `CommonJS` file.
    Wrapped(std::path::PathBuf),
    /// An ES module as `require` gives it.
    Marked(std::path::PathBuf),
    /// What an import with this `type` gives of the file.
    Typed(&'static str, std::path::PathBuf),
}

/// What `path` stands for, if it isn't a file.
pub(crate) fn virtual_path(path: &Path) -> Option<Virtual> {
    let name = path.file_name()?.to_str()?;
    if let Some((file, kind)) = name.strip_suffix(".js").and_then(|it| it.rsplit_once('?'))
        && let Some(kind) = IMPORT_TYPES.into_iter().find(|known| *known == kind)
    {
        return Some(Virtual::Typed(kind, path.with_file_name(file)));
    }
    if let Some((stem, extension)) = name.rsplit_once("?commonjs.") {
        let extension = extension
            .strip_suffix("json.js")
            .map_or(extension, |_| "json");
        let file = path.with_file_name(format!("{stem}.{extension}"));
        return Some(Virtual::Wrapped(file));
    }
    let (stem, extension) = name.rsplit_once("?module.")?;
    let file = path.with_file_name(format!("{stem}.{extension}"));
    Some(Virtual::Marked(file))
}

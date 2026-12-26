//! Lowering the entry module to `main.rs`.
//!
//! Module-level statements run in order in `main`; module variables become thread-local
//! [`Global`](../../trioxide_node/struct.Global.html)s and functions become Rust functions.
//! The request handler and the `listen` callback are lowered after the module's statements,
//! when every module variable's type is known.

mod expr;
mod stmt;

use std::fmt::Write as _;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrowFunctionBody, Declaration, Expression, FormalParameters, Function, FunctionBody,
    ImportDeclaration, ImportDeclarationSpecifier, ImportOrExportKind, Statement, TSType,
    TSTypeAnnotation, TSTypeName, VariableDeclaration, VariableDeclarationKind,
};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::GetSpan as _;
use oxc_syntax::{reference::ReferenceId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::{Diagnostic, ModuleId, Span};
use trioxide_rust::SourceModule;

use crate::{
    Input, NativeProgram,
    numeric::{self, Numeric, NumericFn},
    value::Type,
};

const CODE: &str = "trioxide(native-unsupported)";

/// A construct that can't be compiled.
#[derive(Debug)]
struct Unsupported {
    span: Span,
    message: String,
}

type Lowered<T> = Result<T, Unsupported>;

fn unsupported<T>(span: Span, message: impl Into<String>) -> Lowered<T> {
    Err(Unsupported {
        span,
        message: message.into(),
    })
}

/// Something imported from Node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Builtin {
    /// The `node:http` module object.
    Http,
    /// `createServer` from `node:http`.
    CreateServer,
    /// `setTimeout` from `node:timers/promises`.
    Sleep,
}

/// A function of the entry module that is lowered here.
#[derive(Debug, Clone)]
struct ServerFn {
    name: String,
    /// Position among the module's functions.
    index: usize,
    params: Vec<Type>,
    ret: Type,
    is_async: bool,
}

/// What a name in the entry module stands for.
#[derive(Debug, Clone)]
enum Binding {
    Local {
        name: String,
        ty: Type,
        constant: bool,
    },
    Global {
        /// The `static`.
        name: String,
        js: String,
        ty: Type,
        constant: bool,
    },
    /// A module-level server. Its Rust variable is local to `main`.
    Server {
        name: String,
    },
    Function(ServerFn),
    Numeric(NumericFn),
    Builtin(Builtin),
    /// Known, but can't be used; the message says why. Empty if an error already did.
    Unusable(String),
}

/// The function being lowered.
#[derive(Debug, Clone, Default)]
struct Context {
    /// Module-level code.
    module: bool,
    is_async: bool,
    /// What `return` returns. `None`: the result is ignored (handlers, module code).
    ret: Option<Type>,
    /// Its [`ServerFn::index`], if it has one.
    index: Option<usize>,
    /// Inside a `for await` over a request.
    reading_body: bool,
    /// In a function given to `listen`, which runs before any request.
    listening: bool,
}

/// A function passed to `createServer` or `listen`, lowered after the module's statements.
struct Deferred<'a> {
    name: String,
    params: &'a FormalParameters<'a>,
    body: Body<'a>,
    is_async: bool,
    types: Vec<Type>,
    listening: bool,
}

#[derive(Clone, Copy)]
enum Body<'a> {
    Block(&'a FunctionBody<'a>),
    Expression(&'a Expression<'a>),
}

struct Lowerer<'a> {
    source: &'a str,
    semantic: Semantic<'a>,
    bindings: FxHashMap<SymbolId, Binding>,
    /// Rust names of items and generated variables.
    names: FxHashSet<String>,
    /// `static`s of the module's variables.
    globals: Vec<(String, Type)>,
    deferred: Vec<Deferred<'a>>,
    context: Context,
    errors: Vec<Unsupported>,
    /// See [`NativeProgram::shared`]. Module variables only hold values that don't change, so
    /// it's the assignments to them that matter.
    shared: Vec<(Span, String)>,
}

pub fn lower(input: &Input<'_>) -> Result<NativeProgram, Vec<Diagnostic>> {
    let entry = input
        .modules
        .iter()
        .find(|module| module.id == input.entry)
        .expect("the entry is one of the modules");
    let mut diagnostics = Vec::new();
    for module in input.modules.iter().filter(|m| m.id != input.entry) {
        if let Some(span) = numeric::load_effect(module) {
            diagnostics.push(
                Diagnostic::error(
                    "modules a native server imports can only declare functions, types and \
                     numeric constants",
                )
                .with_code(CODE)
                .with_file(module.path)
                .with_label(span, None),
            );
        }
    }

    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, entry.source, entry.source_type).parse();
    let program = allocator.alloc(parsed.program);
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(program);
    let syntax_errors: Vec<Diagnostic> = parsed
        .diagnostics
        .iter()
        .chain(&semantic.diagnostics)
        .map(|error| Diagnostic::from_oxc(error, Some(entry.path.to_path_buf())))
        .collect();
    if !syntax_errors.is_empty() {
        return Err(syntax_errors);
    }

    let mut lowerer = Lowerer {
        source: entry.source,
        semantic: semantic.semantic,
        bindings: FxHashMap::default(),
        names: FxHashSet::default(),
        globals: Vec::new(),
        deferred: Vec::new(),
        context: Context::default(),
        errors: Vec::new(),
        shared: Vec::new(),
    };
    let numeric = numeric::compile(
        input.modules,
        input.facts,
        &numeric_functions(input, &program.body),
    );
    let main = lowerer.program(input, entry, &program.body, &numeric);
    diagnostics.extend(lowerer.errors.into_iter().map(|error| {
        Diagnostic::error(error.message)
            .with_code(CODE)
            .with_file(entry.path)
            .with_label(error.span, None)
    }));
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    let main = syn::parse_file(&main).map_or_else(
        |error| panic!("trioxide generated invalid Rust (a bug): {error}\n{main}"),
        |file| prettyplease::unparse(&file),
    );
    lowerer.shared.sort_by_key(|(span, _)| span.start);
    let shared = lowerer.shared.into_iter().map(|(span, message)| {
        Diagnostic::warning(message)
            .with_file(entry.path)
            .with_label(span, None)
    });
    let file = entry.path.file_name().unwrap_or_default().to_string_lossy();
    Ok(NativeProgram {
        runtime: crate::Runtime::Node,
        features: Vec::new(),
        host: Vec::new(),
        script: None,
        untyped_because: Vec::new(),
        shared: shared.collect(),
        warnings: Vec::new(),
        modules: Vec::new(),
        main: format!("//! Generated by trioxide from `{file}`. Do not edit.\n\n{main}"),
        islands: numeric.islands,
    })
}

/// The functions that may be numeric: the entry's own and those it imports.
fn numeric_functions(input: &Input<'_>, body: &[Statement<'_>]) -> Vec<(ModuleId, String)> {
    let mut functions = Vec::new();
    for statement in body {
        if let Statement::ImportDeclaration(import) = statement {
            let Some(module) = imported_module(input, import) else {
                continue;
            };
            for specifier in import.specifiers.iter().flatten() {
                if let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier
                    && specifier.import_kind == ImportOrExportKind::Value
                {
                    functions.push((module, specifier.imported.name().to_string()));
                }
            }
        } else if let Some(function) = function_declaration(statement)
            && let Some(id) = &function.id
        {
            functions.push((input.entry, id.name.to_string()));
        }
    }
    functions
}

fn imported_module(input: &Input<'_>, import: &ImportDeclaration<'_>) -> Option<ModuleId> {
    let specifier = import.source.value.as_str()?;
    input
        .imports
        .iter()
        .find(|(name, _)| name == specifier)
        .and_then(|(_, module)| *module)
}

/// The declaration a statement is or exports.
fn declaration<'s, 'a>(statement: &'s Statement<'a>) -> Option<&'s Declaration<'a>> {
    match statement {
        Statement::ExportDeclaration(export) => Some(&export.declaration),
        statement => statement.as_declaration(),
    }
}

fn function_declaration<'s, 'a>(statement: &'s Statement<'a>) -> Option<&'s Function<'a>> {
    match declaration(statement)? {
        Declaration::FunctionDeclaration(function) => Some(function),
        _ => None,
    }
}

impl<'a> Lowerer<'a> {
    fn program(
        &mut self,
        input: &Input<'_>,
        entry: &SourceModule<'_>,
        body: &'a [Statement<'a>],
        numeric: &Numeric,
    ) -> String {
        self.names.insert("main".into());
        let mut functions = Vec::new();
        for statement in body {
            let result = if let Statement::ImportDeclaration(import) = statement {
                self.import(input, import, numeric)
            } else if let Some(function) = function_declaration(statement) {
                self.declare_function(entry.id, function, numeric, &mut functions)
            } else {
                Ok(())
            };
            self.record(result);
        }

        self.context = Context {
            module: true,
            ..Context::default()
        };
        let mut main = String::new();
        for statement in body {
            if matches!(statement, Statement::ImportDeclaration(_))
                || function_declaration(statement).is_some()
            {
                continue;
            }
            let result = self.module_statement(statement, &mut main);
            self.record(result);
        }

        let mut items = String::new();
        for (function, signature) in functions {
            let Some(body) = function.body.as_deref() else {
                continue;
            };
            self.context = Context {
                module: false,
                is_async: signature.is_async,
                ret: Some(signature.ret),
                index: Some(signature.index),
                ..Context::default()
            };
            let result = self.function(
                &signature.name,
                &function.params,
                &signature.params,
                Body::Block(body),
                &mut items,
            );
            self.record(result);
        }
        for deferred in std::mem::take(&mut self.deferred) {
            self.context = Context {
                is_async: deferred.is_async,
                listening: deferred.listening,
                ..Context::default()
            };
            let result = self.function(
                &deferred.name,
                deferred.params,
                &deferred.types,
                deferred.body,
                &mut items,
            );
            self.record(result);
        }

        let mut out = String::from(
            "#![allow(non_snake_case, unused, clippy::all)]\nuse trioxide_node as node;\n",
        );
        if !self.globals.is_empty() {
            out.push_str("thread_local! {\n");
            for (name, ty) in &self.globals {
                let _ = writeln!(
                    out,
                    "    static {name}: node::Global<{}> = const {{ node::Global::uninit() }};",
                    ty.rust()
                );
            }
            out.push_str("}\n");
        }
        // Copies on every core do the same if requests share nothing.
        let every_core = self.shared.is_empty().then_some(0);
        let run = match input.server_threads.or(every_core) {
            Some(threads) => format!("node::run_replicas({threads}, "),
            None => "node::run(".to_owned(),
        };
        let _ = write!(out, "fn main() {{ {run}|| {{ {main} }}); }}\n{items}");
        out
    }

    /// Notes what requests share, or would do in another order on several threads.
    fn share(&mut self, span: Span, message: impl Into<String>) {
        self.shared.push((span, message.into()));
    }

    fn record(&mut self, result: Lowered<()>) {
        if let Err(error) = result
            && !error.message.is_empty()
        {
            self.errors.push(error);
        }
    }

    fn import(
        &mut self,
        input: &Input<'_>,
        import: &ImportDeclaration<'a>,
        numeric: &Numeric,
    ) -> Lowered<()> {
        if import.import_kind == ImportOrExportKind::Type {
            return Ok(());
        }
        let source = import.source.value.as_str().unwrap_or_default();
        let node = source.strip_prefix("node:").unwrap_or(source);
        let module = imported_module(input, import);
        for specifier in import.specifiers.iter().flatten() {
            let (local, imported) = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    if specifier.import_kind == ImportOrExportKind::Type {
                        continue;
                    }
                    (&specifier.local, specifier.imported.name().to_string())
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(specifier) => {
                    (&specifier.local, "default".to_string())
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) => {
                    (&specifier.local, "*".to_string())
                }
            };
            let Some(symbol) = local.symbol_id.get() else {
                continue;
            };
            let binding = if let Some(module) = module {
                let key = (module, imported);
                match numeric.functions.get(&key) {
                    Some(function) => Binding::Numeric(function.clone()),
                    None => Binding::Unusable(format!(
                        "`{}` can't be compiled: only numeric functions can be imported from \
                         other modules, and {}",
                        key.1,
                        numeric
                            .rejected
                            .get(&key)
                            .map_or("it has to be a named import", String::as_str)
                    )),
                }
            } else {
                match (node, imported.as_str()) {
                    ("http", "default" | "*") => Binding::Builtin(Builtin::Http),
                    ("http", "createServer") => Binding::Builtin(Builtin::CreateServer),
                    ("timers/promises", "setTimeout") => Binding::Builtin(Builtin::Sleep),
                    // Often imported for their types without saying so.
                    ("http", "IncomingMessage" | "ServerResponse") => {
                        Binding::Unusable("this class can only be used as a type".into())
                    }
                    ("buffer", "Buffer") | ("url", "URL") | ("process", "default") => {
                        return unsupported(
                            import.span,
                            "use the global instead of this import, which isn't supported",
                        );
                    }
                    _ => {
                        return unsupported(
                            import.span,
                            format!(
                                "`{imported}` from \"{source}\" isn't supported in native \
                                 servers; `createServer` from \"node:http\", `setTimeout` from \
                                 \"node:timers/promises\" and numeric functions are"
                            ),
                        );
                    }
                }
            };
            self.bindings.insert(symbol, binding);
        }
        if import.specifiers.is_none() {
            return unsupported(import.span, "imports for side effects aren't supported");
        }
        Ok(())
    }

    fn declare_function(
        &mut self,
        module: ModuleId,
        function: &'a Function<'a>,
        numeric: &Numeric,
        functions: &mut Vec<(&'a Function<'a>, ServerFn)>,
    ) -> Lowered<()> {
        let Some(id) = &function.id else {
            return Ok(());
        };
        let Some(symbol) = id.symbol_id.get() else {
            return Ok(());
        };
        if function.body.is_none() {
            return unsupported(function.span, "function overloads aren't supported");
        }
        let numeric_fn = numeric.functions.get(&(module, id.name.to_string()));
        if let Some(numeric) = numeric_fn {
            self.bindings
                .insert(symbol, Binding::Numeric(numeric.clone()));
            return Ok(());
        }
        // Uses then point at the real problem, reported once here.
        self.bindings
            .insert(symbol, Binding::Unusable(String::new()));
        if function.generator {
            return unsupported(function.span, "generators aren't supported");
        }
        let name = self.item_name(id.name.as_str(), id.span)?;
        let mut params = Vec::new();
        for param in &function.params.items {
            let Some(annotation) = &param.type_annotation else {
                return unsupported(param.span, "this parameter needs a type annotation");
            };
            params.push(annotated_type(annotation)?);
        }
        let ret = match &function.return_type {
            None => Type::Void,
            Some(annotation) if function.r#async => promised_type(annotation)?,
            Some(annotation) => annotated_type(annotation)?,
        };
        let signature = ServerFn {
            name,
            index: functions.len(),
            params,
            ret,
            is_async: function.r#async,
        };
        self.bindings
            .insert(symbol, Binding::Function(signature.clone()));
        functions.push((function, signature));
        Ok(())
    }

    /// Lowers a function to an item.
    fn function(
        &mut self,
        name: &str,
        params: &'a FormalParameters<'a>,
        types: &[Type],
        body: Body<'a>,
        out: &mut String,
    ) -> Lowered<()> {
        if let Some(rest) = &params.rest {
            return unsupported(rest.span, "rest parameters aren't supported");
        }
        if let Some(extra) = params.items.get(types.len()) {
            return unsupported(extra.span, "nothing is passed for this parameter");
        }
        let mut list = String::new();
        for (index, ty) in types.iter().enumerate() {
            let param = params.items.get(index);
            let pattern = match param {
                None => "_".to_string(),
                Some(param) => {
                    if param.initializer.is_some() || param.optional {
                        return unsupported(param.span, "optional parameters aren't supported");
                    }
                    self.local(&param.pattern, *ty, false)?
                }
            };
            let _ = write!(list, "{pattern}: {}, ", ty.rust());
        }
        let ret = self.context.ret.filter(|ret| *ret != Type::Void);
        let mut code = String::new();
        match body {
            Body::Expression(expression) => self.discard(expression, &mut code)?,
            Body::Block(block) => {
                self.statements(&block.statements, &mut code);
                if ret.is_some() && !block.statements.last().is_some_and(always_returns) {
                    return unsupported(
                        Span::new(block.span.end - 1, block.span.end),
                        "this function can end without returning a value",
                    );
                }
            }
        }
        let _ = writeln!(
            out,
            "{} fn {name}({list}) {} {{ {code} }}",
            if self.context.is_async { "async" } else { "" },
            ret.map(|ret| format!("-> {}", ret.rust()))
                .unwrap_or_default(),
        );
        Ok(())
    }

    /// Module-level variables; everything else is an ordinary statement.
    fn module_statement(&mut self, statement: &'a Statement<'a>, out: &mut String) -> Lowered<()> {
        if let Some(Declaration::VariableDeclaration(variables)) = declaration(statement) {
            return self.module_variables(variables, out);
        }
        match statement {
            Statement::ExportNamedDeclaration(_) => Ok(()),
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::TSTypeAliasDeclaration(_) | Declaration::TSInterfaceDeclaration(_) => {
                    Ok(())
                }
                _ => unsupported(export.span, "this declaration isn't supported"),
            },
            statement => self.statement(statement, out),
        }
    }

    fn module_variables(
        &mut self,
        variables: &'a VariableDeclaration<'a>,
        out: &mut String,
    ) -> Lowered<()> {
        let constant = check_kind(variables)?;
        for declarator in &variables.declarations {
            let Some(init) = &declarator.init else {
                return unsupported(declarator.span, "this variable needs an initial value");
            };
            let Some(id) = declarator.id.get_binding_identifier() else {
                return unsupported(declarator.id.span(), "destructuring isn't supported");
            };
            let Some(symbol) = id.symbol_id.get() else {
                continue;
            };
            self.bindings
                .insert(symbol, Binding::Unusable(String::new()));
            if let Some(server) = self.create_server(init)? {
                if !constant {
                    return unsupported(declarator.span, "declare the server with `const`");
                }
                let name = self.item_name(id.name.as_str(), id.span)?;
                let _ = writeln!(out, "let {name} = {server};");
                self.bindings.insert(symbol, Binding::Server { name });
                continue;
            }
            let value = self.expression(init)?;
            if value.ty == Type::Void {
                return unsupported(init.span(), "this has no value");
            }
            let name = self.fresh(&screaming_snake(id.name.as_str(), id.span)?);
            let _ = writeln!(out, "{name}.with(|it| it.set({}));", value.owned());
            self.globals.push((name.clone(), value.ty));
            self.bindings.insert(
                symbol,
                Binding::Global {
                    name,
                    js: id.name.to_string(),
                    ty: value.ty,
                    constant,
                },
            );
        }
        Ok(())
    }

    /// A function given to `createServer` or `listen`: the Rust function to pass, and
    /// whether it is async. `types` are the parameters it gets.
    fn callback(
        &mut self,
        expression: &'a Expression<'a>,
        types: Vec<Type>,
        name: &str,
    ) -> Lowered<(String, bool)> {
        let (params, body, is_async) = match expression.get_inner_expression() {
            Expression::ArrowFunctionExpression(arrow) => (
                &*arrow.params,
                match &arrow.body {
                    ArrowFunctionBody::FunctionBody(body) => Body::Block(body),
                    body => Body::Expression(body.as_expression().expect("the other case")),
                },
                arrow.r#async,
            ),
            Expression::FunctionExpression(function) if !function.generator => (
                &*function.params,
                Body::Block(function.body.as_deref().expect("expressions have a body")),
                function.r#async,
            ),
            Expression::Identifier(id) => match self.binding(id.reference_id.get()) {
                Some(Binding::Function(function)) if function.params == types => {
                    return Ok((function.name.clone(), function.is_async));
                }
                Some(Binding::Function(_)) => {
                    return unsupported(
                        id.span,
                        "this function's parameters aren't the ones it is called with here",
                    );
                }
                _ => return unsupported(id.span, "this must be a function of this module"),
            },
            other => return unsupported(other.span(), "this must be a function"),
        };
        let name = self.fresh(name);
        self.deferred.push(Deferred {
            name: name.clone(),
            params,
            body,
            is_async,
            listening: types.is_empty(),
            types,
        });
        Ok((name, is_async))
    }

    fn binding(&self, reference: Option<ReferenceId>) -> Option<&Binding> {
        self.bindings.get(&self.symbol(reference)?)
    }

    fn symbol(&self, reference: Option<ReferenceId>) -> Option<SymbolId> {
        self.semantic
            .scoping()
            .get_reference(reference?)
            .symbol_id()
    }

    /// A Rust name nothing else uses: not an item, and not in the source, so it can't clash
    /// with a local variable either.
    fn fresh(&mut self, base: &str) -> String {
        let mut name = base.to_string();
        while self.source.contains(&name) || self.names.contains(&name) {
            name.push('_');
        }
        self.names.insert(name.clone());
        name
    }

    /// The Rust name of the function or server `js`.
    fn item_name(&mut self, js: &str, span: Span) -> Lowered<String> {
        let name = rust_name(js, span)?;
        if self.names.insert(name.clone()) {
            Ok(name)
        } else {
            Ok(self.fresh(js))
        }
    }
}

/// Whether every path through `statement` returns.
fn always_returns(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::ReturnStatement(_) => true,
        Statement::BlockStatement(block) => block.body.last().is_some_and(always_returns),
        Statement::IfStatement(branch) => {
            always_returns(&branch.consequent)
                && branch.alternate.as_ref().is_some_and(always_returns)
        }
        _ => false,
    }
}

/// Whether the variables are constants.
fn check_kind(variables: &VariableDeclaration<'_>) -> Lowered<bool> {
    match variables.kind {
        VariableDeclarationKind::Const => Ok(true),
        VariableDeclarationKind::Let => Ok(false),
        _ => unsupported(variables.span, "only `let` and `const` are supported"),
    }
}

fn annotated_type(annotation: &TSTypeAnnotation<'_>) -> Lowered<Type> {
    type_of(&annotation.type_annotation)
}

fn promised_type(annotation: &TSTypeAnnotation<'_>) -> Lowered<Type> {
    if let TSType::TSTypeReference(reference) = &annotation.type_annotation
        && let TSTypeName::IdentifierReference(name) = &reference.type_name
        && name.name == "Promise"
        && let Some(arguments) = &reference.type_arguments
        && let [argument] = arguments.params.as_slice()
    {
        return type_of(argument);
    }
    unsupported(annotation.span, "an async function returns a `Promise<…>`")
}

fn type_of(ty: &TSType<'_>) -> Lowered<Type> {
    match ty {
        TSType::TSNumberKeyword(_) => return Ok(Type::Number),
        TSType::TSStringKeyword(_) => return Ok(Type::String),
        TSType::TSBooleanKeyword(_) => return Ok(Type::Boolean),
        TSType::TSVoidKeyword(_) => return Ok(Type::Void),
        TSType::TSTypeReference(reference) => {
            let name = match &reference.type_name {
                TSTypeName::IdentifierReference(name) => name.name.as_str(),
                TSTypeName::QualifiedName(name) => name.right.name.as_str(),
                TSTypeName::ThisExpression(_) => "",
            };
            match name {
                "IncomingMessage" => return Ok(Type::Request),
                "ServerResponse" => return Ok(Type::Response),
                "URL" => return Ok(Type::Url),
                _ => {}
            }
        }
        _ => {}
    }
    unsupported(
        ty.span(),
        "only `number`, `string`, `boolean`, `void`, `IncomingMessage`, `ServerResponse` and \
         `URL` are supported here",
    )
}

/// `js` as a Rust identifier.
fn rust_name(js: &str, span: Span) -> Lowered<String> {
    if !js.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') || js == "_" {
        return unsupported(span, format!("`{js}` can't be a Rust identifier"));
    }
    Ok(match js {
        "self" | "Self" | "super" | "crate" => format!("{js}_"),
        _ if syn::parse_str::<syn::Ident>(js).is_err() => format!("r#{js}"),
        // Rust would take these for a constant, such as `None`, instead of a new variable.
        _ if js.starts_with(|c: char| c.is_ascii_uppercase()) => format!("v_{js}"),
        _ => js.to_string(),
    })
}

/// `requestCount` as `REQUEST_COUNT`.
fn screaming_snake(js: &str, span: Span) -> Lowered<String> {
    rust_name(js, span)?;
    let mut out = String::new();
    let mut lower = false;
    for c in js.chars() {
        if lower && c.is_ascii_uppercase() {
            out.push('_');
        }
        lower = c.is_ascii_lowercase();
        out.push(c.to_ascii_uppercase());
    }
    Ok(out)
}

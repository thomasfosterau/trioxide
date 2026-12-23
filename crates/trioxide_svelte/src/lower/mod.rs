//! Lowering an app to one Rust program.
//!
//! A component becomes a struct with a slot per variable, a method per function and a `mount`
//! function that runs its script and then builds its template. Functions of other modules are
//! lowered when something refers to them.

mod component;
mod expr;
mod stmt;
mod template;
mod types;

use std::{collections::BTreeSet, fmt::Write as _, path::Path};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Declaration, Expression, Function, ImportDeclarationSpecifier, Statement,
    VariableDeclarationKind,
};
use oxc_parser::Parser;
use oxc_span::{GetSpan as _, SourceType};
use rustc_hash::FxHashMap;
use trioxide_common::{Diagnostic, ModuleId, Span};
use trioxide_native::numeric::{self, Numeric, NumericFn};

use crate::{
    Input, SvelteProgram, app,
    types::{Objects, Type, Value},
};

const CODE: &str = "trioxide(svelte-unsupported)";

/// A construct that can't be compiled.
#[derive(Debug)]
struct Unsupported {
    span: Span,
    /// Empty if the problem has been reported.
    message: String,
}

type Lowered<T> = Result<T, Unsupported>;

fn unsupported<T>(span: Span, message: impl Into<String>) -> Lowered<T> {
    Err(Unsupported {
        span,
        message: message.into(),
    })
}

/// A lowered function.
#[derive(Debug, Clone)]
struct Signature {
    name: String,
    params: Vec<Type>,
    ret: Type,
}

/// What a name stands for.
#[derive(Debug, Clone)]
enum Binding {
    /// A Rust variable.
    Local {
        name: String,
        ty: Type,
        constant: bool,
        /// How many closures its declaration is in.
        depth: usize,
    },
    /// A component's variable.
    Slot {
        name: String,
        js: String,
        ty: Type,
        constant: bool,
    },
    Derived {
        name: String,
        js: String,
        ty: Type,
    },
    Prop {
        name: String,
        ty: Type,
    },
    /// The element or index of an `{#each}` block.
    Item {
        name: String,
        ty: Type,
    },
    /// A component's function.
    Method(Signature),
    Function(Signature),
    Numeric(NumericFn),
    Component(usize),
    Constant(Value),
    /// The parameters of a `load` function's route.
    Params(Vec<String>),
    /// `page` from `$app/state`.
    Page,
    /// `error` from `@sveltejs/kit`.
    Error,
    /// Can't be used; the message says why. Empty if that has been reported.
    Unusable(String),
}

#[derive(Debug)]
struct Import {
    specifier: String,
    imported: String,
    /// The unit it is from, if it is one.
    target: Option<usize>,
}

/// A module or component.
struct Unit<'a> {
    path: &'a Path,
    source: &'a str,
    body: &'a [Statement<'a>],
    imports: FxHashMap<String, Import>,
    /// Its place among the app's components.
    component: Option<usize>,
}

/// A component's prop.
#[derive(Debug, Clone)]
struct Prop {
    name: String,
    ty: Type,
    /// It may be left out.
    optional: bool,
}

/// What `return` does.
#[derive(Debug, Clone, PartialEq)]
enum Return {
    Value(Type),
    /// In a `load` function, whose first `return` decides its type.
    Load(Option<Type>),
    /// In a component's script.
    None,
}

struct Lowerer<'a> {
    allocator: &'a Allocator,
    app: &'a app::App,
    units: Vec<Unit<'a>>,
    /// The current one.
    unit: usize,
    scopes: Vec<FxHashMap<String, Binding>>,
    objects: Objects,
    /// The names of the components' structs, by unit.
    components: FxHashMap<usize, String>,
    props: FxHashMap<usize, Vec<Prop>>,
    /// The type a page's `load` returns, by the page's unit.
    data: FxHashMap<usize, Type>,
    /// Named types being resolved.
    resolving: Vec<(usize, String)>,
    numeric: Numeric,
    functions: FxHashMap<(usize, String), Signature>,
    /// Functions something refers to that aren't lowered yet.
    pending: Vec<(usize, &'a Function<'a>, Signature)>,
    ret: Return,
    /// The closures around the current code, and whether each outlives it.
    closures: Vec<bool>,
    items: String,
    errors: Vec<Diagnostic>,
}

pub fn lower(input: &Input<'_>) -> Result<SvelteProgram, Vec<Diagnostic>> {
    let allocator = Allocator::default();
    let mut errors: Vec<Diagnostic> = input
        .app
        .problems
        .iter()
        .map(|problem| {
            Diagnostic::error(&problem.message)
                .with_code(CODE)
                .with_file(&problem.file)
                .with_label(Span::new(problem.start, problem.end), None)
        })
        .collect();
    let units = units(input, &allocator, &mut errors);
    if !errors.is_empty() {
        return Err(errors);
    }
    let wanted: Vec<(ModuleId, String)> = input
        .modules
        .iter()
        .flat_map(|module| {
            let functions = units[module.id.index()].body.iter();
            functions
                .filter_map(function_declaration)
                .filter_map(move |function| {
                    Some((module.id, function.id.as_ref()?.name.to_string()))
                })
        })
        .collect();
    let mut lowerer = Lowerer {
        allocator: &allocator,
        app: input.app,
        units,
        unit: 0,
        scopes: Vec::new(),
        objects: Objects::default(),
        components: FxHashMap::default(),
        props: FxHashMap::default(),
        data: FxHashMap::default(),
        resolving: Vec::new(),
        numeric: numeric::compile(input.modules, input.facts, &wanted),
        functions: FxHashMap::default(),
        pending: Vec::new(),
        ret: Return::None,
        closures: Vec::new(),
        items: String::new(),
        errors,
    };
    lowerer.program(input);
    if !lowerer.errors.is_empty() {
        return Err(lowerer.errors);
    }

    let mut main = String::from(
        "#![allow(non_snake_case, non_camel_case_types, dead_code, unused, clippy::all)]\n\
         use std::rc::Rc;\nuse trioxide_ui as ui;\n",
    );
    for object in &lowerer.objects.all {
        let _ = write!(main, "ui::object!(struct {} {{ ", object.name);
        for (name, ty) in &object.fields {
            let name = rust_name(name, Span::default()).unwrap_or_default();
            let _ = write!(main, "{name}: {}, ", lowerer.objects.rust(ty));
        }
        main.push_str("});\n");
    }
    main.push_str(&lowerer.items);
    let main = syn::parse_file(&main).map_or_else(
        |error| panic!("trioxide generated invalid Rust (a bug): {error}\n{main}"),
        |file| prettyplease::unparse(&file),
    );
    // Only the numeric functions something calls.
    let mut islands = lowerer.numeric.islands;
    islands.retain(|island| {
        main.contains(&format!("island_{}::", island.spec.id.0.replace('-', "_")))
    });
    Ok(SvelteProgram {
        main: format!("//! Generated by trioxide from a SvelteKit app. Do not edit.\n\n{main}"),
        islands,
        css: input
            .app
            .components
            .iter()
            .map(|c| c.css.as_str())
            .collect(),
        template: input.app.template.clone(),
    })
}

/// Parses every module and component script. The modules come first, by id.
fn units<'a>(
    input: &'a Input<'_>,
    allocator: &'a Allocator,
    errors: &mut Vec<Diagnostic>,
) -> Vec<Unit<'a>> {
    let mut parse =
        |path: &Path, source: &'a str, source_type: SourceType| -> &'a [Statement<'a>] {
            let parsed = Parser::new(allocator, source, source_type).parse();
            errors.extend(
                parsed
                    .diagnostics
                    .iter()
                    .map(|error| Diagnostic::from_oxc(error, Some(path.to_path_buf()))),
            );
            &allocator.alloc(parsed.program).body
        };
    let mut units = Vec::new();
    for (module, resolved) in input.modules.iter().zip(input.imports) {
        let body = parse(module.path, module.source, module.source_type);
        let target = |specifier: &str| {
            let (_, module) = resolved.iter().find(|(name, _)| name == specifier)?;
            module.map(ModuleId::index)
        };
        units.push(Unit {
            path: module.path,
            source: module.source,
            body,
            imports: imports(body, target),
            component: None,
        });
    }
    let modules = units.len();
    for (index, component) in input.app.components.iter().enumerate() {
        // Blanks instead of the rest, so that positions stay those of the file.
        let script = component.script.as_ref().map_or("", |script| {
            blanked(allocator, &component.source, script.start, script.end)
        });
        let body = parse(&component.path, script, SourceType::ts());
        let target = |specifier: &str| {
            let path = component.imports.get(specifier)?;
            let components = &input.app.components;
            if let Some(index) = components.iter().position(|c| c.path == *path) {
                return Some(modules + index);
            }
            let path = path.canonicalize().ok()?;
            let same = |module: &Path| module.canonicalize().is_ok_and(|module| module == path);
            input.modules.iter().position(|m| same(m.path))
        };
        units.push(Unit {
            path: &component.path,
            source: &component.source,
            body,
            imports: imports(body, target),
            component: Some(index),
        });
    }
    units
}

/// `source` up to `end`, with spaces up to `start`.
fn blanked<'a>(allocator: &'a Allocator, source: &str, start: u32, end: u32) -> &'a str {
    let mut text = " ".repeat(start as usize);
    text.push_str(&source[start as usize..end as usize]);
    allocator.alloc_str(&text)
}

fn imports(
    body: &[Statement<'_>],
    target: impl Fn(&str) -> Option<usize>,
) -> FxHashMap<String, Import> {
    let mut out = FxHashMap::default();
    for statement in body {
        let Statement::ImportDeclaration(import) = statement else {
            continue;
        };
        let source = import.source.value.as_str().unwrap_or_default();
        for specifier in import.specifiers.iter().flatten() {
            let (local, imported) = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                    (&specifier.local, specifier.imported.name().to_string())
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(specifier) => {
                    (&specifier.local, "default".into())
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(specifier) => {
                    (&specifier.local, "*".into())
                }
            };
            out.insert(
                local.name.to_string(),
                Import {
                    specifier: source.to_string(),
                    imported,
                    target: target(source),
                },
            );
        }
    }
    out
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
    fn program(&mut self, input: &Input<'_>) {
        let first = input.modules.len();
        for index in 0..input.app.components.len() {
            let name = component_name(&self.units[first + index]);
            let name = self.objects.unique(&name);
            self.objects.unique(&format!("{name}Props"));
            self.components.insert(first + index, name);
        }
        for unit in 0..first {
            self.unit = unit;
            let result = self.module_effects();
            self.record(result);
        }
        self.app(input);
        for unit in first..self.units.len() {
            self.component(unit);
        }
        while let Some((unit, function, signature)) = self.pending.pop() {
            self.unit = unit;
            self.scopes.clear();
            let mut out = String::new();
            let result = self.function(function, &signature, "", &mut out);
            self.record(result);
            self.items.push_str(&out);
        }
    }

    /// Modules can only declare things: nothing here runs when they load.
    fn module_effects(&mut self) -> Lowered<()> {
        for statement in self.units[self.unit].body {
            match statement {
                Statement::EmptyStatement(_)
                | Statement::ImportDeclaration(_)
                | Statement::ExportNamedDeclaration(_) => {}
                statement => match declaration(statement) {
                    Some(
                        Declaration::FunctionDeclaration(_)
                        | Declaration::TSTypeAliasDeclaration(_)
                        | Declaration::TSInterfaceDeclaration(_),
                    ) => {}
                    Some(Declaration::VariableDeclaration(variables))
                        if variables.kind == VariableDeclarationKind::Const => {}
                    _ => {
                        return unsupported(
                            statement.span(),
                            "a module can only declare functions, types and constants",
                        );
                    }
                },
            }
        }
        Ok(())
    }

    fn record(&mut self, result: Lowered<()>) {
        if let Err(error) = result
            && !error.message.is_empty()
        {
            let error = Diagnostic::error(error.message)
                .with_code(CODE)
                .with_file(self.units[self.unit].path)
                .with_label(error.span, None);
            // What is used twice is lowered twice.
            if !self.errors.contains(&error) {
                self.errors.push(error);
            }
        }
    }

    fn bind(&mut self, name: &str, binding: Binding) {
        self.scopes
            .last_mut()
            .expect("code is in a scope")
            .insert(name.to_string(), binding);
    }

    /// Runs `lower` in a scope of its own.
    fn scoped<T>(&mut self, lower: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes.push(FxHashMap::default());
        let result = lower(self);
        self.scopes.pop();
        result
    }

    /// What `name` stands for. `None` for globals.
    fn binding(&mut self, name: &str, span: Span) -> Lowered<Option<Binding>> {
        for scope in self.scopes.iter().rev() {
            if let Some(binding) = scope.get(name) {
                return Ok(Some(binding.clone()));
            }
        }
        let unit = self.unit;
        let Some(import) = self.units[unit].imports.get(name) else {
            return self.declared(unit, name, span);
        };
        let (specifier, imported) = (import.specifier.as_str(), import.imported.clone());
        let Some(target) = import.target else {
            return match (specifier, imported.as_str()) {
                ("$app/state", "page") => Ok(Some(Binding::Page)),
                ("@sveltejs/kit", "error") => Ok(Some(Binding::Error)),
                _ => {
                    let message = format!(
                        "`{imported}` from \"{specifier}\" isn't supported: only this app's \
                         components and modules, `page` from \"$app/state\" and `error` from \
                         \"@sveltejs/kit\" are"
                    );
                    unsupported(span, message)
                }
            };
        };
        if self.units[target].component.is_some() {
            return Ok(Some(Binding::Component(target)));
        }
        match self.declared(target, &imported, span)? {
            Some(binding) => Ok(Some(binding)),
            None => unsupported(
                span,
                format!("`{imported}` isn't declared in that module, or not in a supported way"),
            ),
        }
    }

    /// A function or constant of a module.
    fn declared(&mut self, unit: usize, name: &str, span: Span) -> Lowered<Option<Binding>> {
        if self.units[unit].component.is_some() {
            return Ok(None);
        }
        let key = (
            ModuleId::new(u32::try_from(unit).expect("few modules")),
            name.to_string(),
        );
        if let Some(function) = self.numeric.functions.get(&key) {
            return Ok(Some(Binding::Numeric(function.clone())));
        }
        for statement in self.units[unit].body {
            match declaration(statement) {
                Some(Declaration::FunctionDeclaration(function))
                    if function.id.as_ref().is_some_and(|id| id.name == name) =>
                {
                    return self.request(unit, name, function).map(Some);
                }
                Some(Declaration::VariableDeclaration(variables)) => {
                    let declarator = variables.declarations.iter().find(|declarator| {
                        let id = declarator.id.get_binding_identifier();
                        id.is_some_and(|id| id.name == name)
                    });
                    let Some(declarator) = declarator else {
                        continue;
                    };
                    let init = declarator
                        .init
                        .as_ref()
                        .map(Expression::get_inner_expression);
                    return Ok(Some(match init {
                        Some(Expression::NumericLiteral(literal)) => {
                            Binding::Constant(Value::number(literal.value))
                        }
                        Some(Expression::BooleanLiteral(literal)) => {
                            Binding::Constant(Value::atom(literal.value.to_string(), Type::Boolean))
                        }
                        Some(Expression::StringLiteral(literal))
                            if literal.value.as_str().is_some() =>
                        {
                            let text = literal.value.as_str().unwrap_or_default();
                            Binding::Constant(Value::string_literal(text))
                        }
                        _ => {
                            return unsupported(
                                span,
                                format!(
                                    "a module's constants can only be numbers, strings and \
                                     booleans, so `{name}` can't be used"
                                ),
                            );
                        }
                    }));
                }
                _ => {}
            }
        }
        Ok(None)
    }

    /// A function of a module that is lowered here, for the first time or again.
    fn request(&mut self, unit: usize, name: &str, function: &'a Function<'a>) -> Lowered<Binding> {
        let key = (unit, name.to_string());
        if let Some(signature) = self.functions.get(&key) {
            return Ok(Binding::Function(signature.clone()));
        }
        let current = std::mem::replace(&mut self.unit, unit);
        let signature = self.signature(function);
        // The mistake is in that module, not where the function is used.
        let signature = match signature {
            Ok(signature) => signature,
            Err(error) => {
                let span = error.span;
                self.record(Err(error));
                self.unit = current;
                return unsupported(span, "");
            }
        };
        self.unit = current;
        let signature = Signature {
            name: self.objects.unique(&signature.name),
            ..signature
        };
        self.functions.insert(key, signature.clone());
        self.pending.push((unit, function, signature.clone()));
        Ok(Binding::Function(signature))
    }

    fn signature(&mut self, function: &'a Function<'a>) -> Lowered<Signature> {
        let Some(id) = &function.id else {
            return unsupported(function.span, "this function needs a name");
        };
        if function.r#async || function.generator || function.body.is_none() {
            return unsupported(
                function.span,
                "async functions, generators and overloads aren't supported",
            );
        }
        let mut params = Vec::new();
        for param in &function.params.items {
            let Some(annotation) = &param.type_annotation else {
                return unsupported(param.span, "this parameter needs a type annotation");
            };
            params.push(self.resolve(&annotation.type_annotation)?);
        }
        let ret = match &function.return_type {
            Some(annotation) => self.resolve(&annotation.type_annotation)?,
            None => Type::Void,
        };
        Ok(Signature {
            name: rust_name(id.name.as_str(), id.span)?,
            params,
            ret,
        })
    }

    /// Lowers a function to an item. `receiver` is its first parameter if it is a method.
    fn function(
        &mut self,
        function: &'a Function<'a>,
        signature: &Signature,
        receiver: &str,
        out: &mut String,
    ) -> Lowered<()> {
        let mut list = receiver.to_string();
        self.ret = Return::Value(signature.ret.clone());
        self.closures.clear();
        let code = self.scoped(|this| {
            for (param, ty) in this
                .params(&function.params, &signature.params)?
                .iter()
                .zip(&signature.params)
            {
                let _ = write!(list, "{param}: {}, ", this.objects.rust(ty));
            }
            let body = function.body.as_deref().expect("checked by `signature`");
            this.body(&body.statements, body.span)
        })?;
        let ret = if signature.ret == Type::Void {
            String::new()
        } else {
            format!("-> {}", self.objects.rust(&signature.ret))
        };
        let this = if receiver.is_empty() {
            ""
        } else {
            "let this = Rc::clone(self);"
        };
        let _ = writeln!(
            out,
            "fn {}({list}) {ret} {{ {this} {code} }}",
            signature.name
        );
        Ok(())
    }

    /// The pages, their `load` functions and the entry point.
    fn app(&mut self, input: &Input<'_>) {
        for path in &self.app.layout_options {
            // Rendering options: there is no server and nothing is prerendered.
            let source = std::fs::read_to_string(path).unwrap_or_default();
            let parsed = Parser::new(
                self.allocator,
                self.allocator.alloc_str(&source),
                SourceType::ts(),
            )
            .parse();
            let option = |statement: &Statement<'_>| match declaration(statement) {
                Some(Declaration::VariableDeclaration(variables)) => {
                    variables.declarations.iter().all(|declarator| {
                        declarator.id.get_binding_identifier().is_some_and(|id| {
                            ["ssr", "csr", "prerender"].contains(&id.name.as_str())
                        })
                    })
                }
                _ => false,
            };
            if let Some(other) = parsed.program.body.iter().find(|s| !option(s)) {
                self.errors.push(
                    Diagnostic::error(
                        "+layout.ts can only set `ssr`, `csr` and `prerender`, which make no \
                         difference here; its `load` isn't supported",
                    )
                    .with_code(CODE)
                    .with_file(path)
                    .with_label(other.span(), None),
                );
            }
        }

        let mut routes: Vec<&app::Route> = self.app.routes.iter().collect();
        // As SvelteKit sorts them: what is written out goes before parameters.
        routes.sort_by_key(|route| {
            let segments = route.segments.iter();
            segments
                .map(|segment| (segment.starts_with('['), segment.clone()))
                .collect::<Vec<_>>()
        });
        let mut pages = String::new();
        let mut variants = String::from("None, ");
        let mut loads = String::new();
        let mut used = BTreeSet::new();
        let unit_of = |this: &Self, path: &Path| {
            this.units
                .iter()
                .position(|unit| unit.component.is_some() && unit.path == path)
        };
        for (index, route) in routes.iter().enumerate() {
            let Some(page) = unit_of(self, &route.page) else {
                continue;
            };
            self.unit = page;
            let mut params = Vec::new();
            let mut segments = String::new();
            for segment in &route.segments {
                let param = segment
                    .strip_prefix('[')
                    .and_then(|segment| segment.strip_suffix(']'));
                match param {
                    Some(param) if !param.contains(['[', '.', '=', ']']) => {
                        params.push(param.to_string());
                        segments.push_str("ui::Segment::Param, ");
                    }
                    None if !segment.contains('[') => {
                        let _ = write!(
                            segments,
                            "ui::Segment::Static({}), ",
                            trioxide_native::quote(segment)
                        );
                    }
                    _ => self.record(unsupported(
                        Span::default(),
                        format!(
                            "the route segment `{segment}` isn't supported: only plain `[name]` \
                             parameters are"
                        ),
                    )),
                }
            }
            let mut chain = String::new();
            for path in route.layouts.iter().chain([&route.page]) {
                if let Some(unit) = unit_of(self, path) {
                    used.insert(unit);
                    let _ = write!(chain, "{unit}, ");
                }
            }
            let _ = writeln!(pages, "(&[{segments}], &[{chain}]),");
            let Some(load) = &route.load else { continue };
            let load = load.canonicalize().unwrap_or_default();
            let unit = (0..input.modules.len()).find(|unit| {
                let path = self.units[*unit].path;
                path.canonicalize().is_ok_and(|path| path == load)
            });
            let Some(unit) = unit else { continue };
            self.unit = unit;
            match self.load(&params, index) {
                Ok(ty) => {
                    let _ = write!(variants, "Page{page}({}), ", self.objects.rust(&ty));
                    let _ = writeln!(
                        loads,
                        "{index} => load_{index}(params).map(PageData::Page{page}),"
                    );
                    self.data.insert(page, ty);
                }
                Err(error) => self.record(Err(error)),
            }
        }

        let mut mounts = String::new();
        for unit in used {
            let name = self.components[&unit].clone();
            self.unit = unit;
            let props = match self.component_props(unit) {
                Ok(props) => props,
                Err(error) => {
                    self.record(Err(error));
                    continue;
                }
            };
            let mut fields = String::new();
            for prop in &props {
                match prop.name.as_str() {
                    "children" => fields.push_str("children, "),
                    _ => {
                        let _ = write!(
                            fields,
                            "data: {{ let app = Rc::clone(app); ui::prop(move || match app.data() \
                             {{ PageData::Page{unit}(data) => data, _ => unreachable!() }}) }}, "
                        );
                    }
                }
            }
            let _ = writeln!(
                mounts,
                "{unit} => {name}::mount({name}Props {{ {fields} }}, at),"
            );
        }
        let error = self
            .app
            .routes
            .first()
            .and_then(|_| {
                let root = self
                    .app
                    .routes
                    .iter()
                    .filter_map(|route| route.layouts.first());
                root.filter(|layout| layout.ends_with("src/routes/+layout.svelte"))
                    .find_map(|layout| unit_of(self, layout))
            })
            .map(|unit| unit.to_string())
            .unwrap_or_default();
        let _ = write!(
            self.items,
            "#[derive(Clone)] enum PageData {{ {variants} }}
            fn load(page: usize, params: &[String]) -> Result<PageData, ui::HttpError> {{
                match page {{ {loads} _ => Ok(PageData::None) }}
            }}
            fn mount(
                app: &Rc<ui::App<PageData>>, component: usize, at: ui::Target, children: ui::Children,
            ) {{
                match component {{ {mounts} _ => unreachable!() }}
            }}
            #[unsafe(no_mangle)] extern \"C\" fn start() {{
                ui::run(ui::Routes {{ pages: &[{pages}], error: &[{error}], load, mount }});
            }}
            "
        );
    }
}

/// The Rust name of a component's struct: `TodoItem`, or `TodosPage` for a route.
fn component_name(unit: &Unit<'_>) -> String {
    let path = unit.path.with_extension("");
    let parts: Vec<_> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    let file = parts.last().map_or("", String::as_str);
    let mut words = Vec::new();
    if file.starts_with('+')
        && let Some(routes) = parts.iter().rposition(|part| part == "routes")
    {
        words.extend(&parts[routes + 1..parts.len() - 1]);
    }
    let file = file.to_string();
    words.push(&file);
    let mut name = String::new();
    for word in words {
        for part in word.split(|c: char| !c.is_ascii_alphanumeric()) {
            let mut chars = part.chars();
            name.extend(chars.next().map(|c| c.to_ascii_uppercase()));
            name.push_str(chars.as_str());
        }
    }
    if name.starts_with(|c: char| c.is_ascii_uppercase()) {
        name
    } else {
        format!("C{name}")
    }
}

/// `js` as a Rust identifier.
fn rust_name(js: &str, span: Span) -> Lowered<String> {
    // Names the generated code uses.
    const TAKEN: &[&str] = &[
        "app", "at", "children", "it", "params", "props", "self", "super", "crate", "this", "ui",
    ];
    if !js.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') || js == "_" {
        return unsupported(span, format!("`{js}` can't be a Rust identifier"));
    }
    Ok(
        if TAKEN.contains(&js)
            || js.starts_with("__")
            // Rust would take these for a constant, such as `None`, instead of a new variable.
            || js.starts_with(|c: char| c.is_ascii_uppercase())
        {
            format!("v_{js}")
        } else if syn::parse_str::<syn::Ident>(js).is_err() {
            format!("r#{js}")
        } else {
            js.to_string()
        },
    )
}

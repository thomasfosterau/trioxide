//! Small functions of other modules, copied into the modules that call them.
//!
//! ```ts
//! // utils.ts
//! export function last<T>(list: readonly T[]): T | undefined {
//!     return list[list.length - 1];
//! }
//! ```
//!
//! Everything calls such helpers, so a parameter of one can hold values of every type, and what
//! gets there loses its own. In a module of its own, a copy only gets what that module passes, and
//! the JS passes, which look at one module at a time, can put it where it is called.
//!
//! A copy can't be told from the original: the module only calls it, it uses nothing of the module
//! that it comes from, and it is smaller than [`MOST_NODES`] or [`MOST_NODES_OF_LOOPS`].

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, ArrowFunctionExpression, BindingPattern, CallExpression, Class,
        Declaration, ExportSpecifier, Expression, FormalParameters, Function, IdentifierReference,
        ImportDeclaration, ImportDeclarationSpecifier, ImportExpression, ImportMeta, NewTarget,
        Statement, Super, TSThisParameter, TSType, TSTypeAnnotation, TSTypeParameterDeclaration,
        TaggedTemplateExpression, ThisExpression, VariableDeclaration, VariableDeclarationKind,
        VariableDeclarator,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{Reference, Semantic, SemanticBuilder};
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::{ModuleId, sloppy::is_sloppy};
use trioxide_project::{ImportKind, ImportTarget, Module};

/// How large such a function can be. The passes inline functions of up to 40 nodes.
const MOST_NODES: usize = 40;

/// The same for a generator, or a function that goes through one. In the module that calls them,
/// their loops can be parts of each other.
const MOST_NODES_OF_LOOPS: usize = 150;

/// How many modules can export a function of another one, each from the next.
const MOST_STEPS: usize = 8;

/// The sources of the modules that get copies, by their places.
pub(crate) fn copy(modules: &[Module]) -> Vec<(usize, String)> {
    let read: Vec<Read> = modules.iter().map(Read::of).collect();
    let places: FxHashMap<ModuleId, usize> = modules.iter().map(|it| it.id).zip(0..).collect();
    let mut changed = Vec::new();
    for (place, module) in modules.iter().enumerate() {
        let mut edits: Vec<Span> = Vec::new();
        let mut copies = String::new();
        for import in &read[place].imports {
            let Some((home, helper)) = import.helper(&read, &places) else {
                continue;
            };
            let is_typescript = module.source_type.is_typescript();
            let is_shadowed = || {
                let mut globals = helper.globals.iter();
                globals.any(|it| read[place].names.contains(it))
            };
            // A constant has no value before its module runs, which only modules that import each
            // other can see.
            if home == place
                || helper.has_types && !is_typescript
                || is_shadowed()
                || helper.is_constant && reaches(modules, &places, home, place)
            {
                continue;
            }
            edits.push(import.specifier);
            copies.push('\n');
            copies.push_str(helper.keywords);
            copies.push(' ');
            copies.push_str(&import.local);
            copies.push_str(&helper.code);
        }
        if !edits.is_empty() {
            edits.sort_unstable_by_key(|it| it.start);
            let mut source = String::with_capacity(module.source.len() + copies.len());
            let mut end = 0;
            for edit in edits {
                source.push_str(&module.source[end..edit.start as usize]);
                end = edit.end as usize;
            }
            source.push_str(&module.source[end..]);
            source.push_str(&copies);
            source.push('\n');
            changed.push((place, source));
        }
    }
    changed
}

/// Whether a module imports another one, perhaps through others.
pub(crate) fn reaches(
    modules: &[Module],
    places: &FxHashMap<ModuleId, usize>,
    from: usize,
    to: usize,
) -> bool {
    let mut seen: FxHashSet<usize> = FxHashSet::default();
    let mut left = vec![from];
    while let Some(place) = left.pop() {
        if place == to {
            return true;
        }
        if seen.insert(place) {
            left.extend(
                modules[place]
                    .imports
                    .iter()
                    .filter_map(|it| match it.target {
                        ImportTarget::Module(id) => places.get(&id).copied(),
                        _ => None,
                    }),
            );
        }
    }
    false
}

/// A function that can be copied.
#[derive(Debug)]
struct Helper {
    /// All that follows its name.
    code: String,
    /// What comes before its name.
    keywords: &'static str,
    has_types: bool,
    is_constant: bool,
    /// The names of the globals that it uses.
    globals: Vec<String>,
}

/// A name that a module imports and only calls.
#[derive(Debug)]
struct Import {
    local: String,
    imported: String,
    from: ModuleId,
    /// What to leave out to import it no more.
    specifier: Span,
}

impl Import {
    /// The function that it is, and the place of the module that has it.
    fn helper<'r>(
        &self,
        read: &'r [Read],
        places: &FxHashMap<ModuleId, usize>,
    ) -> Option<(usize, &'r Helper)> {
        let (mut place, mut name) = (*places.get(&self.from)?, &self.imported);
        for _ in 0..MOST_STEPS {
            match read[place].exports.get(name)? {
                Export::Own(name) => return Some((place, read[place].helpers.get(name)?)),
                Export::Other(from, imported) => (place, name) = (*places.get(from)?, imported),
            }
        }
        None
    }
}

/// What a name that a module exports is.
#[derive(Debug)]
enum Export {
    /// What has this name in the module.
    Own(String),
    /// What another module exports with this name.
    Other(ModuleId, String),
}

/// What there is to know about a module.
#[derive(Debug, Default)]
struct Read {
    helpers: FxHashMap<String, Helper>,
    exports: FxHashMap<String, Export>,
    imports: Vec<Import>,
    /// The names in its outermost scope.
    names: FxHashSet<String>,
}

impl Read {
    fn of(module: &Module) -> Self {
        let mut read = Self::default();
        // How such a module starts says what it is, and it only imports what its code runs in.
        if is_sloppy(&module.source) {
            return read;
        }
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &module.source, module.source_type).parse();
        let semantic = SemanticBuilder::new()
            .with_enum_eval(true)
            .with_build_nodes(true)
            .build(&parsed.program)
            .semantic;
        let scoping = semantic.scoping();
        let names = scoping.get_bindings(scoping.root_scope_id()).keys();
        read.names = names.map(ToString::to_string).collect();
        let reader = Reader {
            module,
            semantic: &semantic,
        };
        for statement in &parsed.program.body {
            reader.read(&mut read, statement);
        }
        read
    }
}

/// Notes what `export { … }` exports. `of` is what one with a name is.
fn export(read: &mut Read, specifiers: &[ExportSpecifier<'_>], of: impl Fn(String) -> Export) {
    for it in specifiers {
        let export = of(it.local.name().to_string());
        read.exports.insert(it.exported.name().to_string(), export);
    }
}

struct Reader<'r, 'a> {
    module: &'r Module,
    semantic: &'r Semantic<'a>,
}

impl<'a> Reader<'_, 'a> {
    fn read(&self, read: &mut Read, statement: &Statement<'a>) {
        match statement {
            Statement::FunctionDeclaration(it) => self.function(read, it),
            Statement::VariableDeclaration(it) => self.constants(read, it),
            Statement::ImportDeclaration(it) => self.import(read, it),
            Statement::ExportDefaultDeclaration(it) => {
                use oxc_ast::ast::ExportDefaultDeclarationKind as Default;
                let name = match &it.declaration {
                    Default::FunctionDeclaration(function) => {
                        self.function(read, function);
                        function.id.as_ref().map(|it| it.name)
                    }
                    Default::Identifier(it) => Some(it.name),
                    _ => None,
                };
                if let Some(name) = name {
                    let export = Export::Own(name.to_string());
                    read.exports.insert("default".to_owned(), export);
                }
            }
            Statement::ExportDeclaration(it) => self.declaration(read, &it.declaration),
            Statement::ExportNamedDeclaration(it) => {
                export(read, &it.specifiers, Export::Own);
            }
            Statement::ExportFromDeclaration(it) => {
                if let Some(from) = self.target(it.source.span) {
                    export(read, &it.specifiers, |name| Export::Other(from, name));
                }
            }
            _ => {}
        }
    }

    /// Something that is exported where it is declared.
    fn declaration(&self, read: &mut Read, it: &Declaration<'a>) {
        let mut names = Vec::new();
        match it {
            Declaration::FunctionDeclaration(function) => {
                self.function(read, function);
                names.extend(function.id.as_ref().map(|it| it.name));
            }
            Declaration::VariableDeclaration(variables) => {
                self.constants(read, variables);
                let declarators = variables.declarations.iter();
                names.extend(declarators.filter_map(|it| it.id.get_identifier_name()));
            }
            _ => {}
        }
        for name in names {
            let name = name.to_string();
            read.exports.insert(name.clone(), Export::Own(name));
        }
    }

    /// The module that an import or export at `span` is of.
    fn target(&self, span: Span) -> Option<ModuleId> {
        let mut imports = self.module.imports.iter();
        let import = imports.find(|it| it.span == span && it.kind == ImportKind::Static)?;
        match import.target {
            ImportTarget::Module(id) => Some(id),
            _ => None,
        }
    }

    fn import(&self, read: &mut Read, it: &ImportDeclaration<'a>) {
        let Some(from) = self.target(it.source.span) else {
            return;
        };
        let source = &self.module.source;
        for specifier in it.specifiers.iter().flatten() {
            let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier else {
                continue;
            };
            let mut span = specifier.span;
            let rest = &source[span.end as usize..];
            let next = rest.trim_start();
            if next.starts_with(',') {
                let skipped = rest.len() - next.len() + 1;
                span.end += u32::try_from(skipped).expect("sources are shorter than 4 GB");
            } else if !next.starts_with('}') {
                // A comment.
                continue;
            }
            if self.is_only_called(specifier.local.symbol_id()) {
                read.imports.push(Import {
                    local: specifier.local.name.to_string(),
                    imported: specifier.imported.name().to_string(),
                    from,
                    specifier: span,
                });
            }
        }
    }

    /// Whether the module does something with this, and only calls it.
    fn is_only_called(&self, symbol: SymbolId) -> bool {
        let nodes = self.semantic.nodes();
        let mut references = self.semantic.symbol_references(symbol).peekable();
        references.peek().is_some()
            && references.all(|it| {
                let span = nodes.kind(it.node_id()).span();
                matches!(nodes.parent_kind(it.node_id()), AstKind::CallExpression(call)
                    if call.callee.span() == span && !call.optional)
            })
    }

    fn constants(&self, read: &mut Read, it: &VariableDeclaration<'a>) {
        if it.kind != VariableDeclarationKind::Const {
            return;
        }
        for declarator in &it.declarations {
            if let VariableDeclarator {
                id: BindingPattern::BindingIdentifier(name),
                type_annotation: None,
                init: Some(Expression::ArrowFunctionExpression(function)),
                ..
            } = declarator
                && let Some(helper) = self.arrow(function)
            {
                read.helpers.insert(name.name.to_string(), helper);
            }
        }
    }

    fn arrow(&self, it: &ArrowFunctionExpression<'a>) -> Option<Helper> {
        if it.r#async {
            return None;
        }
        let source = &self.module.source;
        let text = |span: Span| span.source_text(source);
        let mut code = String::new();
        code.push_str(it.type_parameters.as_ref().map_or("", |it| text(it.span)));
        let parameters = text(it.params.span);
        if parameters.starts_with('(') {
            code.push_str(parameters);
        } else {
            code = format!("{code}({parameters})");
        }
        code.push_str(it.return_type.as_ref().map_or("", |it| text(it.span)));
        match &it.body {
            ArrowFunctionBody::FunctionBody(body) => {
                code.push(' ');
                code.push_str(text(body.span));
            }
            body => {
                code = format!("{code} {{\n\treturn ({});\n}}", text(body.span()));
            }
        }
        let mut check = Check::default();
        check.visit_arrow_function_expression(it);
        let mut helper = self.helper(&check, it.span, code, MOST_NODES)?;
        helper.is_constant = true;
        Some(helper)
    }

    fn function(&self, read: &mut Read, it: &Function<'a>) {
        let (Some(name), Some(body)) = (&it.id, &it.body) else {
            return;
        };
        let symbol = name.symbol_id();
        let scoping = self.semantic.scoping();
        // A copy can have another name, which one that calls itself doesn't know.
        let is_in_itself = |reference: &Reference| {
            let span = self.semantic.nodes().kind(reference.node_id()).span();
            reference.is_write() || it.span.contains_inclusive(span)
        };
        let is_known = scoping.symbol_redeclarations(symbol).is_empty()
            && !self.semantic.symbol_references(symbol).any(is_in_itself);
        let most_nodes = if it.generator || takes_iterable(&it.params) {
            MOST_NODES_OF_LOOPS
        } else if it.r#async {
            return;
        } else {
            MOST_NODES
        };
        if it.this_param.is_some() || !is_known {
            return;
        }
        let mut check = Check::default();
        check.visit_function_body(body);
        check.visit_formal_parameters(&it.params);
        check.has_types |= it.return_type.is_some() || it.type_parameters.is_some();
        let code = Span::new(name.span.end, it.span.end).source_text(&self.module.source);
        if let Some(mut helper) = self.helper(&check, it.span, code.to_owned(), most_nodes) {
            helper.keywords = match (it.r#async, it.generator) {
                (false, false) => "function",
                (false, true) => "function*",
                (true, false) => "async function",
                (true, true) => "async function*",
            };
            read.helpers.insert(name.name.to_string(), helper);
        }
    }

    /// What is at `span`, if it uses nothing around it.
    fn helper(&self, check: &Check, span: Span, code: String, most_nodes: usize) -> Option<Helper> {
        if check.is_bound || check.nodes > most_nodes {
            return None;
        }
        let scoping = self.semantic.scoping();
        let mut globals = Vec::new();
        for node in self.semantic.nodes().iter() {
            let AstKind::IdentifierReference(id) = node.kind() else {
                continue;
            };
            if !span.contains_inclusive(id.span) {
                continue;
            }
            match scoping.get_reference(id.reference_id()).symbol_id() {
                Some(symbol) if !span.contains_inclusive(scoping.symbol_span(symbol)) => {
                    return None;
                }
                Some(_) => {}
                None => globals.push(id.name.to_string()),
            }
        }
        Some(Helper {
            code,
            keywords: "function",
            has_types: check.has_types,
            is_constant: false,
            globals,
        })
    }
}

/// Whether a parameter is declared to be something that a loop goes through.
fn takes_iterable(parameters: &FormalParameters<'_>) -> bool {
    let mut types = parameters.items.iter().filter_map(|it| {
        let TSType::TSTypeReference(ty) = &it.type_annotation.as_ref()?.type_annotation else {
            return None;
        };
        ty.type_name.get_identifier_reference()
    });
    types.any(|it| {
        matches!(
            it.name.as_str(),
            "Iterable" | "AsyncIterable" | "Generator" | "AsyncGenerator"
        )
    })
}

/// Finds what keeps a function where it is, and how large it is.
#[derive(Debug, Default)]
struct Check {
    is_bound: bool,
    has_types: bool,
    nodes: usize,
}

impl<'a> Visit<'a> for Check {
    fn enter_node(&mut self, _: AstKind<'a>) {
        self.nodes += 1;
    }

    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.is_bound = true;
    }

    fn visit_super(&mut self, _: &Super) {
        self.is_bound = true;
    }

    fn visit_import_meta(&mut self, _: &ImportMeta) {
        self.is_bound = true;
    }

    fn visit_new_target(&mut self, _: &NewTarget) {
        self.is_bound = true;
    }

    fn visit_import_expression(&mut self, _: &ImportExpression<'a>) {
        self.is_bound = true;
    }

    fn visit_class(&mut self, _: &Class<'a>) {
        self.is_bound = true;
    }

    /// Each has an object of its own that it passes on every time.
    fn visit_tagged_template_expression(&mut self, _: &TaggedTemplateExpression<'a>) {
        self.is_bound = true;
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        // `eval(…)` sees what is around it.
        self.is_bound |= it.callee.is_specific_id("eval");
        walk::walk_call_expression(self, it);
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.nodes += 1;
        self.is_bound |= it.name == "arguments";
    }

    fn visit_ts_type_annotation(&mut self, _: &TSTypeAnnotation<'a>) {
        self.has_types = true;
    }

    fn visit_ts_type_parameter_declaration(&mut self, _: &TSTypeParameterDeclaration<'a>) {
        self.has_types = true;
    }

    fn visit_ts_this_parameter(&mut self, _: &TSThisParameter<'a>) {
        self.is_bound = true;
    }
}

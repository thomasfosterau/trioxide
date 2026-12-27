//! A copy of functions that take the name of a property for each name they get.
//!
//! ```js
//! function sumOf(rows, key) {
//!     return rows.reduce((sum, row) => sum + row[key], 0);
//! }
//! sumOf(orders, "amount");
//! ```
//!
//! Compiled as it is, `row[key]` could be any property of an object, and so would each `row` be one.
//! The call becomes one of `sumOf$key_amount`, a copy with `row["amount"]`. The parameter stays, so
//! that calls stay as they are. This comes before the JS passes, which then see which property it is.
//!
//! What a copy passes on is a literal too, so further rounds copy the functions that get it.
//!
//! The same makes a copy for how long the lists are that a function returns which another one gets;
//! see `list_getters`.

use std::{collections::BTreeMap, fmt::Write as _};

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Argument, BindingPattern, CallExpression, ExportSpecifier, Expression, FormalParameters,
        Function, IdentifierReference, ImportDeclarationSpecifier, ImportOrExportKind,
        ModuleExportName, VariableDeclaration,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{AstNodes, Semantic, SemanticBuilder};
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::{node::NodeId, scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::ModuleId;
use trioxide_project::{ImportTarget, Module, ModuleGraph};

use crate::{
    list_getters::{self, Change},
    text_edits::{Edit, apply},
};

/// What functions are copied for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum For {
    /// The names of properties that they get.
    Keys,
    /// How long the lists are that functions return which they get.
    Lists,
}

impl For {
    /// What separates the name of a function from what its copy is for.
    fn separator(self) -> &'static str {
        match self {
            Self::Keys => "$key_",
            Self::Lists => "$list_",
        }
    }
}

/// How many copies a function can have. One that gets more names, such as one that looks up
/// messages, probably reads a dictionary.
const MOST_COPIES: usize = 8;

/// How long a function can be.
const MOST_FUNCTION: u32 = 4_000;

/// How large all copies can be together.
const MOST_TEXT: usize = 200_000;

/// How often a copy can pass a name on to another function.
const ROUNDS: usize = 4;

/// Changes the sources of the modules. Returns whether any did change.
pub(crate) fn split(graph: &mut ModuleGraph, of: For) -> bool {
    if of == For::Lists && !list_getters::has_any(graph.modules()) {
        return false;
    }
    let mut size = 0;
    for round in 0..ROUNDS {
        let modules = graph.modules();
        if round == 0 && modules.iter().any(|it| it.source.contains(of.separator())) {
            return false;
        }
        let changed = Program::of(modules, of).plan(modules, of, &mut size);
        if changed.is_empty() {
            return round > 0;
        }
        let changed: Vec<_> = changed
            .into_iter()
            .map(|(place, source)| (modules[place].path.clone(), source))
            .collect();
        for (path, source) in changed {
            graph.set_source(&path, Some(source));
        }
    }
    true
}

/// A variable, by the place of its module.
type Variable = (usize, SymbolId);

/// A function that calls can be told of.
#[derive(Debug)]
struct Declared {
    name: String,
    /// Where its name is declared.
    at: Span,
    /// The declaration, which a copy repeats.
    whole: Span,
    /// What a copy comes after.
    end: u32,
    parameters: Vec<Option<Parameter>>,
    /// Whether other modules can import it by its name.
    is_exported: bool,
}

/// A parameter that nothing assigns.
#[derive(Debug)]
struct Parameter {
    symbol: SymbolId,
    uses: Vec<Use>,
    /// Whether it is the name of a property here, or in what gets it from here.
    is_key: bool,
    /// What changes where it returns lists, once it is known how long they are.
    lists: Vec<Change>,
}

#[derive(Debug)]
struct Use {
    span: Span,
    form: Form,
}

/// Where a parameter is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// `object[key]`, `f(key)` or `{ [key]: 1 }`, where any literal can be.
    Any,
    /// `{ key }`
    Shorthand,
    Other,
}

/// A call of a function by its name.
#[derive(Debug)]
struct Call {
    callee: Span,
    variable: Variable,
    arguments: Vec<Passed>,
}

#[derive(Debug)]
enum Passed {
    Literal(Literal),
    Variable(SymbolId),
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Literal {
    text: String,
    /// What the name of a copy says for it.
    name: String,
    /// How long the lists are that it returns, if it is a function.
    count: Option<usize>,
}

#[derive(Default)]
struct Program {
    functions: FxHashMap<Variable, Declared>,
    /// The calls of each module.
    calls: Vec<Vec<Call>>,
    /// What the variables that a module imports are: the module, its name there and where to import
    /// more.
    imports: FxHashMap<Variable, (ModuleId, String, Span)>,
    /// The names that each module declares anywhere.
    names: Vec<FxHashSet<String>>,
    /// Modules whose exports the program can list.
    shown: FxHashSet<ModuleId>,
}

impl Program {
    fn of(modules: &[Module], of: For) -> Self {
        let mut program = Self::default();
        for (place, module) in modules.iter().enumerate() {
            let allocator = Allocator::default();
            let parsed = Parser::new(&allocator, &module.source, module.source_type).parse();
            let semantic = SemanticBuilder::new().with_build_nodes(true);
            let semantic = semantic.build(&parsed.program).semantic;
            let names = semantic.scoping().symbol_names();
            program.names.push(names.map(str::to_owned).collect());
            let mut reader = Reader {
                place,
                of,
                module,
                semantic: &semantic,
                calls: Vec::new(),
                exported: FxHashSet::default(),
                overloaded: FxHashSet::default(),
                found: Vec::new(),
                program: &mut program,
            };
            // What can't be read, or has names that only the running program knows, stays as it is.
            let globals = semantic.scoping().root_unresolved_references();
            if parsed.diagnostics.is_empty() && !globals.contains_key("eval") {
                reader.visit_program(&parsed.program);
            }
            let Reader {
                calls,
                exported,
                overloaded,
                found,
                ..
            } = reader;
            program.calls.push(calls);
            for (symbol, mut function) in found {
                if !overloaded.contains(&function.name) {
                    function.is_exported |= exported.contains(&symbol);
                    program.functions.insert((place, symbol), function);
                }
            }
        }
        program.pass_on(modules);
        program
    }

    /// The function that a variable is, which another module may declare.
    fn function(&self, modules: &[Module], variable: Variable) -> Option<Variable> {
        if self.functions.contains_key(&variable) {
            return Some(variable);
        }
        let (module, name, _) = self.imports.get(&variable)?;
        if self.shown.contains(module) {
            return None;
        }
        let place = modules.iter().position(|it| it.id == *module)?;
        let mut functions = self.functions.iter();
        let (found, _) =
            functions.find(|((at, _), it)| *at == place && it.is_exported && it.name == *name)?;
        Some(*found)
    }

    /// Finds the parameters that are only passed on to functions which use them as names.
    fn pass_on(&mut self, modules: &[Module]) {
        let mut passed = Vec::new();
        for (place, calls) in self.calls.iter().enumerate() {
            for call in calls {
                let Some(callee) = self.function(modules, call.variable) else {
                    continue;
                };
                for (index, it) in call.arguments.iter().enumerate() {
                    if let Passed::Variable(symbol) = it {
                        passed.push(((place, *symbol), callee, index));
                    }
                }
            }
        }
        if passed.is_empty() {
            return;
        }
        let keys = |it: &Self| -> FxHashSet<Variable> {
            let functions = it.functions.iter();
            let keys = functions.flat_map(|((place, _), it)| {
                let parameters = it.parameters.iter().flatten().filter(|it| it.is_key);
                parameters.map(|it| (*place, it.symbol))
            });
            keys.collect()
        };
        loop {
            let known = keys(self);
            let more: FxHashSet<Variable> = passed
                .iter()
                .filter(|(from, callee, index)| {
                    !known.contains(from)
                        && matches!(self.functions[callee].parameters.get(*index),
                            Some(Some(it)) if it.is_key)
                })
                .map(|(from, ..)| *from)
                .collect();
            let mut has_more = false;
            for ((place, _), function) in &mut self.functions {
                for it in function.parameters.iter_mut().flatten() {
                    if !it.is_key && more.contains(&(*place, it.symbol)) {
                        it.is_key = true;
                        has_more = true;
                    }
                }
            }
            if !has_more {
                return;
            }
        }
    }

    /// The names that a call passes, by the parameters of the function.
    fn given<'c>(function: &Declared, call: &'c Call) -> Vec<(usize, &'c Literal)> {
        let parameters = function.parameters.iter().zip(&call.arguments);
        let given = parameters.enumerate().filter_map(|(index, it)| match it {
            (Some(parameter), Passed::Literal(literal)) if parameter.is_key => {
                Some((index, literal))
            }
            _ => None,
        });
        given.collect()
    }

    fn plan(&self, modules: &[Module], of: For, size: &mut usize) -> Vec<(usize, String)> {
        // Each copy that a call needs, with the calls that need it.
        let mut copies: BTreeMap<(usize, u32), BTreeMap<String, Copy<'_>>> = BTreeMap::new();
        for (place, calls) in self.calls.iter().enumerate() {
            for call in calls {
                let Some(variable) = self.function(modules, call.variable) else {
                    continue;
                };
                let function = &self.functions[&variable];
                let given = Self::given(function, call);
                if given.is_empty() {
                    continue;
                }
                let mut suffix = of.separator().to_owned();
                for (index, _) in function.parameters.iter().enumerate() {
                    if let Some((_, literal)) = given.iter().find(|(at, _)| *at == index) {
                        let _ = write!(suffix, "{index}{}", literal.name);
                    }
                }
                let of_function = copies.entry((variable.0, function.whole.start));
                let copy = of_function.or_default().entry(suffix);
                let copy = copy.or_insert_with(|| Copy {
                    variable,
                    given,
                    calls: Vec::new(),
                });
                copy.calls.push((place, call));
            }
        }
        let mut edits: Vec<Vec<Edit>> = modules.iter().map(|_| Vec::new()).collect();
        let mut inserted: Vec<(usize, &Declared, String, Vec<Edit>)> = Vec::new();
        for of_function in copies.values().filter(|it| it.len() <= MOST_COPIES) {
            for (suffix, copy) in of_function {
                let place = copy.variable.0;
                let function = &self.functions[&copy.variable];
                let is_made = self.names[place].contains(&format!("{}{suffix}", function.name));
                // One in another one is copied in the next round.
                let mut others = inserted.iter().filter(|it| it.0 == place);
                let is_nested = others.any(|(_, it, ..)| {
                    it.whole != function.whole
                        && (it.whole.contains_inclusive(function.whole)
                            || function.whole.contains_inclusive(it.whole))
                });
                if !is_made {
                    if is_nested || *size > MOST_TEXT {
                        continue;
                    }
                    *size += function.whole.size() as usize;
                    inserted.push((
                        place,
                        function,
                        suffix.clone(),
                        copy.edits(function, suffix),
                    ));
                }
                let mut imported: FxHashSet<(usize, Span)> = FxHashSet::default();
                for (at, call) in &copy.calls {
                    edits[*at].push(Edit::insert(call.callee.end, suffix.clone()));
                    if let Some((_, name, specifier)) = self.imports.get(&call.variable)
                        && imported.insert((*at, *specifier))
                    {
                        let local = call.callee.source_text(&modules[*at].source);
                        let copy = format!("{local}{suffix}");
                        if !self.names[*at].contains(&copy) {
                            let text = format!(", {name}{suffix} as {copy}");
                            edits[*at].push(Edit::insert(specifier.end, text));
                        }
                    }
                }
            }
        }
        let texts: Vec<_> = inserted
            .into_iter()
            .map(|(place, function, suffix, mut own)| {
                let calls = edits[place].iter();
                own.extend(
                    calls
                        .filter(|it| function.whole.contains_inclusive(it.span))
                        .cloned(),
                );
                let text = apply(&modules[place].source, function.whole, own);
                let mut text = format!("\n{text}");
                if function.is_exported {
                    let _ = write!(text, "\nexport {{ {}{suffix} }};", function.name);
                }
                text.push('\n');
                (place, Edit::insert(function.end, text))
            })
            .collect();
        for (place, edit) in texts {
            edits[place].push(edit);
        }
        let changed = edits.into_iter().enumerate();
        let changed = changed.filter(|(_, edits)| !edits.is_empty());
        let changed = changed.map(|(place, edits)| {
            let source = &modules[place].source;
            let whole = Span::new(0, u32::try_from(source.len()).unwrap_or(u32::MAX));
            (place, apply(source, whole, edits))
        });
        changed.collect()
    }
}

/// A copy of a function.
struct Copy<'c> {
    variable: Variable,
    /// The parameters that are literals.
    given: Vec<(usize, &'c Literal)>,
    calls: Vec<(usize, &'c Call)>,
}

impl Copy<'_> {
    /// What it changes, apart from calls.
    fn edits(&self, function: &Declared, suffix: &str) -> Vec<Edit> {
        let mut edits = vec![Edit::insert(function.at.end, suffix.to_owned())];
        for (index, literal) in &self.given {
            let parameter = function.parameters[*index].as_ref();
            if let Some(count) = literal.count {
                let changes = parameter.into_iter().flat_map(|it| &it.lists);
                edits.extend(changes.map(|it| it.edit(count)));
                continue;
            }
            for it in parameter.into_iter().flat_map(|it| &it.uses) {
                let text = &literal.text;
                edits.push(match it.form {
                    Form::Any => Edit {
                        span: it.span,
                        text: text.clone(),
                    },
                    Form::Other => Edit {
                        span: it.span,
                        text: format!("({text})"),
                    },
                    Form::Shorthand => Edit::insert(it.span.end, format!(": {text}")),
                });
            }
        }
        edits
    }
}

/// Collects what a module declares and calls.
struct Reader<'s, 'a, 'p> {
    place: usize,
    of: For,
    module: &'s Module,
    semantic: &'s Semantic<'a>,
    calls: Vec<Call>,
    /// The variables that are exported by their own names.
    exported: FxHashSet<SymbolId>,
    /// The names of the functions with several signatures.
    overloaded: FxHashSet<String>,
    found: Vec<(SymbolId, Declared)>,
    program: &'p mut Program,
}

impl Reader<'_, '_, '_> {
    fn nodes(&self) -> &AstNodes<'_> {
        self.semantic.nodes()
    }

    fn symbol_of(&self, it: &IdentifierReference<'_>) -> Option<SymbolId> {
        let reference = self
            .semantic
            .scoping()
            .get_reference(it.reference_id.get()?);
        reference.symbol_id()
    }

    /// The part of a statement list that a declaration is, and whether it is an export.
    fn statement(&self, declaration: NodeId) -> Option<(Span, bool)> {
        let is_list = |it: AstKind<'_>| {
            matches!(
                it,
                AstKind::Program(_) | AstKind::FunctionBody(_) | AstKind::BlockStatement(_)
            )
        };
        let own = self.nodes().kind(declaration).span();
        let parent = self.nodes().parent_id(declaration);
        match self.nodes().kind(parent) {
            it if is_list(it) => Some((own, false)),
            AstKind::ExportDeclaration(it) => Some((it.span, true)),
            AstKind::ExportDefaultDeclaration(it) => Some((it.span, false)),
            _ => None,
        }
    }

    fn add(
        &mut self,
        (name, at, symbol): (&str, Span, SymbolId),
        declaration: NodeId,
        parameters: &FormalParameters<'_>,
        body: Span,
    ) {
        let Some((statement, is_exported)) = self.statement(declaration) else {
            return;
        };
        let whole = self.nodes().kind(declaration).span();
        if whole.size() > MOST_FUNCTION || self.semantic.scoping().symbol_is_mutated(symbol) {
            return;
        }
        let parameters: Vec<_> = parameters
            .items
            .iter()
            .map(|it| {
                let BindingPattern::BindingIdentifier(id) = &it.pattern else {
                    return None;
                };
                self.parameter(id.symbol_id.get()?, body, whole)
            })
            .collect();
        if parameters.iter().all(Option::is_none) {
            return;
        }
        let mut unusual = Unusual(false);
        match self.nodes().kind(declaration) {
            AstKind::Function(it) => unusual.visit_function(it, ScopeFlags::Function),
            AstKind::VariableDeclaration(it) => unusual.visit_variable_declaration(it),
            _ => return,
        }
        if unusual.0 {
            return;
        }
        self.found.push((
            symbol,
            Declared {
                name: name.to_owned(),
                at,
                whole,
                end: statement.end,
                parameters,
                is_exported,
            },
        ));
    }

    /// What a parameter is used for, if a literal can be there instead.
    fn parameter(&self, symbol: SymbolId, body: Span, whole: Span) -> Option<Parameter> {
        let scoping = self.semantic.scoping();
        if scoping.symbol_is_mutated(symbol) {
            return None;
        }
        if self.of == For::Lists {
            let source = &self.module.source;
            return Some(Parameter {
                symbol,
                uses: Vec::new(),
                is_key: true,
                lists: list_getters::changes(self.semantic, source, symbol, whole)?,
            });
        }
        let mut is_key = false;
        let mut uses = Vec::new();
        for reference in scoping.get_resolved_references(symbol) {
            let node = reference.node_id();
            let span = self.nodes().kind(node).span();
            // Types and other parameters keep the parameter.
            if !reference.is_read() || reference.is_type() {
                return None;
            }
            if !body.contains_inclusive(span) {
                continue;
            }
            let form = match self.nodes().parent_kind(node) {
                AstKind::ComputedMemberExpression(it) if it.expression.span() == span => {
                    is_key = true;
                    Form::Any
                }
                AstKind::ObjectProperty(it) if it.shorthand => Form::Shorthand,
                AstKind::ObjectProperty(it) if it.key.span() == span => {
                    is_key = true;
                    Form::Any
                }
                AstKind::CallExpression(it) if it.callee.span() != span => Form::Any,
                AstKind::TSTypeQuery(_) => return None,
                _ => Form::Other,
            };
            uses.push(Use { span, form });
        }
        Some(Parameter {
            symbol,
            uses,
            is_key,
            lists: Vec::new(),
        })
    }

    /// Only texts: what a number is for is probably a list, whose elements are alike.
    fn literal(&self, it: &Argument<'_>) -> Option<Literal> {
        if self.of == For::Lists {
            let count = list_getters::returned_count(it)?;
            return Some(Literal {
                text: String::new(),
                name: format!("n{count}"),
                count: Some(count),
            });
        }
        let source = &self.module.source;
        match it {
            Argument::StringLiteral(it) => {
                let value = it.value.as_str()?;
                if value.len() > 40 {
                    return None;
                }
                let mut name = String::from("_");
                for it in value.chars() {
                    if it.is_ascii_alphanumeric() {
                        name.push(it);
                    } else {
                        let _ = write!(name, "${:x}_", u32::from(it));
                    }
                }
                Some(Literal {
                    text: it.span.source_text(source).to_owned(),
                    name,
                    count: None,
                })
            }
            _ => None,
        }
    }
}

impl<'a> Visit<'a> for Reader<'_, 'a, '_> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if let Some(id) = &it.id
            && it.is_declaration()
        {
            match &it.body {
                Some(body) => {
                    let name = (id.name.as_str(), id.span, id.symbol_id());
                    self.add(name, it.node_id.get(), &it.params, body.span);
                }
                None => {
                    self.overloaded.insert(id.name.to_string());
                }
            }
        }
        walk::walk_function(self, it, flags);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if let [declarator] = it.declarations.as_slice()
            && let BindingPattern::BindingIdentifier(id) = &declarator.id
            && declarator.type_annotation.is_none()
        {
            let name = (id.name.as_str(), id.span, id.symbol_id());
            match &declarator.init {
                Some(Expression::ArrowFunctionExpression(function)) => {
                    let body = function.body.span();
                    self.add(name, it.node_id.get(), &function.params, body);
                }
                Some(Expression::FunctionExpression(function)) if function.id.is_none() => {
                    if let Some(body) = &function.body {
                        self.add(name, it.node_id.get(), &function.params, body.span);
                    }
                }
                _ => {}
            }
        }
        walk::walk_variable_declaration(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::Identifier(callee) = &it.callee
            && !it.optional
            && let Some(symbol) = self.symbol_of(callee)
        {
            let mut arguments = Vec::new();
            for it in &it.arguments {
                arguments.push(match it {
                    Argument::SpreadElement(_) => break,
                    Argument::Identifier(id) => {
                        self.symbol_of(id).map_or(Passed::Other, Passed::Variable)
                    }
                    it => self.literal(it).map_or(Passed::Other, Passed::Literal),
                });
            }
            self.calls.push(Call {
                callee: callee.span,
                variable: (self.place, symbol),
                arguments,
            });
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_export_specifier(&mut self, it: &ExportSpecifier<'a>) {
        if let ModuleExportName::IdentifierReference(local) = &it.local
            && let Some(symbol) = self.symbol_of(local)
            && it.exported.name() == local.name
        {
            self.exported.insert(symbol);
        }
    }

    fn visit_import_declaration(&mut self, it: &oxc_ast::ast::ImportDeclaration<'a>) {
        let mut imports = self.module.imports.iter();
        let import = imports.find(|import| it.source.span.contains_inclusive(import.span));
        let Some(ImportTarget::Module(target)) = import.map(|it| &it.target) else {
            return;
        };
        for specifier in it.specifiers.iter().flatten() {
            match specifier {
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {
                    self.program.shown.insert(*target);
                }
                ImportDeclarationSpecifier::ImportSpecifier(it)
                    if it.import_kind == ImportOrExportKind::Value =>
                {
                    if let ModuleExportName::IdentifierName(imported) = &it.imported {
                        let variable = (self.place, it.local.symbol_id());
                        let from = (*target, imported.name.to_string(), it.span);
                        self.program.imports.insert(variable, from);
                    }
                }
                _ => {}
            }
        }
    }

    fn visit_export_all_declaration(&mut self, it: &oxc_ast::ast::ExportAllDeclaration<'a>) {
        self.show(it.span);
    }

    fn visit_import_expression(&mut self, it: &oxc_ast::ast::ImportExpression<'a>) {
        self.show(it.span);
        walk::walk_import_expression(self, it);
    }
}

impl Reader<'_, '_, '_> {
    /// Notes that the program could list the exports of a module that it imports in `span`.
    fn show(&mut self, span: Span) {
        for import in &self.module.imports {
            if let ImportTarget::Module(target) = import.target
                && span.contains_inclusive(import.span)
            {
                self.program.shown.insert(target);
            }
        }
    }
}

/// Finds what a copy of a function would do in another way.
struct Unusual(bool);

impl<'a> Visit<'a> for Unusual {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.0 |= it.name == "arguments";
    }

    fn visit_tagged_template_expression(&mut self, _: &oxc_ast::ast::TaggedTemplateExpression<'a>) {
        self.0 = true;
    }

    fn visit_with_statement(&mut self, _: &oxc_ast::ast::WithStatement<'a>) {
        self.0 = true;
    }
}

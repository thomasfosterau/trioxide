//! Classes in place of calls of the functions that make them.
//!
//! ```ts
//! function Named<B extends Constructor>(Base: B) {
//!     return class extends Base { name = ""; };
//! }
//! class Player extends Named(Moving(Entity)) {}
//! ```
//!
//! What `Named` returns extends a class that only the call knows, so nothing could be compiled to a
//! struct. Each call makes a class of its own, though. So this declares these before `Player`:
//! `class Moving$mixin_0 extends Entity` and `class Named$mixin_1 extends Moving$mixin_0`. That
//! comes before anything else, as TypeScript then knows more of them too.
//!
//! The only difference is the name of such a class, so this leaves programs alone that could see it.

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrowFunctionBody, BindingPattern, CallExpression, Class, Declaration,
        ExportDefaultDeclarationKind, Expression, FormalParameters, IdentifierReference,
        ImportDeclarationSpecifier, Statement,
    },
};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::ModuleId;
use trioxide_project::{ImportTarget, Module};

use crate::text_edits::{Edit, apply};

/// What separates the name of the function from the number of the class.
const MADE: &str = "$mixin_";

/// What a program would find the name of such a class with.
const READS_PARENTS: [&str; 4] = ["getPrototypeOf", "__proto__", "Proxy", MADE];

/// How large all classes can be together.
const MOST_TEXT: usize = 200_000;

/// A function that does nothing but return a class that extends its parameter.
struct Mixin {
    /// The class without its name and what it extends.
    parameters: String,
    body: String,
    /// Whether the class uses variables of its module.
    is_bound: bool,
    is_exported: bool,
}

/// The sources of the modules that change, by their places.
pub(crate) fn declare(modules: &[Module]) -> Vec<(usize, String)> {
    let has = |it: &Module, text: &str| it.source.contains(text);
    // Most programs have none.
    if !modules.iter().any(|it| extends_call(&it.source))
        || modules
            .iter()
            .any(|it| READS_PARENTS.iter().any(|text| has(it, text)))
    {
        return Vec::new();
    }
    let mut mixins: FxHashMap<(ModuleId, String), Mixin> = FxHashMap::default();
    let mut shown: FxHashSet<String> = FxHashSet::default();
    for module in modules {
        read(module, |semantic, body| {
            for statement in body {
                let (statement, is_exported) = match statement {
                    Statement::ExportDeclaration(it) => (Declared::Exported(&it.declaration), true),
                    statement => (Declared::Statement(statement), false),
                };
                if let Some((name, mixin)) = statement.mixin(semantic, &module.source, is_exported)
                {
                    mixins.insert((module.id, name), mixin);
                }
            }
            note_shown(semantic, &mut shown);
        });
    }
    if mixins.is_empty() {
        return Vec::new();
    }
    let mut size = 0;
    let mut changed = Vec::new();
    for (place, module) in modules.iter().enumerate() {
        let edits = read(module, |semantic, body| {
            let mut maker = Maker {
                module,
                semantic,
                mixins: &mixins,
                imports: imports(module, body),
                shown: &shown,
                edits: Vec::new(),
                count: 0,
            };
            for statement in body {
                maker.statement(statement);
            }
            maker.edits
        });
        if !edits.is_empty() {
            size += edits.iter().map(|it| it.text.len()).sum::<usize>();
            let whole = Span::new(0, u32::try_from(module.source.len()).unwrap_or(u32::MAX));
            changed.push((place, apply(&module.source, whole, edits)));
        }
    }
    if size > MOST_TEXT {
        changed.clear();
    }
    changed
}

/// Whether a source seems to have `extends f(`.
fn extends_call(source: &str) -> bool {
    source.match_indices("extends ").any(|(at, word)| {
        let rest = source[at + word.len()..].trim_start();
        let is_name = |it: char| it.is_alphanumeric() || it == '_' || it == '$';
        let after = rest.trim_start_matches(is_name);
        after.len() < rest.len() && after.starts_with('(')
    })
}

fn read<T>(module: &Module, with: impl FnOnce(&Semantic<'_>, &[Statement<'_>]) -> T) -> T {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, &module.source, module.source_type).parse();
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program)
        .semantic;
    with(&semantic, &parsed.program.body)
}

fn symbol_of(semantic: &Semantic<'_>, it: &IdentifierReference<'_>) -> Option<SymbolId> {
    let reference = semantic.scoping().get_reference(it.reference_id.get()?);
    reference.symbol_id()
}

/// Adds the names of what a module uses as more than a class, where its parents can be seen: it
/// could print it.
fn note_shown(semantic: &Semantic<'_>, shown: &mut FxHashSet<String>) {
    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::IdentifierReference(it) => {
                let is_it = |other: &Expression<'_>| other.span() == it.span;
                let is_class = match semantic.nodes().parent_kind(node.id()) {
                    AstKind::NewExpression(new) => is_it(&new.callee),
                    AstKind::Class(_)
                    | AstKind::TSTypeQuery(_)
                    | AstKind::TSTypeReference(_)
                    | AstKind::ExportSpecifier(_) => true,
                    AstKind::BinaryExpression(test) => {
                        test.operator.is_instance_of() && is_it(&test.right)
                    }
                    // `Player.create()`, but not `Player.name`.
                    AstKind::StaticMemberExpression(member) => is_it(&member.object),
                    AstKind::CallExpression(call) if is_it(&call.callee) => true,
                    // `class Player extends Named(Entity)`
                    AstKind::CallExpression(_) => {
                        let mut parents = semantic.nodes().ancestor_kinds(node.id());
                        let first = parents.find(|it| !matches!(it, AstKind::CallExpression(_)));
                        matches!(first, Some(AstKind::Class(_)))
                    }
                    _ => false,
                };
                if !is_class {
                    shown.insert(it.name.to_string());
                }
            }
            // Under another name, what is done with it isn't noticed.
            AstKind::ImportSpecifier(it) => {
                let imported = it.imported.name();
                if imported != it.local.name {
                    shown.insert(imported.to_string());
                }
            }
            _ => {}
        }
    }
}

/// Where the names come from that a module imports, by the names it has for them.
fn imports(module: &Module, body: &[Statement<'_>]) -> FxHashMap<String, (ModuleId, String)> {
    let mut found = FxHashMap::default();
    for statement in body {
        let Statement::ImportDeclaration(it) = statement else {
            continue;
        };
        let target = module
            .imports
            .iter()
            .find_map(|import| match import.target {
                ImportTarget::Module(id) if import.span == it.source.span => Some(id),
                _ => None,
            });
        let Some(target) = target else { continue };
        for specifier in it.specifiers.iter().flatten() {
            if let ImportDeclarationSpecifier::ImportSpecifier(it) = specifier {
                found.insert(
                    it.local.name.to_string(),
                    (target, it.imported.name().to_string()),
                );
            }
        }
    }
    found
}

enum Declared<'s, 'a> {
    Statement(&'s Statement<'a>),
    Exported(&'s Declaration<'a>),
}

impl Declared<'_, '_> {
    /// The mixin that this declares, with its name.
    fn mixin(
        &self,
        semantic: &Semantic<'_>,
        source: &str,
        is_exported: bool,
    ) -> Option<(String, Mixin)> {
        let (function, variable) = match self {
            Self::Statement(Statement::FunctionDeclaration(it))
            | Self::Exported(Declaration::FunctionDeclaration(it)) => (Some(it), None),
            Self::Statement(Statement::VariableDeclaration(it))
            | Self::Exported(Declaration::VariableDeclaration(it)) => (None, Some(it)),
            _ => return None,
        };
        let make = |parameters: &FormalParameters<'_>, class: &Class<'_>| {
            mixin(semantic, source, parameters, class, is_exported)
        };
        if let Some(it) = function {
            let id = it.id.as_ref()?;
            let is_same = !it.r#async
                && !it.generator
                && !semantic.scoping().symbol_is_mutated(id.symbol_id.get()?)
                && semantic
                    .scoping()
                    .symbol_redeclarations(id.symbol_id.get()?)
                    .is_empty();
            let class = returned(&it.body.as_ref().filter(|_| is_same)?.statements)?;
            return Some((id.name.to_string(), make(&it.params, class)?));
        }
        let variable = variable.filter(|it| it.kind.is_const())?;
        let [declarator] = variable.declarations.as_slice() else {
            return None;
        };
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return None;
        };
        let Some(Expression::ArrowFunctionExpression(it)) = &declarator.init else {
            return None;
        };
        let class = match &it.body {
            ArrowFunctionBody::FunctionBody(it) => returned(&it.statements)?,
            it => match it.to_expression().get_inner_expression() {
                Expression::ClassExpression(it) => it,
                _ => return None,
            },
        };
        let mixin = make(&it.params, class).filter(|_| !it.r#async)?;
        Some((id.name.to_string(), mixin))
    }
}

/// The class that a function returns if it does nothing else.
fn returned<'s, 'a>(body: &'s [Statement<'a>]) -> Option<&'s Class<'a>> {
    match body {
        [Statement::ReturnStatement(it)] => match it.argument.as_ref()?.get_inner_expression() {
            Expression::ClassExpression(it) => Some(it),
            _ => None,
        },
        [
            Statement::ClassDeclaration(class),
            Statement::ReturnStatement(it),
        ] => match it.argument.as_ref()?.get_inner_expression() {
            Expression::Identifier(id) if id.name == class.id.as_ref()?.name => Some(class),
            _ => None,
        },
        _ => None,
    }
}

fn mixin(
    semantic: &Semantic<'_>,
    source: &str,
    parameters: &FormalParameters<'_>,
    class: &Class<'_>,
    is_exported: bool,
) -> Option<Mixin> {
    let [parameter] = parameters.items.as_slice() else {
        return None;
    };
    let BindingPattern::BindingIdentifier(id) = &parameter.pattern else {
        return None;
    };
    let base = id.symbol_id.get()?;
    let heritage = class.heritage.as_ref()?;
    let Expression::Identifier(extended) = &heritage.expression else {
        return None;
    };
    let scoping = semantic.scoping();
    let is_plain = parameters.rest.is_none()
        && parameter.initializer.is_none()
        && class.decorators.is_empty()
        && !class.r#abstract
        && symbol_of(semantic, extended) == Some(base)
        && scoping.get_resolved_references(base).count() == 1;
    if !is_plain {
        return None;
    }
    let mut is_bound = false;
    for node in semantic.nodes().iter() {
        let span = node.kind().span();
        match node.kind() {
            AstKind::IdentifierReference(it) if class.body.span.contains_inclusive(span) => {
                if let Some(symbol) = symbol_of(semantic, it) {
                    // Its own name isn't the one of the new class.
                    if class.id.as_ref().and_then(|it| it.symbol_id.get()) == Some(symbol) {
                        return None;
                    }
                    is_bound |= scoping.symbol_scope_id(symbol) == scoping.root_scope_id();
                }
            }
            _ => {}
        }
    }
    let generics = class.type_parameters.as_ref();
    Some(Mixin {
        parameters: generics
            .map(|it| it.span.source_text(source).to_owned())
            .unwrap_or_default(),
        body: class.body.span.source_text(source).to_owned(),
        is_bound,
        is_exported,
    })
}

/// Declares the classes that the statements of a module make.
struct Maker<'s, 'a> {
    module: &'s Module,
    semantic: &'s Semantic<'a>,
    mixins: &'s FxHashMap<(ModuleId, String), Mixin>,
    imports: FxHashMap<String, (ModuleId, String)>,
    shown: &'s FxHashSet<String>,
    edits: Vec<Edit>,
    count: usize,
}

impl Maker<'_, '_> {
    fn statement(&mut self, statement: &Statement<'_>) {
        let class = match statement {
            Statement::ClassDeclaration(it) => it,
            Statement::ExportDeclaration(it) => match &it.declaration {
                Declaration::ClassDeclaration(it) => it,
                _ => return,
            },
            Statement::ExportDefaultDeclaration(it) => match &it.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(it) => it,
                _ => return,
            },
            _ => return,
        };
        // Its own constants can use what the class is.
        let (Some(id), Some(heritage)) = (&class.id, &class.heritage) else {
            return;
        };
        if self.shown.contains(id.name.as_str()) || !class.decorators.is_empty() {
            return;
        }
        let Expression::CallExpression(call) = &heritage.expression else {
            return;
        };
        let (mut declarations, count) = (String::new(), self.count);
        let Some(parent) = self.make(call, &mut declarations) else {
            self.count = count;
            return;
        };
        let at = statement.span().start;
        self.edits.push(Edit::insert(at, declarations));
        self.edits.push(Edit {
            span: call.span,
            text: parent,
        });
    }

    /// Declares the class that a call makes, after those that it extends, and returns its name.
    fn make(&mut self, call: &CallExpression<'_>, out: &mut String) -> Option<String> {
        let (Expression::Identifier(function), [argument]) = (&call.callee, &call.arguments[..])
        else {
            return None;
        };
        let symbol = symbol_of(self.semantic, function)?;
        let scoping = self.semantic.scoping();
        if call.optional || scoping.symbol_scope_id(symbol) != scoping.root_scope_id() {
            return None;
        }
        let name = function.name.as_str();
        let own = (self.module.id, name.to_owned());
        let is_own = self.mixins.contains_key(&own);
        let place = if is_own {
            &own
        } else {
            self.imports.get(name)?
        };
        let mixin = self.mixins.get(place)?;
        if !is_own && (mixin.is_bound || !mixin.is_exported) {
            return None;
        }
        let base = match argument {
            Argument::Identifier(it) => it.name.to_string(),
            Argument::CallExpression(it) => self.make(it, out)?,
            _ => return None,
        };
        let made = format!("{}{MADE}{}", name, self.count);
        self.count += 1;
        let Mixin {
            parameters, body, ..
        } = mixin;
        let class = format!("class {made}{parameters} extends {base} {body}\n");
        out.push_str(&class);
        Some(made)
    }
}

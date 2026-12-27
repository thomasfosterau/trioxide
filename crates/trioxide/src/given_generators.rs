//! Copies of functions that go through a generator which their caller makes.
//!
//! ```js
//! function* map(items, change) {
//!     for (const item of items) yield change(item);
//! }
//! function* rows(count) { … }
//! for (const id of map(rows(10), (row) => row.id)) show(id);
//! ```
//! becomes
//! ```js
//! function* map$of0($of1_count, change) {
//!     for (const item of rows($of1_count)) yield change(item);
//! }
//! for (const id of map$of0(10, (row) => row.id)) show(id);
//! ```
//!
//! The translator has a loop run the code of a generator itself if the loop is what calls it. A
//! generator that anything else gets is an object, and what it yields can be any value. Calling a
//! generator function runs none of its code, so the call can as well be where the function goes
//! through the generator, if that happens once at most. What the call passes is still evaluated
//! before. The same goes for a constant that holds a generator.
//!
//! This comes after the JS passes, for JavaScript as well: a copy gets the types of what its callers
//! pass, from the translator.

use std::fmt::Write as _;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, BindingPattern, CallExpression, Expression, FormalParameters, Function,
        IdentifierReference, VariableDeclarationKind, VariableDeclarator,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::{node::NodeId, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_project::Module;

use crate::text_edits::{Edit, apply, read};

/// What the name of a function and the number of its copy are separated by.
const COPY: &str = "$of";

/// How often a module is gone through. Each time, a function can get one more generator.
const ROUNDS: usize = 16;

/// How many copies a module can get. More are probably of functions that call themselves.
const MOST_COPIES: usize = 64;

/// The sources of the modules that change, by their places.
pub(crate) fn declare(modules: &[Module]) -> Vec<(usize, String)> {
    let mut changed = Vec::new();
    for (place, module) in modules.iter().enumerate() {
        if module.source.contains(COPY) {
            continue;
        }
        if let Some(source) = give(module) {
            changed.push((place, source));
        }
    }
    changed
}

/// Which copy this is: of which function, for which parameter, and for a call of which generator
/// function with how many arguments.
type Copy = (String, usize, String, usize);

fn give(module: &Module) -> Option<String> {
    let mut module = module.clone();
    let mut made = Names::default();
    let mut has_changed = false;
    for _ in 0..ROUNDS {
        let edits = read(&module, |semantic, body| {
            let mut giver = Giver {
                semantic,
                source: &module.source,
                made: &mut made,
                edits: Vec::new(),
            };
            for statement in body {
                giver.visit_statement(statement);
            }
            giver.edits
        });
        if made.copies.len() > MOST_COPIES {
            return None;
        }
        if edits.is_empty() {
            break;
        }
        has_changed = true;
        let end = u32::try_from(module.source.len()).unwrap_or(u32::MAX);
        module.source = apply(&module.source, Span::new(0, end), edits).into();
    }
    has_changed.then(|| module.source.to_string())
}

/// What has been given a name.
#[derive(Default)]
struct Names {
    copies: FxHashMap<Copy, String>,
    count: usize,
}

impl Names {
    /// A number that no name has yet.
    fn number(&mut self) -> usize {
        self.count += 1;
        self.count - 1
    }
}

/// A call of a generator function.
struct Made<'e, 'a> {
    name: &'e str,
    symbol: SymbolId,
    parameters: &'e FormalParameters<'a>,
    is_async: bool,
    call: &'e CallExpression<'a>,
}

/// A function that can have a copy.
struct Taker<'e, 'a> {
    name: &'e str,
    /// What declares it, and where that has its name.
    whole: Span,
    at: Span,
    parameters: &'e FormalParameters<'a>,
    /// The function.
    node: NodeId,
}

struct Giver<'s, 'a> {
    semantic: &'s Semantic<'a>,
    source: &'s str,
    made: &'s mut Names,
    edits: Vec<Edit>,
}

impl<'s, 'a> Giver<'s, 'a> {
    /// The variable that an identifier is, and what declares that, if nothing assigns it.
    fn declared(&self, it: &IdentifierReference<'a>) -> Option<(SymbolId, AstKind<'a>)> {
        let scoping = self.semantic.scoping();
        let symbol = scoping.get_reference(it.reference_id.get()?).symbol_id()?;
        let is_fixed =
            !scoping.symbol_is_mutated(symbol) && scoping.symbol_redeclarations(symbol).is_empty();
        let node = scoping.symbol_declaration(symbol);
        is_fixed.then(|| (symbol, self.semantic.nodes().kind(node)))
    }

    fn is_top_level(&self, symbol: SymbolId) -> bool {
        let scoping = self.semantic.scoping();
        scoping.symbol_scope_id(symbol) == scoping.root_scope_id()
    }

    /// The generator that an expression makes.
    fn made<'e>(&self, it: &'e Expression<'a>) -> Option<Made<'e, 'a>>
    where
        's: 'e,
        'a: 'e,
    {
        let Expression::CallExpression(call) = it else {
            return None;
        };
        let Expression::Identifier(callee) = &call.callee else {
            return None;
        };
        let (symbol, AstKind::Function(function)) = self.declared(callee)? else {
            return None;
        };
        let has_spread = call.arguments.iter().any(Argument::is_spread);
        // What a parameter has to do is done by the call.
        let is_plain = is_plain(&function.params);
        let is_known = function.generator && self.is_top_level(symbol);
        (is_known && is_plain && !call.optional && !has_spread).then_some(Made {
            name: callee.name.as_str(),
            symbol,
            parameters: &function.params,
            is_async: function.r#async,
            call,
        })
    }

    /// The function that a call calls, if that can have a copy.
    fn taker(&self, it: &CallExpression<'a>) -> Option<Taker<'a, 'a>> {
        let Expression::Identifier(callee) = &it.callee else {
            return None;
        };
        let (symbol, declaration) = self.declared(callee)?;
        if it.optional || !self.is_top_level(symbol) {
            return None;
        }
        let nodes = self.semantic.nodes();
        match declaration {
            AstKind::Function(function) => {
                let id = function.id.as_ref()?;
                let node = function.node_id();
                (!uses_arguments(function)).then_some(Taker {
                    name: id.name.as_str(),
                    whole: function.span,
                    at: id.span,
                    parameters: &function.params,
                    node,
                })
            }
            AstKind::VariableDeclarator(declarator) => {
                let AstKind::VariableDeclaration(declaration) =
                    nodes.parent_kind(declarator.node_id())
                else {
                    return None;
                };
                let is_only = declaration.kind == VariableDeclarationKind::Const
                    && declaration.declarations.len() == 1;
                let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                    return None;
                };
                let (parameters, node) = match declarator.init.as_ref()? {
                    Expression::ArrowFunctionExpression(it) => (&it.params, it.node_id()),
                    Expression::FunctionExpression(it) if !uses_arguments(it) => {
                        (&it.params, it.node_id())
                    }
                    _ => return None,
                };
                is_only.then_some(Taker {
                    name: id.name.as_str(),
                    whole: declaration.span,
                    at: id.span,
                    parameters,
                    node,
                })
            }
            _ => None,
        }
    }

    /// Where a function goes through what it gets as its parameter at `index`, if it does so at
    /// most once and that parameter is for nothing else.
    fn taken(
        &self,
        taker: &Taker<'a, 'a>,
        index: usize,
        is_async: bool,
        seen: &mut FxHashSet<(Span, usize)>,
    ) -> Option<NodeId> {
        let parameter = taker.parameters.items.get(index)?;
        let BindingPattern::BindingIdentifier(id) = &parameter.pattern else {
            return None;
        };
        if parameter.initializer.is_some() || !seen.insert((taker.at, index)) {
            return None;
        }
        self.only_use(id.symbol_id.get()?, taker.node, is_async, seen)
    }

    /// Where a loop goes through a variable of the function or block at `around`, if nothing else
    /// has it.
    fn only_use(
        &self,
        symbol: SymbolId,
        around: NodeId,
        is_async: bool,
        seen: &mut FxHashSet<(Span, usize)>,
    ) -> Option<NodeId> {
        let scoping = self.semantic.scoping();
        let nodes = self.semantic.nodes();
        let [reference] = scoping.get_resolved_reference_ids(symbol)[..] else {
            return None;
        };
        let reference = scoping.get_reference(reference);
        if reference.is_write() {
            return None;
        }
        let node = reference.node_id();
        let span = nodes.kind(node).span();
        if !self.is_used(node, span, is_async, seen) {
            return None;
        }
        // It could be there more than once in a loop, or later in a function.
        let mut inner = span;
        for (id, it) in nodes.ancestors_enumerated(node) {
            let kind = it.kind();
            if id == around {
                return Some(node);
            }
            let runs_once = match kind {
                AstKind::ForOfStatement(it) => it.right.span().contains_inclusive(inner),
                AstKind::ForInStatement(it) => it.right.span().contains_inclusive(inner),
                AstKind::ForStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::DoWhileStatement(_)
                | AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::Class(_)
                | AstKind::FormalParameters(_) => false,
                _ => true,
            };
            if !runs_once {
                return None;
            }
            inner = kind.span();
        }
        None
    }

    /// Whether something goes through the generator that is at a place.
    fn is_used(
        &self,
        node: NodeId,
        span: Span,
        is_async: bool,
        seen: &mut FxHashSet<(Span, usize)>,
    ) -> bool {
        match self.semantic.nodes().parent_kind(node) {
            AstKind::ForOfStatement(it) => it.right.span() == span && it.r#await == is_async,
            AstKind::SpreadElement(it) => {
                let list = self.semantic.nodes().parent_kind(it.node_id());
                !is_async && matches!(list, AstKind::ArrayExpression(_))
            }
            AstKind::YieldExpression(it) => it.delegate && self.is_in_async(node) == is_async,
            AstKind::CallExpression(it) if self.makes_array(it) => !is_async,
            AstKind::CallExpression(it) => {
                let Some(index) = it.arguments.iter().position(|it| it.span() == span) else {
                    return false;
                };
                let has_spread = it.arguments[..index].iter().any(Argument::is_spread);
                let taker = self.taker(it).filter(|_| !has_spread);
                taker.is_some_and(|it| self.taken(&it, index, is_async, seen).is_some())
            }
            _ => false,
        }
    }

    fn is_in_async(&self, node: NodeId) -> bool {
        let mut kinds = self.semantic.nodes().ancestor_kinds(node);
        kinds.any(|it| match it {
            AstKind::Function(it) => it.r#async,
            _ => false,
        })
    }

    /// Whether a call is `Array.from(items)`.
    fn makes_array(&self, it: &CallExpression<'a>) -> bool {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return false;
        };
        let is_from = !it.optional && !member.optional && member.property.name == "from";
        let is_array = matches!(&member.object, Expression::Identifier(it)
            if it.name == "Array" && self.declared(it).is_none());
        is_from && is_array && it.arguments.len() == 1
    }

    /// The variable that a name means at a node.
    fn finds(&self, node: NodeId, name: &str) -> Option<SymbolId> {
        let scope = self.semantic.nodes().get_node(node).scope_id();
        self.semantic.scoping().find_binding(scope, name.into())
    }

    fn is_same(&self, node: NodeId, function: &Made<'_, 'a>) -> bool {
        self.finds(node, function.name) == Some(function.symbol)
    }

    /// Whether nothing in a part of the source changes yet.
    fn is_free(&self, it: Span) -> bool {
        let mut edits = self.edits.iter();
        edits.all(|edit| edit.span.end <= it.start || edit.span.start >= it.end)
    }

    /// Names for what the call of a generator function passes. Those of parameters can say what
    /// type these are declared with.
    fn names(&mut self, made: &Made<'_, 'a>) -> Vec<String> {
        let number = self.made.number();
        let name = |at: usize| {
            let declared = made.parameters.items.get(at);
            let own = declared.and_then(|it| it.pattern.get_identifier_name());
            let own = own.map_or_else(|| at.to_string(), |it| it.to_string());
            format!("{COPY}{number}_{own}")
        };
        (0..made.call.arguments.len()).map(name).collect()
    }

    /// Gives a call that passes a generator to the copy for that.
    fn give(&mut self, call: &CallExpression<'a>) -> Option<()> {
        let taker = self.taker(call).filter(|_| self.is_free(call.span))?;
        for (index, argument) in call.arguments.iter().enumerate() {
            let Some(argument) = argument.as_expression() else {
                break;
            };
            let Some(made) = self.made(argument) else {
                continue;
            };
            let is_async = made.is_async;
            let Some(used) = self.taken(&taker, index, is_async, &mut FxHashSet::default()) else {
                continue;
            };
            if !self.is_same(used, &made) {
                continue;
            }
            let count = made.call.arguments.len();
            let copy = (taker.name.to_owned(), index, made.name.to_owned(), count);
            let name = if let Some(name) = self.made.copies.get(&copy) {
                name.clone()
            } else {
                let number = self.made.number();
                let base = taker.name.split(COPY).next().unwrap_or(taker.name);
                let name = format!("{base}{COPY}{number}");
                self.made.copies.insert(copy, name.clone());
                self.add_copy(&taker, index, &made, used, &name);
                name
            };
            self.edits.push(Edit {
                span: call.callee.span(),
                text: name,
            });
            let own = &made.call.arguments;
            let text = match (own.first(), own.last()) {
                (Some(first), Some(last)) => {
                    let span = Span::new(first.span().start, last.span().end);
                    span.source_text(self.source).to_owned()
                }
                _ => String::new(),
            };
            let span = argument.span();
            self.replace_item(call.arguments.iter().map(GetSpan::span), span, text);
            return Some(());
        }
        None
    }

    /// Puts another text in the place of one of the items of a list. That has no comma if it is
    /// empty.
    fn replace_item(&mut self, items: impl Iterator<Item = Span>, item: Span, text: String) {
        let next = items.skip_while(|it| *it != item).nth(1);
        let span = match next {
            Some(next) if text.is_empty() => Span::new(item.start, next.start),
            _ => item,
        };
        self.edits.push(Edit { span, text });
    }

    /// Adds the copy of a function, called `name`, that makes the generator itself.
    fn add_copy(
        &mut self,
        taker: &Taker<'a, 'a>,
        index: usize,
        made: &Made<'_, 'a>,
        used: NodeId,
        name: &str,
    ) {
        let names = self.names(made);
        let names = names.join(", ");
        let outer = std::mem::take(&mut self.edits);
        self.edits.push(Edit {
            span: taker.at,
            text: name.to_owned(),
        });
        self.edits.push(Edit {
            span: self.semantic.nodes().kind(used).span(),
            text: format!("{}({names})", made.name),
        });
        let parameters = &taker.parameters;
        let items = parameters.items.iter().map(|it| it.span);
        let rest = parameters.rest.iter().map(|it| it.span);
        self.replace_item(items.chain(rest), parameters.items[index].span, names);
        let edits = std::mem::replace(&mut self.edits, outer);
        let mut text = "\n".to_owned();
        let _ = write!(text, "{}", apply(self.source, taker.whole, edits));
        self.edits.push(Edit::insert(taker.whole.end, text));
    }

    /// Has the only use of a constant make the generator that it holds.
    fn give_constant(&mut self, declarator: &VariableDeclarator<'a>) -> Option<()> {
        let nodes = self.semantic.nodes();
        let AstKind::VariableDeclaration(declaration) = nodes.parent_kind(declarator.node_id())
        else {
            return None;
        };
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return None;
        };
        let init = declarator.init.as_ref()?;
        let made = self.made(init)?;
        let symbol = id.symbol_id.get()?;
        let scoping = self.semantic.scoping();
        // Exports are uses that nothing refers to.
        let around = nodes.parent_id(declaration.node_id());
        let is_plain = matches!(
            nodes.kind(around),
            AstKind::FunctionBody(_) | AstKind::BlockStatement(_) | AstKind::Program(_)
        );
        let is_only = declaration.declarations.len() == 1
            && !declaration.kind.is_using()
            && declaration.kind != VariableDeclarationKind::Var;
        if !is_plain || !is_only || scoping.symbol_is_mutated(symbol) {
            return None;
        }
        let used = self.only_use(symbol, around, made.is_async, &mut FxHashSet::default())?;
        let place = nodes.kind(used).span();
        let is_free = self.is_free(place) && self.is_free(declaration.span);
        if place.start < declaration.span.end || !is_free || !self.is_same(used, &made) {
            return None;
        }
        let mut names = self.names(&made);
        let mut values = Vec::new();
        for (name, argument) in names.iter_mut().zip(&made.call.arguments) {
            let value = argument.span().source_text(self.source);
            // What nothing assigns is the same there.
            if let Argument::Identifier(id) = argument
                && let Some((symbol, known)) = self.declared(id)
                && self.finds(used, value) == Some(symbol)
                && known.span().start < declaration.span.start
            {
                value.clone_into(name);
            } else {
                values.push(format!("{name} = {value}"));
            }
        }
        let text = if values.is_empty() {
            String::new()
        } else {
            format!("const {};", values.join(", "))
        };
        self.edits.push(Edit {
            span: declaration.span,
            text,
        });
        self.edits.push(Edit {
            span: place,
            text: format!("{}({})", made.name, names.join(", ")),
        });
        Some(())
    }
}

impl<'a> Visit<'a> for Giver<'_, 'a> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        walk::walk_call_expression(self, it);
        self.give(it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        walk::walk_variable_declarator(self, it);
        self.give_constant(it);
    }
}

/// Whether a call only has to give the parameters what it passes.
fn is_plain(parameters: &FormalParameters<'_>) -> bool {
    let mut items = parameters.items.iter();
    parameters.rest.is_none()
        && items.all(|it| {
            let is_name = matches!(it.pattern, BindingPattern::BindingIdentifier(_));
            is_name && it.initializer.as_ref().is_none_or(|it| it.is_literal())
        })
}

/// Whether a function could see how many arguments it gets.
fn uses_arguments(it: &Function<'_>) -> bool {
    struct Finder(bool);
    impl<'a> Visit<'a> for Finder {
        fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
            self.0 |= it.name == "arguments";
        }
    }
    let mut finder = Finder(false);
    if let Some(body) = &it.body {
        finder.visit_function_body(body);
    }
    finder.0
}

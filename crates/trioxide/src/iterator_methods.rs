//! Methods of iterators as loops of the program.
//!
//! ```ts
//! for (const age of users.values().filter((it) => it.active).map((it) => it.age)) total += age;
//! ```
//! becomes
//! ```ts
//! for (const item$i0 of users.values()) {
//!     if (!(item$i0.active)) continue;
//!     const item$i1 = (item$i0.age);
//!     const age = item$i1;
//!     total += age;
//! }
//! ```
//!
//! That is what happens anyway: unlike those of arrays, these methods take one element after
//! another through all functions. Compiled as they are, each would need an object that calls the
//! one before it, with elements of any type. What makes a value of the elements, such as
//! `toArray()` or `[...users.values().map(f)]`, becomes a function that is called at once.
//!
//! An iterator of a list that a program steps through itself becomes the list and an index:
//! ```ts
//! const tokens = list.values();
//! for (let it = tokens.next(); !it.done; it = tokens.next()) read(it.value);
//! ```
//! Each `tokens.next()` is then an object literal with the element at that index, which the
//! translation keeps out of the heap.
//!
//! It takes types to know that `values()` gives an iterator, so this comes after an analysis.

use std::fmt::Write as _;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, ArrayExpression, ArrayExpressionElement, ArrayPattern, BindingIdentifier,
        BindingPattern, BindingProperty, BreakStatement, CallExpression, ContinueStatement,
        Expression, ExpressionStatement, ForOfStatement, ForStatementLeft, FormalParameters,
        IdentifierReference, LabeledStatement, NewExpression, Statement, StaticMemberExpression,
        UnaryOperator, VariableDeclaration, VariableDeclarationKind, VariableDeclarator,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{AstNodes, Scoping, Semantic, SemanticBuilder};
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::{node::NodeId, scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::FxHashMap;
use trioxide_common::ModuleId;
use trioxide_project::Module;
use trioxide_translate::Changes;
use trioxide_types::TypeOracle;

use crate::text_edits::{Edit, apply, read};

/// What ends the names of variables and labels that this makes.
const MADE: &str = "$i";

/// The types of the language's own iterators.
pub(crate) const ITERATORS: [&str; 6] = [
    "ArrayIterator",
    "Generator",
    "MapIterator",
    "RegExpStringIterator",
    "SetIterator",
    "StringIterator",
];

/// The types of what has such an iterator.
pub(crate) const COLLECTIONS: [&str; 4] = ["Map", "ReadonlyMap", "ReadonlySet", "Set"];

/// An index that no list has.
const DONE: &str = "4294967295";

/// What a program has that makes such an iterator.
const SOURCES: [&str; 9] = [
    "new Map",
    "new Set",
    ".values()",
    ".keys()",
    ".entries()",
    ".matchAll(",
    " *",
    "function*",
    "Symbol.iterator",
];

/// The sources of the modules that change, by their places.
pub(crate) fn declare(oracle: &mut dyn TypeOracle, modules: &[Module]) -> Vec<(usize, String)> {
    let has = |texts: &[&str]| {
        let mut sources = modules.iter().map(|it| &*it.source);
        sources.any(|source| texts.iter().any(|it| source.contains(it)))
    };
    if !has(&SOURCES) || has(&[MADE, "Iterator.prototype"]) {
        return Vec::new();
    }
    if has_own_types(modules) {
        return Vec::new();
    }
    let mut changed = Vec::new();
    for (place, module) in modules.iter().enumerate() {
        let edits = read(module, |semantic, body| {
            let mut writer = Writer {
                oracle,
                module: module.id,
                source: &module.source,
                scoping: semantic.scoping(),
                nodes: semantic.nodes(),
                edits: Vec::new(),
                made: 0,
                entries: FxHashMap::default(),
                is_typescript: module.source_type.is_typescript(),
            };
            for statement in body {
                writer.visit_statement(statement);
            }
            writer.edits
        });
        if !edits.is_empty() {
            let end = u32::try_from(module.source.len()).unwrap_or(u32::MAX);
            changed.push((place, apply(&module.source, Span::new(0, end), edits)));
        }
    }
    if changed.is_empty() || is_patched(modules) {
        return Vec::new();
    }
    changed
}

/// Whether the program has types of its own with the names of the language's iterators.
pub(crate) fn has_own_types(modules: &[Module]) -> bool {
    modules.iter().any(|module| {
        ["class", "interface", "type"].iter().any(|kind| {
            let mut names = ITERATORS.iter();
            names.any(|name| module.source.contains(&format!("{kind} {name}")))
        })
    })
}

/// Whether the program can give iterators other methods.
fn is_patched(modules: &[Module]) -> bool {
    let changes = modules.iter().map(|module| {
        let allocator = oxc_allocator::Allocator::default();
        let parsed =
            oxc_parser::Parser::new(&allocator, &module.source, module.source_type).parse();
        let semantic: Semantic<'_> = SemanticBuilder::new()
            .with_build_nodes(true)
            .build(&parsed.program)
            .semantic;
        Changes::of(&parsed.program, semantic.scoping(), semantic.nodes())
    });
    let changes = changes.reduce(Changes::join).unwrap_or_default().settle();
    changes.arrays || changes.collections || changes.generators
}

/// A method that gives another iterator.
#[derive(Clone, Copy)]
enum Step<'s, 'a> {
    Map(&'s Expression<'a>, Option<Span>),
    Filter(&'s Expression<'a>),
    Take(Limit),
    Drop(Limit),
}

/// How many elements a method takes or leaves out.
#[derive(Clone, Copy)]
enum Limit {
    Known(u32),
    /// An expression that has no effects and always gives the same.
    At(Span),
}

/// Methods in the order in which elements get to them, and what they start from.
struct Chain<'s, 'a> {
    from: &'s Expression<'a>,
    steps: Vec<Step<'s, 'a>>,
}

/// What goes through all elements.
#[derive(Clone, Copy)]
enum End<'s, 'a> {
    /// `toArray()`
    List,
    /// The function, what it starts with, and the type of that.
    Reduce(&'s Expression<'a>, Option<Span>, Option<Span>),
    ForEach(&'s Expression<'a>),
    Some(&'s Expression<'a>),
    Every(&'s Expression<'a>),
    Find(&'s Expression<'a>),
    /// `next().value` of an iterator that nothing else has.
    First,
    /// `next()` of one.
    Next,
}

/// `[key, value]`, whose array may not be needed.
#[derive(Clone)]
struct Entry {
    parts: [String; 2],
    is_made: bool,
}

/// The text around what is done with an element.
struct Loop {
    /// What comes before the loop, up to the element.
    start: String,
    /// The variable that has the element.
    item: String,
    /// What goes on with the next element.
    next: String,
    /// The label of a loop that stops by itself.
    label: Option<String>,
    end: String,
}

struct Writer<'s, 'n> {
    oracle: &'s mut dyn TypeOracle,
    module: ModuleId,
    source: &'s str,
    scoping: &'s Scoping,
    nodes: &'s AstNodes<'n>,
    edits: Vec<Edit>,
    /// How many names there are.
    made: usize,
    /// The variables of keys and values that each entry has, and whether there is one for the entry.
    entries: FxHashMap<String, Entry>,
    is_typescript: bool,
}

impl Writer<'_, '_> {
    fn name(&mut self, of: &str) -> String {
        self.made += 1;
        format!("{of}{MADE}{}", self.made - 1)
    }

    /// The text of a part of the module, as it will be.
    fn text(&self, span: Span) -> String {
        let edits = self.edits.iter();
        let inside = edits.filter(|it| has_edit(span, it));
        apply(self.source, span, inside.cloned().collect())
    }

    /// Replaces a part of the module, for which its text as it will be was used.
    fn replace(&mut self, span: Span, text: String) {
        self.edits.retain(|it| !has_edit(span, it));
        self.edits.push(Edit { span, text });
    }

    fn is_global(&self, it: &Expression<'_>, name: &str) -> bool {
        matches!(it, Expression::Identifier(it) if it.name == name && self.symbol(it).is_none())
    }

    fn symbol(&self, it: &IdentifierReference<'_>) -> Option<SymbolId> {
        let id = it.reference_id.get()?;
        self.scoping.get_reference(id).symbol_id()
    }

    /// Whether this always gives the same value and has no effects.
    fn is_constant(&self, it: &Expression<'_>) -> bool {
        match it.get_inner_expression() {
            Expression::Identifier(it) => self
                .symbol(it)
                .is_none_or(|it| !self.scoping.symbol_is_mutated(it)),
            Expression::BinaryExpression(it) => {
                it.operator.is_arithmetic()
                    && self.is_constant(&it.left)
                    && self.is_constant(&it.right)
            }
            Expression::UnaryExpression(it) => {
                it.operator == UnaryOperator::UnaryNegation && self.is_constant(&it.argument)
            }
            it => it.is_literal(),
        }
    }

    /// Whether a function that a method gets can be named again for each element.
    fn is_function(&self, it: &Expression<'_>) -> bool {
        match it.get_inner_expression() {
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
            it @ Expression::Identifier(_) => self.is_constant(it),
            _ => false,
        }
    }

    /// Whether an expression has one of the types.
    fn has_type(&mut self, it: &Expression<'_>, names: &[&str]) -> bool {
        let span = it.without_parentheses().span();
        let Some(ty) = self.oracle.type_string_at(self.module, span) else {
            return false;
        };
        is_single(&ty, names)
    }

    /// The methods that give an iterator, if it is one of the language's own.
    fn chain<'t, 'a>(&mut self, it: &'t Expression<'a>, others: &[&str]) -> Option<Chain<'t, 'a>> {
        let mut steps = Vec::new();
        let mut from = it;
        while let Some(step) = self.step(from) {
            let Expression::CallExpression(call) = from.without_parentheses() else {
                break;
            };
            from = call.callee.as_member_expression()?.object();
            steps.push(step);
        }
        steps.reverse();
        let names: Vec<&str> = if steps.is_empty() {
            ITERATORS.iter().chain(others).copied().collect()
        } else {
            ITERATORS.to_vec()
        };
        // An optional call skips all that comes after it.
        if is_optional(from) || !self.has_type(from, &names) {
            return None;
        }
        let has_limit = steps
            .iter()
            .any(|it| matches!(it, Step::Take(it) | Step::Drop(it) if matches!(it, Limit::At(_))));
        (!has_limit || self.is_quiet(from)).then_some(Chain { from, steps })
    }

    /// Whether nothing notices if an iterator isn't made.
    fn is_quiet(&self, it: &Expression<'_>) -> bool {
        match it.without_parentheses() {
            Expression::CallExpression(it) => {
                let mut arguments = it.arguments.iter();
                let callee = match &it.callee {
                    Expression::StaticMemberExpression(it) => is_path(&it.object),
                    it => is_path(it),
                };
                callee
                    && arguments.all(|it| {
                        let it = it.as_expression();
                        it.is_some_and(|it| self.is_constant(it) || is_path(it))
                    })
            }
            it => is_path(it),
        }
    }

    fn step<'t, 'a>(&self, it: &'t Expression<'a>) -> Option<Step<'t, 'a>> {
        let Expression::CallExpression(call) = it.without_parentheses() else {
            return None;
        };
        let (name, argument) = method(call)?;
        let argument = argument?;
        let generic = call.type_arguments.as_ref();
        match name {
            "map" if self.is_function(argument) => Some(Step::Map(
                argument,
                match generic {
                    Some(it) => Some(it.params.first()?.span()),
                    None => None,
                },
            )),
            "filter" if generic.is_none() && self.is_function(argument) => {
                Some(Step::Filter(argument))
            }
            "take" => self.limit(argument).map(Step::Take),
            "drop" => self.limit(argument).map(Step::Drop),
            _ => None,
        }
    }

    fn limit(&self, it: &Expression<'_>) -> Option<Limit> {
        if let Expression::NumericLiteral(it) = it {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "compared below"
            )]
            let value = it.value as u32;
            #[expect(clippy::float_cmp, reason = "exact by design")]
            let is_same = f64::from(value) == it.value;
            return (is_same && value > 0).then_some(Limit::Known(value));
        }
        self.is_constant(it).then(|| Limit::At(it.span()))
    }

    /// What a function that a method gets gives for some values and an index. An arrow function
    /// that only has an expression becomes that, with its parameters in variables that go in `out`.
    fn call(
        &mut self,
        function: &Expression<'_>,
        values: &[&str],
        index: Option<&str>,
        out: &mut String,
    ) -> String {
        let index = index.map(|it| format!("{it}++"));
        let has_code = self.inlined_body(function, values.len() + usize::from(index.is_some()));
        for (place, value) in values.iter().enumerate() {
            if !has_code || !has_pattern_at(function, place) {
                self.make_entry(value, out);
            }
        }
        let passed: Vec<&str> = values.iter().copied().chain(index.as_deref()).collect();
        if let Some(value) = self.inlined(function, &passed, values.len(), out) {
            return value;
        }
        let text = self.text(function.span());
        let passed = passed.join(", ");
        if matches!(function, Expression::Identifier(_)) {
            format!("{text}({passed})")
        } else {
            format!("({text})({passed})")
        }
    }

    /// The first `variables` of what is passed are variables.
    fn inlined(
        &mut self,
        function: &Expression<'_>,
        passed: &[&str],
        variables: usize,
        out: &mut String,
    ) -> Option<String> {
        if !self.inlined_body(function, passed.len()) {
            return None;
        }
        let Expression::ArrowFunctionExpression(arrow) = function.get_inner_expression() else {
            return None;
        };
        let body = arrow.get_expression()?;
        let parameters = &arrow.params;
        // A function in there could be called when the variable has another value.
        let is_plain = !has_function(body);
        for (place, (parameter, value)) in parameters.items.iter().zip(passed).enumerate() {
            let entry = self.entries.get(*value).filter(|it| !it.is_made).cloned();
            if let Some(entry) = entry
                && let BindingPattern::ArrayPattern(pattern) = &parameter.pattern
            {
                for (element, part) in pattern.elements.iter().zip(&entry.parts) {
                    if let Some(element) = element.as_binding_pattern() {
                        self.declare(element, element.span(), (part, is_plain), out);
                    }
                }
                continue;
            }
            let is_variable = place < variables && parameter.type_annotation.is_none() && is_plain;
            self.declare(
                &parameter.pattern,
                parameter.span,
                (value, is_variable),
                out,
            );
        }
        Some(format!("({})", self.text(body.span())))
    }

    /// Whether the code of a function that gets `count` values can be where it is called.
    fn inlined_body(&self, function: &Expression<'_>, count: usize) -> bool {
        let Expression::ArrowFunctionExpression(arrow) = function.get_inner_expression() else {
            return false;
        };
        let parameters = &arrow.params;
        arrow.get_expression().is_some()
            && !arrow.r#async
            && parameters.rest.is_none()
            && parameters.items.len() <= count
            && parameters.items.iter().all(|it| it.initializer.is_none())
            && arrow.type_parameters.is_none()
            // It can say more than the expression does, as in `it is User`.
            && arrow.return_type.is_none()
            // What is there now has the names that the parameters had.
            && !self.edits.iter().any(|it| has_edit(arrow.span, it))
    }

    /// Makes the array of an entry if there is none yet.
    fn make_entry(&mut self, item: &str, out: &mut String) {
        let Some(entry) = self.entries.get_mut(item).filter(|it| !it.is_made) else {
            return;
        };
        entry.is_made = true;
        let [key, value] = &entry.parts;
        let ty = if self.is_typescript {
            format!(": [typeof {key}, typeof {value}]")
        } else {
            String::new()
        };
        let _ = write!(out, "const {item}{ty} = [{key}, {value}]; ");
    }

    /// Declares what a pattern names, which is in a variable that never changes if `is_variable`.
    /// `whole` is where the pattern is, with its type.
    fn declare(
        &mut self,
        pattern: &BindingPattern<'_>,
        whole: Span,
        (value, is_variable): (&str, bool),
        out: &mut String,
    ) {
        let mut names = Names::default();
        names.visit_binding_pattern(pattern);
        let mut is_mutated = false;
        if let BindingPattern::BindingIdentifier(id) = pattern
            && is_variable
            && !self.scoping.symbol_is_mutated(id.symbol_id())
        {
            self.rename(id.symbol_id(), value);
            return;
        }
        for (symbol, span, is_shorthand) in names.0 {
            is_mutated |= self.scoping.symbol_is_mutated(symbol);
            let name = self.name(self.scoping.symbol_name(symbol));
            self.rename(symbol, &name);
            let text = if is_shorthand {
                format!("{}: {name}", self.scoping.symbol_name(symbol))
            } else {
                name
            };
            self.edits.push(Edit { span, text });
        }
        let kind = if is_mutated { "let" } else { "const" };
        let _ = write!(out, "{kind} {} = {value}; ", self.text(whole));
    }

    /// Gives a variable another name where it is used.
    fn rename(&mut self, symbol: SymbolId, name: &str) {
        let references = self.scoping.get_resolved_references(symbol);
        let references: Vec<Edit> = references
            .map(|it| {
                let node = self.nodes.kind(it.node_id());
                let is_shorthand = matches!(
                    self.nodes.parent_kind(it.node_id()),
                    AstKind::ObjectProperty(it) if it.shorthand
                );
                let text = if is_shorthand {
                    format!("{}: {name}", self.scoping.symbol_name(symbol))
                } else {
                    name.to_owned()
                };
                Edit {
                    span: node.span(),
                    text,
                }
            })
            .collect();
        self.edits.extend(references);
    }

    /// A variable that counts, if a function gets what it counts after `before` other arguments.
    fn counter(
        &mut self,
        function: &Expression<'_>,
        before: usize,
        from: usize,
        out: &mut String,
    ) -> Option<String> {
        takes(function, before).then(|| {
            let name = self.name("index");
            let _ = write!(out, "let {name} = {from}; ");
            name
        })
    }

    fn loop_of(&mut self, chain: &Chain<'_, '_>) -> Loop {
        let mut before = String::new();
        let mut condition = String::new();
        let mut body = String::new();
        let mut end = String::new();
        let mut next = "continue;".to_owned();
        let has_take = chain.steps.iter().any(|it| matches!(it, Step::Take(_)));
        let label = has_take.then(|| self.name("loop"));
        let first = self.name("item");
        let mut item = first.clone();
        let has_entries = self.has_entries(chain.from);
        if has_entries {
            let parts = [self.name("key"), self.name("value")];
            let entry = Entry {
                parts,
                is_made: false,
            };
            self.entries.insert(first.clone(), entry);
        }
        for step in &chain.steps {
            match step {
                Step::Map(function, ty) => {
                    let index = self.counter(function, 1, 0, &mut before);
                    let value = self.call(function, &[&item], index.as_deref(), &mut body);
                    let ty = ty.map(|it| format!(": {}", self.text(it)));
                    item = self.name("item");
                    let _ = write!(
                        body,
                        "const {item}{} = {value}; ",
                        ty.as_deref().unwrap_or("")
                    );
                }
                Step::Filter(function) => {
                    let index = self.counter(function, 1, 0, &mut before);
                    let test = self.call(function, &[&item], index.as_deref(), &mut body);
                    let _ = write!(body, "if (!{test}) {next} ");
                }
                Step::Take(limit) => {
                    let label = label.as_deref().unwrap_or_default();
                    let left = self.name("left");
                    let step = self.name("step");
                    if let Limit::At(_) = limit {
                        if !condition.is_empty() {
                            condition += " && ";
                        }
                        let _ = write!(condition, "{left} >= 1");
                    }
                    self.start_limit(*limit, &left, &mut before);
                    // The iterator closes before it would give another element.
                    let _ = write!(body, "{step}: {{ ");
                    end = format!("}} if (--{left} < 1) break {label}; {end}");
                    next = format!("break {step};");
                }
                Step::Drop(limit) => {
                    let left = self.name("left");
                    self.start_limit(*limit, &left, &mut before);
                    let _ = write!(body, "if ({left} >= 1) {{ {left}--; {next} }} ");
                }
            }
        }
        let from = self.collection(chain.from);
        let from = self.text(from);
        let first = match self.entries.get(&first) {
            Some(entry) => format!("[{}]", entry.parts.join(", ")),
            None => first,
        };
        let condition = if condition.is_empty() {
            condition
        } else {
            format!("if ({condition}) ")
        };
        let labeled = label.as_ref().map(|it| format!("{it}: "));
        let labeled = labeled.unwrap_or_default();
        Loop {
            start: format!("{before}{condition}{labeled}for (const {first} of {from}) {{ {body}"),
            item,
            next,
            label,
            end: format!("{end}}}"),
        }
    }

    /// Whether this gives pairs that nothing else has.
    fn has_entries(&mut self, from: &Expression<'_>) -> bool {
        match from.without_parentheses() {
            Expression::CallExpression(it) => {
                matches!(method(it), Some(("entries", None)))
                    && !self.has_type(from, &["Generator"])
                    && matches!(&it.callee, Expression::StaticMemberExpression(it)
                        if self.is_built_in(&it.object))
            }
            it => self.has_type(it, &["Map", "ReadonlyMap"]),
        }
    }

    fn is_built_in(&mut self, it: &Expression<'_>) -> bool {
        let span = it.without_parentheses().span();
        let ty = self.oracle.type_string_at(self.module, span);
        ty.is_some_and(|it| is_built_in(&it))
    }

    /// What a loop goes through instead of `list.values()`, which is another object.
    fn collection(&mut self, from: &Expression<'_>) -> Span {
        if let Expression::CallExpression(it) = from.without_parentheses()
            && let Some(("values", None)) = method(it)
            && self.has_type(from, &["ArrayIterator"])
            && let Expression::StaticMemberExpression(it) = &it.callee
            && self.is_built_in(&it.object)
        {
            return it.object.span();
        }
        from.span()
    }

    fn start_limit(&self, limit: Limit, left: &str, out: &mut String) {
        let _ = match limit {
            Limit::Known(limit) => write!(out, "let {left} = {limit}; "),
            Limit::At(span) => write!(
                out,
                "let {left} = {}; if (!({left} > -1)) \
                 throw new RangeError({left} + \" must be positive\"); ",
                self.text(span)
            ),
        };
    }

    /// Statements that go through a chain, and return what the method at its end does if they are
    /// those of a function.
    fn through(&mut self, chain: &Chain<'_, '_>, end: End<'_, '_>) -> String {
        let mut before = String::new();
        let mut after = String::new();
        let (function, start) = match end {
            End::List | End::First | End::Next => (None, 0),
            End::Reduce(function, first, _) => (Some((function, 2)), usize::from(first.is_none())),
            End::ForEach(it) | End::Some(it) | End::Every(it) | End::Find(it) => (Some((it, 1)), 0),
        };
        let index = function.and_then(|(it, passed)| self.counter(it, passed, start, &mut before));
        let looped = self.loop_of(chain);
        let item = &looped.item;
        let index = index.as_deref();
        let mut out = String::new();
        if !matches!(end, End::ForEach(_) | End::Some(_) | End::Every(_)) {
            self.make_entry(item, &mut out);
        }
        let entry = std::mem::take(&mut out);
        let body = match end {
            End::List => {
                let list = self.name("list");
                let _ = write!(before, "const {list} = []; ");
                let _ = write!(after, " return {list};");
                format!("{list}.push({item});")
            }
            End::ForEach(function) => {
                let done = self.call(function, &[item], index, &mut out);
                format!("{out}{done};")
            }
            End::Some(function) => {
                after += " return false;";
                let test = self.call(function, &[item], index, &mut out);
                format!("{out}if ({test}) return true;")
            }
            End::Every(function) => {
                after += " return true;";
                let test = self.call(function, &[item], index, &mut out);
                format!("{out}if (!{test}) return false;")
            }
            End::Find(function) => {
                after += " return undefined;";
                let test = self.call(function, &[item], index, &mut out);
                format!("{out}if ({test}) return {item};")
            }
            End::First => {
                after += " return undefined;";
                format!("return {item};")
            }
            End::Next => {
                after += " return { value: undefined, done: true };";
                format!("return {{ value: {item}, done: false }};")
            }
            End::Reduce(function, first, ty) => {
                let result = self.name("result");
                let _ = write!(after, " return {result};");
                let value = self.call(function, &[&result, item], index, &mut out);
                let ty = ty.map(|it| format!(": {}", self.text(it)));
                let ty = ty.unwrap_or_default();
                if let Some(first) = first {
                    let _ = write!(before, "let {result}{ty} = {}; ", self.text(first));
                    format!("{out}{result} = {value};")
                } else {
                    let has = self.name("has");
                    let _ = write!(before, "let {has} = false; let {result}{ty}; ");
                    after = format!(
                        " if (!{has}) throw new TypeError(\
                         \"Reduce of a done iterator with no initial value\");{after}"
                    );
                    format!(
                        "if ({has}) {{ {out}{result} = {value}; }} else {{ {has} = true; {result} = {item}; }}"
                    )
                }
            }
        };
        format!(
            "{before}{}{entry}{body} {}{after}",
            looped.start, looped.end
        )
    }

    /// The method that ends a chain.
    fn end<'t, 'a>(
        &mut self,
        call: &'t CallExpression<'a>,
    ) -> Option<(Chain<'t, 'a>, End<'t, 'a>)> {
        let object =
            |call: &'t CallExpression<'a>| Some(call.callee.as_member_expression()?.object());
        if let Expression::StaticMemberExpression(it) = &call.callee
            && it.property.name == "reduce"
            && !it.optional
            && !call.optional
        {
            let mut arguments = call.arguments.iter().map(Argument::as_expression);
            let function = arguments.next()??;
            let first = match arguments.next() {
                Some(it) => Some(it?),
                None => None,
            };
            if arguments.next().is_some()
                || !self.is_function(function)
                || !first.is_none_or(|it| self.is_constant(it) || is_new(it))
            {
                return None;
            }
            let ty = match &call.type_arguments {
                Some(it) => Some(it.params.first()?.span()),
                None => first_type(function),
            };
            let end = End::Reduce(function, first.map(oxc_span::GetSpan::span), ty);
            return Some((self.chain(object(call)?, &[])?, end));
        }
        let (name, argument) = method(call)?;
        let end = match (name, argument) {
            ("toArray", None) => End::List,
            ("forEach", Some(it)) => End::ForEach(it),
            ("some", Some(it)) => End::Some(it),
            ("every", Some(it)) => End::Every(it),
            ("find", Some(it)) if call.type_arguments.is_none() => End::Find(it),
            _ => return None,
        };
        if argument.is_some_and(|it| !self.is_function(it)) {
            return None;
        }
        Some((self.chain(object(call)?, &[])?, end))
    }

    /// Writes `map.keys().next()`, or that with `.value` if `whole` has it.
    fn first(&mut self, whole: Span, call: &CallExpression<'_>, end: End<'_, '_>) -> Option<()> {
        let Some(("next", None)) = method(call) else {
            return None;
        };
        let from = call.callee.as_member_expression()?.object();
        // A generator would go on after its `yield` to return.
        if !matches!(from.without_parentheses(), Expression::CallExpression(_))
            || self.edits.iter().any(|it| it.span == whole)
            || self.starts_with_generator(from)
        {
            return None;
        }
        let chain = self.chain(from, &[])?;
        let text = self.called(whole, &chain, end)?;
        self.replace(whole, text);
        Some(())
    }

    fn starts_with_generator(&mut self, it: &Expression<'_>) -> bool {
        let mut from = it;
        while self.step(from).is_some() {
            let Expression::CallExpression(call) = from.without_parentheses() else {
                break;
            };
            let Some(member) = call.callee.as_member_expression() else {
                break;
            };
            from = member.object();
        }
        self.has_type(from, &["Generator"])
    }

    /// Makes a list and an index of a variable with an iterator of the list, if the program only
    /// calls its `next()`.
    fn stepped(&mut self, it: &VariableDeclarator<'_>) -> Option<Edit> {
        let BindingPattern::BindingIdentifier(id) = &it.id else {
            return None;
        };
        let init = it.init.as_ref()?;
        let Expression::CallExpression(call) = init.without_parentheses() else {
            return None;
        };
        let list = match &call.callee {
            Expression::StaticMemberExpression(_)
                if matches!(method(call), Some(("values", None))) =>
            {
                call.callee.as_member_expression()?.object()
            }
            Expression::ComputedMemberExpression(member)
                if !call.optional
                    && !member.optional
                    && call.arguments.is_empty()
                    && matches!(&member.expression, Expression::StaticMemberExpression(it)
                        if it.property.name == "iterator" && self.is_global(&it.object, "Symbol")) =>
            {
                &member.object
            }
            _ => return None,
        };
        let symbol = id.symbol_id();
        if is_optional(list) || self.scoping.symbol_is_mutated(symbol) || !self.is_list(list) {
            return None;
        }
        let nodes = self.nodes;
        let mut steps = Vec::new();
        for reference in self.scoping.get_resolved_references(symbol) {
            let member = nodes.parent_id(reference.node_id());
            let whole = nodes.parent_id(member);
            let AstKind::CallExpression(call) = nodes.kind(whole) else {
                return None;
            };
            let object = nodes.kind(reference.node_id()).span();
            let Some(("next", None)) = method(call) else {
                return None;
            };
            if call.callee.as_member_expression()?.object().span() != object {
                return None;
            }
            let value = nodes.parent_id(whole);
            let step = match nodes.kind(value) {
                AstKind::StaticMemberExpression(it)
                    if it.property.name == "value" && !it.optional && is_read(nodes, value) =>
                {
                    (it.span, true)
                }
                _ => (call.span, false),
            };
            let before = Span::new(0, step.0.start).source_text(self.source);
            if is_continued(before)
                || self
                    .edits
                    .iter()
                    .any(|it| it.span.contains_inclusive(step.0))
            {
                return None;
            }
            steps.push(step);
        }
        let list = self.text(list.span());
        let [held, at] = [self.name("list"), self.name("at")];
        for (span, is_value) in steps {
            let [found, none] = if is_value {
                [format!("{held}[{at}++]"), "undefined".to_owned()]
            } else {
                [
                    format!("{{ value: {held}[{at}++], done: false }}"),
                    "{ value: undefined, done: true }".to_owned(),
                ]
            };
            // It stays done if the list grows.
            let text = format!("({at} < {held}.length ? {found} : ({at} = {DONE}, {none}))");
            self.edits.push(Edit { span, text });
        }
        Some(Edit {
            span: it.span,
            text: format!("{held} = {list}, {at} = 0"),
        })
    }

    fn is_list(&mut self, it: &Expression<'_>) -> bool {
        let span = it.without_parentheses().span();
        let ty = self.oracle.type_string_at(self.module, span);
        ty.is_some_and(|it| {
            it.ends_with("[]") && !it.contains('|') || is_single(&it, &["Array", "ReadonlyArray"])
        })
    }

    /// An expression with a list of what `it` gives, unless that is only what it starts from.
    fn listed(&mut self, it: &Expression<'_>) -> Option<String> {
        let chain = self.chain(it, &[])?;
        if chain.steps.is_empty() {
            return None;
        }
        self.called(it.span(), &chain, End::List)
    }

    /// An expression with a list of what a pattern takes from an iterator.
    fn first_ones(&mut self, pattern: &ArrayPattern<'_>, from: &Expression<'_>) -> Option<String> {
        let mut chain = self.chain(from, &COLLECTIONS)?;
        if pattern.rest.is_none() {
            let count = u32::try_from(pattern.elements.len()).ok()?;
            if count == 0 {
                return None;
            }
            chain.steps.push(Step::Take(Limit::Known(count)));
        }
        self.called(from.span(), &chain, End::List)
    }

    /// An expression that goes through a chain.
    fn called(&mut self, whole: Span, chain: &Chain<'_, '_>, end: End<'_, '_>) -> Option<String> {
        let before = Span::new(0, whole.start).source_text(self.source);
        if is_continued(before) || is_bound(chain.from) {
            return None;
        }
        Some(format!("(() => {{ {} }})()", self.through(chain, end)))
    }

    /// Writes `for (const x of chain)`. Returns whether it did.
    fn for_of(&mut self, it: &ForOfStatement<'_>, is_labeled: bool) -> Option<()> {
        if it.r#await {
            return None;
        }
        let kind = match &it.left {
            ForStatementLeft::VariableDeclaration(it) => {
                if it.kind.is_using() {
                    return None;
                }
                Some(it.kind)
            }
            ForStatementLeft::AssignmentTargetIdentifier(_) => None,
            _ => return None,
        };
        let chain = self.chain(&it.right, &[])?;
        // What a label names has to stay a loop.
        let has_variables = chain.steps.iter().any(|it| match it {
            Step::Map(function, _) | Step::Filter(function) => takes(function, 1),
            Step::Take(_) | Step::Drop(_) => true,
        });
        if chain.steps.is_empty() || has_variables && is_labeled {
            return None;
        }
        let looped = self.loop_of(&chain);
        let left = match &it.left {
            ForStatementLeft::VariableDeclaration(it) => self.text(it.declarations.first()?.span()),
            it => self.text(it.span()),
        };
        let kind = kind.map_or("", VariableDeclarationKind::as_str);
        if looped.label.is_some() {
            let mut jumps = Jumps::default();
            jumps.visit_statement(&it.body);
            for span in jumps.found {
                self.edits.push(Edit {
                    span,
                    text: looped.next.clone(),
                });
            }
        }
        let (open, close) = if has_variables {
            ("{ ", " }")
        } else {
            ("", "")
        };
        let head = Span::new(it.span.start, it.body.span().start);
        let mut text = format!("{open}{}", looped.start);
        let entry = self.entries.get(&looped.item).filter(|it| !it.is_made);
        if let ForStatementLeft::VariableDeclaration(declaration) = &it.left
            && let Some(declarator) = declaration.declarations.first()
            && let BindingPattern::ArrayPattern(pattern) = &declarator.id
            && is_pair(pattern)
            && let Some(entry) = entry
        {
            for (element, part) in pattern.elements.iter().zip(&entry.parts) {
                if let Some(element) = element.as_binding_pattern() {
                    let _ = write!(text, "{kind} {} = {part}; ", self.text(element.span()));
                }
            }
        } else {
            self.make_entry(&looped.item, &mut text);
            let _ = write!(text, "{kind} {left} = {}; ", looped.item);
        }
        self.replace(head, text);
        let end = format!(" {}{close}", looped.end);
        // After what other loops add there.
        self.edits.push(Edit::insert(it.span.end, end));
        Some(())
    }
}

impl<'a> Visit<'a> for Writer<'_, '_> {
    fn visit_labeled_statement(&mut self, it: &LabeledStatement<'a>) {
        if let Statement::ForOfStatement(inner) = &it.body {
            walk::walk_for_of_statement(self, inner);
            let _ = self.for_of(inner, true);
            return;
        }
        walk::walk_labeled_statement(self, it);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        walk::walk_for_of_statement(self, it);
        let _ = self.for_of(it, false);
    }

    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        if let Expression::CallExpression(call) = &it.expression {
            walk::walk_call_expression(self, call);
            if let Some((chain, end @ End::ForEach(_))) = self.end(call) {
                let text = self.through(&chain, end);
                self.replace(it.span, format!("{{ {text} }}"));
                return;
            }
            self.write_call(call);
            return;
        }
        walk::walk_expression_statement(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        walk::walk_call_expression(self, it);
        self.write_call(it);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        walk::walk_new_expression(self, it);
        if let [Argument::SpreadElement(_)] | [] = it.arguments.as_slice() {
            return;
        }
        let is_collection = self.is_global(&it.callee, "Map") || self.is_global(&it.callee, "Set");
        if is_collection
            && let Some(from) = it.arguments.first().and_then(Argument::as_expression)
            && let Some(text) = self.listed(from)
        {
            self.replace(from.span(), text);
        }
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        walk::walk_variable_declaration(self, it);
        let is_other = match self.nodes.parent_kind(it.node_id()) {
            AstKind::ExportNamedDeclaration(_)
            | AstKind::ForOfStatement(_)
            | AstKind::ForInStatement(_) => true,
            // Functions made in different iterations would each count on their own.
            AstKind::ForStatement(it) => {
                let mut functions = Functions(false);
                functions.visit_for_statement(it);
                functions.0
            }
            _ => false,
        };
        if is_other || it.declare || !it.kind.is_lexical() || it.kind.is_using() {
            return;
        }
        let mut has_steps = false;
        for declarator in &it.declarations {
            if let Some(edit) = self.stepped(declarator) {
                self.replace(edit.span, edit.text);
                has_steps = true;
            }
        }
        if has_steps && it.kind.is_const() {
            self.edits.push(Edit {
                span: Span::sized(it.span.start, 5),
                text: "let".to_owned(),
            });
        }
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        walk::walk_static_member_expression(self, it);
        if it.property.name == "value"
            && !it.optional
            && is_read(self.nodes, it.node_id())
            && let Expression::CallExpression(call) = &it.object
        {
            let _ = self.first(it.span, call, End::First);
        }
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        walk::walk_variable_declarator(self, it);
        if let BindingPattern::ArrayPattern(pattern) = &it.id
            && let Some(from) = &it.init
            && let Some(text) = self.first_ones(pattern, from)
        {
            self.replace(from.span(), text);
        }
    }

    fn visit_array_expression(&mut self, it: &ArrayExpression<'a>) {
        walk::walk_array_expression(self, it);
        for element in &it.elements {
            if let ArrayExpressionElement::SpreadElement(spread) = element
                && let Some(text) = self.listed(&spread.argument)
            {
                let is_all = it.elements.len() == 1;
                let span = if is_all {
                    it.span
                } else {
                    spread.argument.span()
                };
                self.replace(span, text);
            }
        }
    }
}

impl Writer<'_, '_> {
    fn write_call(&mut self, it: &CallExpression<'_>) {
        if it.optional {
            return;
        }
        let parent = self.nodes.parent_id(it.node_id());
        let is_part = matches!(self.nodes.kind(parent), AstKind::StaticMemberExpression(it)
            if it.property.name == "value" && !it.optional && is_read(self.nodes, parent));
        if !is_part && self.first(it.span, it, End::Next).is_some() {
            return;
        }
        if let Some((chain, end)) = self.end(it) {
            if let Some(text) = self.called(it.span, &chain, end) {
                self.replace(it.span, text);
            }
            return;
        }
        for argument in &it.arguments {
            if let Argument::SpreadElement(spread) = argument
                && let Some(text) = self.listed(&spread.argument)
            {
                self.replace(spread.argument.span(), text);
            }
        }
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return;
        };
        let name = member.property.name.as_str();
        let mut arguments = it.arguments.iter().map(Argument::as_expression);
        let Some(Some(from)) = arguments.next() else {
            return;
        };
        let function = arguments.next();
        if member.optional || arguments.next().is_some() {
            return;
        }
        if name == "fromEntries" && function.is_none() && self.is_global(&member.object, "Object") {
            if let Some(text) = self.listed(from) {
                self.replace(from.span(), text);
            }
        } else if name == "from" && self.is_global(&member.object, "Array") {
            let text = match function {
                None => self.listed(from),
                Some(Some(function)) if self.is_function(function) => {
                    self.chain(from, &COLLECTIONS).and_then(|mut chain| {
                        chain.steps.push(Step::Map(function, None));
                        self.called(it.span, &chain, End::List)
                    })
                }
                Some(_) => None,
            };
            if let Some(text) = text {
                self.replace(it.span, text);
            }
        }
    }
}

/// Whether an edit is of a part of the module. What is added at its start ends what is before it.
fn has_edit(span: Span, edit: &Edit) -> bool {
    span.contains_inclusive(edit.span) && (!edit.span.is_empty() || edit.span.start > span.start)
}

/// Whether a text that starts with a parenthesis could go on with the statement before it.
fn is_continued(before: &str) -> bool {
    let trimmed = before.trim_end();
    let Some((_, line)) = trimmed.rsplit_once('\n').or(Some(("", trimmed))) else {
        return false;
    };
    before[trimmed.len()..].contains('\n')
        && (line.contains("//")
            || !trimmed.ends_with([';', '{', '=', '(', ',', '[', ':', '?', '&', '|', '>']))
}

/// The name of the method that a call names, and its only argument.
fn method<'t, 'a>(call: &'t CallExpression<'a>) -> Option<(&'t str, Option<&'t Expression<'a>>)> {
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return None;
    };
    if call.optional || member.optional {
        return None;
    }
    let argument = match call.arguments.as_slice() {
        [] => None,
        [it] => Some(it.as_expression()?),
        _ => return None,
    };
    Some((member.property.name.as_str(), argument))
}

/// Whether the program only reads the property that a node names, and doesn't call it.
fn is_read(nodes: &AstNodes<'_>, property: NodeId) -> bool {
    let span = nodes.kind(property).span();
    match nodes.parent_kind(property) {
        AstKind::AssignmentExpression(it) => it.left.span() != span,
        AstKind::CallExpression(it) => it.callee.span() != span,
        AstKind::UnaryExpression(it) => it.operator != UnaryOperator::Delete,
        AstKind::UpdateExpression(_)
        | AstKind::TaggedTemplateExpression(_)
        | AstKind::ArrayAssignmentTarget(_)
        | AstKind::AssignmentTargetWithDefault(_)
        | AstKind::AssignmentTargetPropertyProperty(_)
        | AstKind::AssignmentTargetRest(_)
        | AstKind::ForOfStatement(_)
        | AstKind::ForInStatement(_) => false,
        _ => true,
    }
}

/// Whether a type is one of those with these names and arguments, as in `Generator<A, B>`, and not
/// a union.
pub(crate) fn is_single(ty: &str, names: &[&str]) -> bool {
    if !ty
        .split_once('<')
        .is_some_and(|(name, _)| names.contains(&name))
    {
        return false;
    }
    let mut depth = 0_i32;
    let mut last = ' ';
    for (at, it) in ty.char_indices() {
        match it {
            '<' => depth += 1,
            '>' if last != '=' => {
                depth -= 1;
                if depth == 0 {
                    return at + 1 == ty.len();
                }
            }
            _ => {}
        }
        last = it;
    }
    false
}

/// Whether a type is one of the language's own collections or iterators.
pub(crate) fn is_built_in(ty: &str) -> bool {
    ty == "string"
        || ty.ends_with("[]") && !ty.contains('|')
        || is_single(ty, &COLLECTIONS)
        || is_single(ty, &ITERATORS)
        || is_single(ty, &["Array", "ReadonlyArray"])
}

/// Whether a pattern only takes the first two elements, each as it is.
fn is_pair(pattern: &ArrayPattern<'_>) -> bool {
    pattern.rest.is_none()
        && pattern.elements.len() <= 2
        && pattern
            .elements
            .iter()
            .filter_map(oxc_ast::ast::ArrayPatternElement::as_binding_pattern)
            .all(|it| !matches!(it, BindingPattern::AssignmentPattern(_)))
}

/// Whether the parameter at `place` of a function is such a pattern.
fn has_pattern_at(function: &Expression<'_>, place: usize) -> bool {
    parameters(function)
        .and_then(|it| it.items.get(place))
        .is_none_or(|it| matches!(&it.pattern, BindingPattern::ArrayPattern(it) if is_pair(it)))
}

/// Whether something in the calls and properties that end in `it` is optional.
fn is_optional(it: &Expression<'_>) -> bool {
    match it {
        Expression::CallExpression(it) => it.optional || is_optional(&it.callee),
        Expression::TSNonNullExpression(it) => is_optional(&it.expression),
        it => it
            .as_member_expression()
            .is_some_and(|it| it.optional() || is_optional(it.object())),
    }
}

/// Whether this is a variable or a property with a fixed name of one.
fn is_path(it: &Expression<'_>) -> bool {
    match it {
        Expression::Identifier(_) | Expression::ThisExpression(_) => true,
        Expression::StaticMemberExpression(it) => !it.optional && is_path(&it.object),
        _ => false,
    }
}

/// Whether this makes something empty, which can come before or after anything else.
fn is_new(it: &Expression<'_>) -> bool {
    match it.get_inner_expression() {
        Expression::ArrayExpression(it) => it.elements.is_empty(),
        Expression::ObjectExpression(it) => it.properties.is_empty(),
        Expression::NewExpression(it) => {
            matches!(&it.callee, Expression::Identifier(it) if matches!(it.name.as_str(), "Map" | "Set"))
                && it.arguments.is_empty()
        }
        _ => false,
    }
}

/// The parameters of a function that is written there.
fn parameters<'t, 'a>(it: &'t Expression<'a>) -> Option<&'t FormalParameters<'a>> {
    match it.get_inner_expression() {
        Expression::ArrowFunctionExpression(it) => Some(&it.params),
        Expression::FunctionExpression(it) => Some(&it.params),
        _ => None,
    }
}

/// Whether a function can read an argument after `before` others.
fn takes(function: &Expression<'_>, before: usize) -> bool {
    parameters(function).is_none_or(|it| {
        // `arguments` has all.
        it.items.len() > before
            || it.rest.is_some()
            || !matches!(
                function.get_inner_expression(),
                Expression::ArrowFunctionExpression(_)
            )
    })
}

/// The type that a function declares for its first parameter.
fn first_type(function: &Expression<'_>) -> Option<Span> {
    let first = parameters(function)?.items.first()?;
    Some(first.type_annotation.as_ref()?.type_annotation.span())
}

/// Whether an expression has an `await`, a `yield` or a `super` of the function that it is in, so
/// that it has to stay there.
fn is_bound(it: &Expression<'_>) -> bool {
    struct Bound(bool);
    impl<'a> Visit<'a> for Bound {
        fn visit_await_expression(&mut self, _: &oxc_ast::ast::AwaitExpression<'a>) {
            self.0 = true;
        }
        fn visit_yield_expression(&mut self, _: &oxc_ast::ast::YieldExpression<'a>) {
            self.0 = true;
        }
        fn visit_super(&mut self, _: &oxc_ast::ast::Super) {
            self.0 = true;
        }
        fn visit_function(&mut self, _: &oxc_ast::ast::Function<'a>, _: ScopeFlags) {}
        fn visit_arrow_function_expression(
            &mut self,
            _: &oxc_ast::ast::ArrowFunctionExpression<'a>,
        ) {
        }
    }
    let mut bound = Bound(false);
    bound.visit_expression(it);
    bound.0
}

/// Whether there is a function in an expression.
fn has_function(it: &Expression<'_>) -> bool {
    let mut functions = Functions(false);
    functions.visit_expression(it);
    functions.0
}

/// Finds functions.
struct Functions(bool);

impl<'a> Visit<'a> for Functions {
    fn visit_function(&mut self, _: &oxc_ast::ast::Function<'a>, _: ScopeFlags) {
        self.0 = true;
    }

    fn visit_arrow_function_expression(&mut self, _: &oxc_ast::ast::ArrowFunctionExpression<'a>) {
        self.0 = true;
    }
}

/// The variables that a pattern declares, where, and whether that is also the name of the property
/// that each gets.
#[derive(Default)]
struct Names(Vec<(SymbolId, Span, bool)>);

impl<'a> Visit<'a> for Names {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.0.push((it.symbol_id(), it.span, false));
    }

    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        let place = self.0.len();
        self.visit_binding_pattern(&it.value);
        if it.shorthand
            && let Some(first) = self.0.get_mut(place)
        {
            first.2 = true;
        }
    }
}

/// Finds each `continue` of the loop that has a statement as its body.
#[derive(Default)]
struct Jumps {
    found: Vec<Span>,
    /// How many loops are around it.
    depth: usize,
}

impl Jumps {
    fn inside(&mut self, walk: impl FnOnce(&mut Self)) {
        self.depth += 1;
        walk(self);
        self.depth -= 1;
    }
}

impl<'a> Visit<'a> for Jumps {
    fn visit_continue_statement(&mut self, it: &ContinueStatement<'a>) {
        if self.depth == 0 && it.label.is_none() {
            self.found.push(it.span);
        }
    }

    fn visit_break_statement(&mut self, _: &BreakStatement<'a>) {}

    fn visit_for_statement(&mut self, it: &oxc_ast::ast::ForStatement<'a>) {
        self.inside(|this| walk::walk_for_statement(this, it));
    }

    fn visit_for_in_statement(&mut self, it: &oxc_ast::ast::ForInStatement<'a>) {
        self.inside(|this| walk::walk_for_in_statement(this, it));
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.inside(|this| walk::walk_for_of_statement(this, it));
    }

    fn visit_while_statement(&mut self, it: &oxc_ast::ast::WhileStatement<'a>) {
        self.inside(|this| walk::walk_while_statement(this, it));
    }

    fn visit_do_while_statement(&mut self, it: &oxc_ast::ast::DoWhileStatement<'a>) {
        self.inside(|this| walk::walk_do_while_statement(this, it));
    }

    fn visit_function(&mut self, _: &oxc_ast::ast::Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &oxc_ast::ast::ArrowFunctionExpression<'a>) {}
}

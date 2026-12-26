//! Types for variables that are declared to be Numbers, Strings or Booleans.
//!
//! The JS passes print plain JavaScript, so what a program declares is written into the names of
//! its variables before them, which the passes keep: `amount: number` becomes `amount$trioxide_n`.
//! `trioxide_translate::declared` reads these names.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AssignmentExpression, AssignmentTarget, AssignmentTargetPropertyIdentifier, BinaryExpression,
    BindingIdentifier, BindingProperty, CallExpression, Expression, ForOfStatement,
    ForStatementLeft, FormalParameter, IdentifierReference, LogicalExpression, ObjectProperty,
    Program, TSNamespaceDeclaration, TSTypePredicateName, UnaryExpression, VariableDeclarator,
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
use trioxide_translate::{letter_of, typed_name};
use trioxide_types::{Type, TypeOracle};

use crate::originals::Originals;

/// The source of a module with the types of its variables in their names, if it has any.
pub(crate) fn describe_variables(
    oracle: &mut dyn TypeOracle,
    module: ModuleId,
    source: &str,
    source_type: SourceType,
) -> Option<String> {
    if !source_type.is_typescript() {
        return None;
    }
    describe(source, source_type, &mut |span| {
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
    describe(source, source_type, &mut |span| {
        originals.symbol_type_at(module, span)
    })
}

fn describe(
    source: &str,
    source_type: SourceType,
    type_at: &mut dyn FnMut(Span) -> Option<Type>,
) -> Option<String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    let semantic = SemanticBuilder::new().build(&parsed.program).semantic;
    let scoping = semantic.scoping();
    let mut finder = Finder::of(&parsed.program, scoping);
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
        if is_known
            && let Some(ty) = type_at(scoping.symbol_span(symbol))
            && let Some(letter) = letter(&ty)
            && (letter == 'b' || !finder.tested.contains(&symbol))
        {
            names.insert(symbol, typed_name(name, letter));
        }
    }
    finder.places.sort_unstable_by_key(|(start, _)| *start);
    let mut out = String::new();
    let mut done = 0;
    for (start, symbol) in finder.places {
        let Some(typed) = names.get(&symbol) else {
            continue;
        };
        let name = scoping.symbol_name(symbol);
        out.push_str(&source[done..start as usize]);
        done = start as usize + name.len();
        // One with escapes.
        if source.get(start as usize..done) != Some(name) {
            return None;
        }
        if finder.shorthands.contains(&start) {
            out.push_str(name);
            out.push_str(": ");
        }
        out.push_str(typed);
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
            flags.intersects(SymbolFlags::Variable) && !finder.doubted.contains(&it)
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

/// Finds where variables are named.
struct Finder<'s> {
    scoping: &'s Scoping,
    /// The start of each name.
    places: Vec<(u32, SymbolId)>,
    /// Those that name a property too.
    shorthands: FxHashSet<u32>,
    /// The variables that the program checks the type of itself.
    doubted: FxHashSet<SymbolId>,
    /// Those that the program tests for a falsy value, which is how many look for `null` too.
    tested: FxHashSet<SymbolId>,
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
            tested: FxHashSet::default(),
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

impl<'a> Visit<'a> for Finder<'_> {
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
                self.doubt(&it.left);
            }
            if matches!(it.left, Expression::NullLiteral(_)) {
                self.doubt(&it.right);
            }
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        if it.operator == LogicalOperator::Coalesce {
            self.doubt(&it.left);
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

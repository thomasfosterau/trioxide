//! Passes on what a test left of a union as a new object.
//!
//! ```ts
//! function makeItem(text: string): Result<Item, string> {
//!     const count: Result<number, string> = parseCount(text);
//!     if (!count.ok) return count;
//! ```
//!
//! That makes the objects of both types one struct, whose `value` is a number or an item, so that
//! items have to be objects. What `makeItem` returns there only has an `error`, though. So this
//! returns `{ ok: false, error: count.error }`, as Rust code has to do too, and each type is a
//! struct of its own.
//!
//! It is only done where a field that is left out has values of several types, and with objects
//! that nothing changes, compares, or uses as keys. Nothing can tell the new object apart then.

use oxc_allocator::{Allocator, ArenaVec, CloneIn as _, GetAllocator as _};
use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionBody, ArrowFunctionExpression, AssignmentExpression, BinaryExpression,
        CallExpression, ConditionalExpression, Expression, Function, IdentifierName,
        IdentifierReference, IfStatement, LogicalExpression, ObjectPropertyKind, PropertyKey,
        ReturnStatement, Statement, SwitchStatement, VariableDeclarator, YieldExpression,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::SPAN;
use oxc_str::Ident;
use oxc_syntax::{
    identifier::is_identifier_name,
    operator::{BinaryOperator, LogicalOperator, UnaryOperator},
    reference::ReferenceId,
    scope::ScopeFlags,
    symbol::SymbolId,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    analysis::{Analysis, Type},
    copies::{Analyse, Changed, Parse, install, structs},
    module::{Graph, Module, Syntaxes},
    structs::{Form, Shape, Struct, StructId, property_name},
};

/// What [`set_apart`] did.
pub struct Apart<'a> {
    /// The modules that it changed, and what they were.
    pub places: Vec<usize>,
    originals: Vec<(usize, Syntaxes<'a>)>,
    pub analyses: Vec<Analysis>,
}

impl<'a> Apart<'a> {
    /// Gives the modules what they were.
    pub fn undo(self, graph: &mut Graph<'a>) {
        for (place, original) in self.originals {
            graph.0[place].replace(original);
        }
        graph.resolve_required();
    }
}

/// Changes `graph` so that such objects are new ones, unless classes would stop being structs.
pub fn set_apart<'a>(
    allocator: &'a Allocator,
    graph: &mut Graph<'a>,
    analyses: &[Analysis],
    analyse: &Analyse<'_>,
    parse: &Parse<'_, 'a>,
) -> Option<Apart<'a>> {
    let all = &analyses.first()?.structs.all;
    let mut can_split: FxHashSet<StructId> = (0..all.len())
        .filter(|index| {
            can_be_new(&all[*index]) && all[*index].fields.iter().any(|it| is_mixed(all, it.ty))
        })
        .map(|index| all[index].id(index))
        .collect();
    if can_split.is_empty() {
        return None;
    }
    for structure in all.iter() {
        if matches!(structure.form, Form::Map | Form::Set)
            && let Some(key) = structure.fields.first().and_then(|it| it.ty.structure())
        {
            can_split.remove(&key);
        }
    }
    for (module, analysis) in graph.0.iter().zip(analyses) {
        let mut identities = Identities {
            module,
            analysis,
            can_split: &mut can_split,
        };
        identities.visit_program(module.program);
    }
    let mut changed = Vec::new();
    for (place, (module, analysis)) in graph.0.iter().zip(analyses).enumerate() {
        if module.is_library || can_split.is_empty() {
            continue;
        }
        let mut finder = Finder {
            graph,
            module,
            analysis,
            can_split: &can_split,
            known: Vec::new(),
            found: FxHashMap::default(),
        };
        finder.visit_program(module.program);
        let found = finder.found;
        if found.is_empty() {
            continue;
        }
        let program = allocator.alloc(module.program.clone_in_with_semantic_ids(allocator));
        let ast = AstBuilder::from_program(allocator, program);
        Rebuilder { ast, found }.visit_program(program);
        changed.push(Changed {
            place,
            program,
            requests: Vec::new(),
            exports: Vec::new(),
        });
    }
    if changed.is_empty() {
        return None;
    }
    let places: Vec<usize> = changed.iter().map(|it| it.place).collect();
    let originals = install(graph, changed, parse)?;
    let apart = Apart {
        analyses: analyse(graph, &places),
        places,
        originals,
    };
    if structs(graph, analyses).is_subset(&structs(graph, &apart.analyses)) {
        return Some(apart);
    }
    apart.undo(graph);
    None
}

/// Whether nothing can tell an object with the same properties from one of these, unless it
/// compares them.
fn can_be_new(it: &Struct) -> bool {
    it.form == Form::Object
        && it.shapes.len() > 1
        && it.fields.iter().all(|it| it.is_lasting)
        && it.late.is_none()
        && it.boxing.is_none()
        && !it.is_opened
        && !it.is_adopting
        && !it.is_foreign
}

/// Whether values of a type are of several, which may be apart otherwise.
fn is_mixed(all: &[Struct], ty: Type) -> bool {
    match ty {
        Type::Any | Type::Mixed(_) => true,
        // Classes that extend nothing in common.
        Type::Instance(it) => {
            let classes = all[it.of.0].classes.iter();
            classes.filter(|it| it.parent.is_none()).count() > 1
        }
        _ => false,
    }
}

/// Finds the structs whose instances the program compares.
struct Identities<'s, 'a> {
    module: &'s Module<'a>,
    analysis: &'s Analysis,
    can_split: &'s mut FxHashSet<StructId>,
}

impl Identities<'_, '_> {
    fn compare(&mut self, it: &Expression<'_>) {
        let ty = self.analysis.type_of(&self.module.scoping, it);
        if let Some(id) = ty.structure() {
            self.can_split.remove(&id);
        }
    }
}

/// Whether an expression is `null` or `undefined`.
fn is_nullish(it: &Expression<'_>) -> bool {
    match it.get_inner_expression() {
        Expression::NullLiteral(_) => true,
        Expression::Identifier(id) => id.name == "undefined",
        Expression::UnaryExpression(it) => it.operator == UnaryOperator::Void,
        _ => false,
    }
}

impl<'a> Visit<'a> for Identities<'_, 'a> {
    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        if it.operator.is_equality() && !is_nullish(&it.left) && !is_nullish(&it.right) {
            self.compare(&it.left);
            self.compare(&it.right);
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
        self.compare(&it.discriminant);
        walk::walk_switch_statement(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(member) = &it.callee {
            let of_object =
                matches!(&member.object, Expression::Identifier(id) if id.name == "Object");
            let compares = matches!(
                member.property.name.as_str(),
                "includes" | "indexOf" | "lastIndexOf"
            );
            if compares || of_object {
                for argument in it.arguments.iter().filter_map(|it| it.as_expression()) {
                    self.compare(argument);
                }
            }
        }
        walk::walk_call_expression(self, it);
    }
}

/// A property that is always the same in the objects of a literal.
#[derive(Debug, Clone, PartialEq)]
enum Constant {
    Boolean(bool),
    Number(f64),
    Text(String),
}

impl Constant {
    fn of(it: &Expression<'_>) -> Option<Self> {
        Some(match it.get_inner_expression() {
            Expression::BooleanLiteral(it) => Self::Boolean(it.value),
            Expression::NumericLiteral(it) => Self::Number(it.value),
            Expression::StringLiteral(it) => Self::Text(it.value.as_str()?.to_owned()),
            // `!0` and `!1`.
            Expression::UnaryExpression(it) if it.operator == UnaryOperator::LogicalNot => {
                match &it.argument {
                    Expression::NumericLiteral(it) => Self::Boolean(it.value == 0.0),
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    fn is_truthy(&self) -> bool {
        match self {
            Self::Boolean(it) => *it,
            Self::Number(it) => *it != 0.0 && !it.is_nan(),
            Self::Text(it) => !it.is_empty(),
        }
    }
}

/// The properties of an object, and the constants that some are.
type Properties = Vec<(String, Option<Constant>)>;

/// What to make instead of passing on an object: one of these, by what a property is. The last is
/// for all other cases.
#[derive(Debug)]
struct New {
    tag: String,
    objects: Vec<Properties>,
}

/// What a test found out about a property of the object that a variable holds.
#[derive(Debug, Clone)]
struct Fact {
    variable: SymbolId,
    property: String,
    test: Test,
    holds: bool,
}

#[derive(Debug, Clone)]
enum Test {
    Truthy,
    Equals(Constant),
    Exists,
}

/// Finds the variables that are returned where it is known which literals made their object.
struct Finder<'s, 'a> {
    graph: &'s Graph<'a>,
    module: &'s Module<'a>,
    analysis: &'s Analysis,
    can_split: &'s FxHashSet<StructId>,
    /// What is known where this is.
    known: Vec<Fact>,
    /// What to make instead of each such reference.
    found: FxHashMap<ReferenceId, New>,
}

impl<'a> Finder<'_, 'a> {
    /// A variable that nothing assigns again.
    fn variable(&self, it: &IdentifierReference<'_>) -> Option<SymbolId> {
        let scoping = &self.module.scoping;
        let symbol = scoping.get_reference(it.reference_id.get()?).symbol_id()?;
        // A `var` in a loop gets another value at its declaration.
        let node = scoping.symbol_declaration(symbol);
        let is_var = matches!(
            self.module.nodes.parent_kind(node),
            AstKind::VariableDeclaration(it) if it.kind.is_var()
        );
        (!is_var && !scoping.symbol_is_mutated(symbol)).then_some(symbol)
    }

    /// The variable and property of `variable.property`.
    fn property(&self, it: &Expression<'_>) -> Option<(SymbolId, String)> {
        let Expression::StaticMemberExpression(it) = it.get_inner_expression() else {
            return None;
        };
        let Expression::Identifier(id) = it.object.get_inner_expression() else {
            return None;
        };
        let variable = self.variable(id).filter(|_| !it.optional)?;
        Some((variable, it.property.name.to_string()))
    }

    /// Adds what is known if `test` results in `holds`.
    fn learn(&mut self, test: &Expression<'_>, holds: bool) {
        let (found, test, holds) = match test.get_inner_expression() {
            Expression::UnaryExpression(it) if it.operator == UnaryOperator::LogicalNot => {
                self.learn(&it.argument, !holds);
                return;
            }
            Expression::LogicalExpression(it)
                if it.operator == LogicalOperator::And && holds
                    || it.operator == LogicalOperator::Or && !holds =>
            {
                self.learn(&it.left, holds);
                self.learn(&it.right, holds);
                return;
            }
            Expression::BinaryExpression(it) if it.operator.is_equality() => {
                let is_same = matches!(
                    it.operator,
                    BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
                );
                let (value, constant) = match Constant::of(&it.right) {
                    Some(constant) => (&it.left, Some(constant)),
                    None => (&it.right, Constant::of(&it.left)),
                };
                let Some(constant) = constant.filter(|_| is_same) else {
                    return;
                };
                let holds = holds == (it.operator == BinaryOperator::StrictEquality);
                (self.property(value), Test::Equals(constant), holds)
            }
            Expression::BinaryExpression(it) if it.operator == BinaryOperator::In => {
                let (Expression::StringLiteral(name), Expression::Identifier(id)) =
                    (&it.left, it.right.get_inner_expression())
                else {
                    return;
                };
                let name = name.value.as_str().map(str::to_owned);
                (self.variable(id).zip(name), Test::Exists, holds)
            }
            it => (self.property(it), Test::Truthy, holds),
        };
        self.known.extend(found.map(|(variable, property)| Fact {
            variable,
            property,
            test,
            holds,
        }));
    }

    /// Goes through something where a test had a result.
    fn within(&mut self, test: &Expression<'a>, holds: bool, visit: impl FnOnce(&mut Self)) {
        let before = self.known.len();
        self.learn(test, holds);
        visit(self);
        self.known.truncate(before);
    }

    /// Goes through an expression whose value something else holds then.
    fn passed(&mut self, it: &Expression<'a>) {
        match it {
            Expression::ParenthesizedExpression(it) => self.passed(&it.expression),
            Expression::Identifier(id) => {
                if let (Some(reference), Some(new)) =
                    (id.reference_id.get(), self.new_object(it, id))
                {
                    self.found.insert(reference, new);
                }
            }
            it => self.visit_expression(it),
        }
    }

    /// What to make instead of the object that a variable holds here, if it should be a new one.
    fn new_object(&self, it: &Expression<'_>, id: &IdentifierReference<'_>) -> Option<New> {
        let variable = self.variable(id)?;
        let mut facts = self
            .known
            .iter()
            .filter(|it| it.variable == variable)
            .peekable();
        facts.peek()?;
        let facts: Vec<&Fact> = facts.collect();
        let Type::Instance(ty) = self.analysis.type_of(&self.module.scoping, it) else {
            return None;
        };
        if !self.can_split.contains(&ty.of) {
            return None;
        }
        let all = &self.analysis.structs.all;
        let structure = &all[ty.of.0];
        let mut objects: Vec<Properties> = Vec::new();
        for shape in &structure.shapes {
            let own = self.shape(structure, shape)?;
            if !facts.iter().all(|it| may_hold(it, &own)) {
                continue;
            }
            let names = own.iter().map(|it| &it.0);
            let mut others = objects.iter_mut();
            match others.find(|it| it.iter().map(|it| &it.0).eq(names.clone())) {
                Some(same) => {
                    for (one, other) in same.iter_mut().zip(own) {
                        one.1 = one.1.take().filter(|it| other.1.as_ref() == Some(it));
                    }
                }
                None => objects.push(own),
            }
        }
        let has = |name: &String| objects.iter().flatten().any(|it| it.0 == *name);
        let mut fields = structure.fields.iter();
        if !fields.any(|it| !has(&it.name) && is_mixed(all, it.ty)) {
            return None;
        }
        let tag = match &objects[..] {
            [] => return None,
            [_] => String::new(),
            [first, ..] => {
                // Each object has to be the only one with its constant.
                let mut names = first.iter().map(|it| &it.0);
                let is_tag = |name: &&String| {
                    let constants = objects.iter().map(|it| {
                        let property = it.iter().find(|it| it.0 == **name)?;
                        property.1.as_ref()
                    });
                    let constants: Option<Vec<&Constant>> = constants.collect();
                    constants.is_some_and(|all| {
                        let mut rest = all.iter().enumerate();
                        rest.all(|(index, it)| !all[..index].contains(it))
                    })
                };
                names.find(is_tag)?.clone()
            }
        };
        Some(New { tag, objects })
    }

    /// The properties that a literal gives its objects.
    fn shape(&self, structure: &Struct, shape: &Shape) -> Option<Properties> {
        let AstKind::ObjectExpression(literal) = self.graph.0[shape.module].nodes.kind(shape.node)
        else {
            return None;
        };
        let mut constants: FxHashMap<String, Option<Constant>> = FxHashMap::default();
        for property in &literal.properties {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                return None;
            };
            let name = property.key.static_name()?;
            let constant = Constant::of(&property.value);
            constants.insert(name.as_str()?.to_owned(), constant);
        }
        let mut properties = Vec::new();
        for &field in &shape.fields {
            let name = property_name(&structure.fields[field].name);
            let constant = constants.remove(name)?;
            if !is_identifier_name(name) || name == "__proto__" {
                return None;
            }
            properties.push((name.to_owned(), constant));
        }
        constants.is_empty().then_some(properties)
    }
}

/// Whether a test could have this result for an object with some properties.
fn may_hold(fact: &Fact, properties: &Properties) -> bool {
    let property = properties.iter().find(|it| it.0 == fact.property);
    let result = match (property, &fact.test) {
        (property, Test::Exists) => Some(property.is_some()),
        (None, _) => Some(false),
        (Some((_, None)), _) => None,
        (Some((_, Some(value))), Test::Truthy) => Some(value.is_truthy()),
        (Some((_, Some(value))), Test::Equals(other)) => Some(value == other),
    };
    result.is_none_or(|it| it == fact.holds)
}

/// Whether nothing after a statement in its block runs.
fn leaves(it: &Statement<'_>) -> bool {
    match it {
        Statement::ReturnStatement(_)
        | Statement::ThrowStatement(_)
        | Statement::BreakStatement(_)
        | Statement::ContinueStatement(_) => true,
        Statement::BlockStatement(it) => it.body.last().is_some_and(leaves),
        Statement::IfStatement(it) => {
            leaves(&it.consequent) && it.alternate.as_ref().is_some_and(leaves)
        }
        _ => false,
    }
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_statements(&mut self, it: &ArenaVec<'a, Statement<'a>>) {
        let before = self.known.len();
        for statement in it {
            self.visit_statement(statement);
            if let Statement::IfStatement(it) = statement {
                if leaves(&it.consequent) {
                    self.learn(&it.test, false);
                } else if it.alternate.as_ref().is_some_and(leaves) {
                    self.learn(&it.test, true);
                }
            }
        }
        self.known.truncate(before);
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.visit_expression(&it.test);
        self.within(&it.test, true, |this| this.visit_statement(&it.consequent));
        if let Some(alternate) = &it.alternate {
            self.within(&it.test, false, |this| this.visit_statement(alternate));
        }
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        self.visit_expression(&it.test);
        self.within(&it.test, true, |this| this.passed(&it.consequent));
        self.within(&it.test, false, |this| this.passed(&it.alternate));
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        self.visit_binding_pattern(&it.id);
        if let Some(init) = &it.init {
            self.passed(init);
        }
    }

    // What a function that was compiled into its caller returns.
    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        self.visit_assignment_target(&it.left);
        self.passed(&it.right);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        // Declared functions may run before the tests above them.
        let known = if it.is_declaration() {
            std::mem::take(&mut self.known)
        } else {
            Vec::new()
        };
        walk::walk_function(self, it, flags);
        if it.is_declaration() {
            self.known = known;
        }
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        self.visit_expression(&it.left);
        if it.operator == LogicalOperator::Coalesce {
            self.visit_expression(&it.right);
            return;
        }
        let holds = it.operator == LogicalOperator::And;
        self.within(&it.left, holds, |this| this.visit_expression(&it.right));
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if let Some(argument) = &it.argument {
            self.passed(argument);
        }
    }

    fn visit_yield_expression(&mut self, it: &YieldExpression<'a>) {
        match &it.argument {
            Some(argument) if !it.delegate => self.passed(argument),
            Some(argument) => self.visit_expression(argument),
            None => {}
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.visit_formal_parameters(&it.params);
        match &it.body {
            ArrowFunctionBody::FunctionBody(it) => self.visit_function_body(it),
            it => self.passed(it.to_expression()),
        }
    }
}

struct Rebuilder<'a> {
    ast: AstBuilder<'a>,
    found: FxHashMap<ReferenceId, New>,
}

impl<'a> Rebuilder<'a> {
    /// `variable.name`.
    fn read(&self, variable: Ident<'a>, name: &str) -> Expression<'a> {
        let ast = &self.ast;
        let object = Expression::new_identifier(SPAN, variable, ast);
        let property = IdentifierName::new(SPAN, Ident::from_str_in(name, ast), ast);
        Expression::new_static_member_expression(SPAN, object, property, false, ast)
    }

    fn constant(&self, it: &Constant) -> Expression<'a> {
        let ast = &self.ast;
        match it {
            Constant::Boolean(it) => Expression::new_boolean_literal(SPAN, *it, ast),
            Constant::Number(it) => Expression::new_numeric_literal(SPAN, *it, None, ast),
            Constant::Text(it) => {
                let text = Ident::from_str_in(it, ast);
                Expression::new_string_literal(SPAN, text.as_str(), None, ast)
            }
        }
    }

    /// An object with the same properties as the one that a variable holds.
    fn object(&self, variable: Ident<'a>, properties: &Properties) -> Expression<'a> {
        let ast = &self.ast;
        let properties = properties.iter().map(|(name, constant)| {
            let value = match constant {
                Some(it) => self.constant(it),
                None => self.read(variable, name),
            };
            let name = Ident::from_str_in(name, ast);
            let key = PropertyKey::new_static_identifier(SPAN, name, ast);
            ObjectPropertyKind::new_object_property(SPAN, key, value, false, ast)
        });
        let properties = ArenaVec::from_iter_in(properties.collect::<Vec<_>>(), &ast.allocator());
        Expression::new_object_expression(SPAN, properties, ast)
    }
}

impl<'a> VisitMut<'a> for Rebuilder<'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        let Expression::Identifier(id) = it else {
            walk_mut::walk_expression(self, it);
            return;
        };
        let new = id.reference_id.get().and_then(|it| self.found.remove(&it));
        let variable = id.name;
        let Some((last, others)) = new.as_ref().and_then(|new| new.objects.split_last()) else {
            return;
        };
        let mut found = self.object(variable, last);
        for object in others {
            let tag = new.as_ref().map_or("", |it| &it.tag);
            let constant = object.iter().find(|it| it.0 == tag);
            let Some(constant) = constant.and_then(|it| it.1.as_ref()) else {
                return;
            };
            let is_it = Expression::new_binary_expression(
                SPAN,
                self.read(variable, tag),
                BinaryOperator::StrictEquality,
                self.constant(constant),
                &self.ast,
            );
            let object = self.object(variable, object);
            found = Expression::new_conditional_expression(SPAN, is_it, object, found, &self.ast);
        }
        *it = found;
    }
}

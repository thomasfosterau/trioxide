//! Property names that are always the same, as identifiers.
//!
//! `object["name"]`, `{ "name": 1 }` and `class { ["name"] = 1; }` become `object.name`,
//! `{ name: 1 }` and `class { name = 1; }`, so that nothing else has to look for both. So do names
//! in brackets that are variables which always hold the same text, in other modules too:
//! `const TypeId = "~name"; object[TypeId]`. The identifiers can then have any characters.

use oxc_allocator::{Allocator, TakeIn as _};
use oxc_ast::{
    ast::{
        AssignmentTarget, BinaryExpression, ChainElement, ComputedMemberExpression, Expression,
        IdentifierName, MethodDefinition, ObjectProperty, Program, PropertyDefinition, PropertyKey,
        SimpleAssignmentTarget, StaticMemberExpression,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::{GetSpan as _, Span};
use oxc_str::Str;
use oxc_syntax::{identifier::is_identifier_name, operator::BinaryOperator};
use rustc_hash::FxHashMap;

use crate::{
    module::{Graph, ImportName, Links, Module, Resolved, Variable},
    statics::resolve,
};

/// Changes the names in a program that are literals.
pub fn unquote<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let ast = AstBuilder::from_program(allocator, program);
    Unquote {
        ast,
        constants: None,
    }
    .visit_program(program);
}

/// The variables of a program that always hold the same text.
pub struct Constants<'g, 'a> {
    graph: &'g Graph<'a>,
    links: &'g [Links],
    texts: FxHashMap<Variable, Option<String>>,
    /// The modules that use such variables as names of properties.
    modules: Vec<usize>,
}

impl<'g, 'a> Constants<'g, 'a> {
    pub fn find(graph: &'g Graph<'a>, links: &'g [Links]) -> Self {
        let mut constants = Self {
            graph,
            links,
            texts: FxHashMap::default(),
            modules: Vec::new(),
        };
        for (place, module) in graph.0.iter().enumerate() {
            let mut names = Names {
                constants: &mut constants,
                place,
                has_constant: false,
            };
            names.visit_program(module.program);
            if names.has_constant {
                constants.modules.push(place);
            }
        }
        constants
    }

    /// The modules that [`Constants::lower`] changes.
    pub fn modules(&self) -> impl Iterator<Item = usize> {
        self.modules.iter().copied()
    }

    /// Changes the names in a copy of the module at `place`, which has the references and symbols of
    /// the original.
    pub fn lower<'b>(&mut self, allocator: &'b Allocator, program: &mut Program<'b>, place: usize) {
        if self.modules.contains(&place) {
            let ast = AstBuilder::from_program(allocator, program);
            Unquote {
                ast,
                constants: Some((self, place)),
            }
            .visit_program(program);
        }
    }

    /// The text that an expression of the module at `place` always is, if that is the name of a
    /// property.
    fn name(&mut self, expression: &Expression<'_>, place: usize) -> Option<String> {
        self.text(expression, place).filter(|it| is_name(it))
    }

    fn text(&mut self, expression: &Expression<'_>, place: usize) -> Option<String> {
        match expression {
            Expression::StringLiteral(it) => Some(it.value.as_str()?.to_owned()),
            Expression::TemplateLiteral(it) => {
                let mut text = String::new();
                for (index, quasi) in it.quasis.iter().enumerate() {
                    text.push_str(quasi.value.cooked?.as_str()?);
                    if let Some(expression) = it.expressions.get(index) {
                        text.push_str(&self.text(expression, place)?);
                    }
                }
                Some(text)
            }
            Expression::BinaryExpression(it) if it.operator == BinaryOperator::Addition => {
                self.sum(it, place)
            }
            Expression::Identifier(it) => {
                let module = &self.graph.0[place];
                let variable = resolve(module, &self.links[place], place, it)?;
                self.variable(variable, (variable.0 == place).then_some(it.span))
            }
            Expression::StaticMemberExpression(it) if !it.optional => {
                let Expression::Identifier(namespace) = &it.object else {
                    return None;
                };
                let module = &self.graph.0[place];
                let reference = module.scoping.get_reference(namespace.reference_id.get()?);
                let (specifier, name) = module.imports.get(&reference.symbol_id()?)?;
                let target = *module.requests.get(specifier)?;
                if *name != ImportName::Namespace || self.links[place].is_cyclic {
                    return None;
                }
                let export = self.graph.resolve_export(target, &it.property.name)?;
                let Resolved::Variable(home, symbol) = export else {
                    return None;
                };
                let home = self.graph.0.iter().position(|module| module.id == home)?;
                self.variable((home, symbol), None)
            }
            _ => None,
        }
    }

    fn sum(&mut self, it: &BinaryExpression<'_>, place: usize) -> Option<String> {
        let left = self.text(&it.left, place)?;
        Some(left + &self.text(&it.right, place)?)
    }

    /// The text that a variable always holds where it is used, if that is in its module.
    fn variable(&mut self, variable: Variable, used: Option<Span>) -> Option<String> {
        let (place, symbol) = variable;
        let graph = self.graph;
        let module: &Module<'_> = &graph.0[place];
        let declaration = module.scoping.symbol_declaration(symbol);
        let declarator = module.nodes.kind(declaration).as_variable_declarator()?;
        // What is before may run before it has its value, and throws.
        if !module.scoping.symbol_flags(symbol).is_const_variable()
            || !declarator.id.is_binding_identifier()
            || used.is_some_and(|used| used.start < declarator.span.end)
        {
            return None;
        }
        if let Some(known) = self.texts.get(&variable) {
            return known.clone();
        }
        // Until it is known, as it may refer to itself.
        self.texts.insert(variable, None);
        let text = self.text(declarator.init.as_ref()?, place);
        self.texts.insert(variable, text.clone());
        text
    }
}

/// Finds out whether a module has names to change.
struct Names<'c, 'g, 'a> {
    constants: &'c mut Constants<'g, 'a>,
    place: usize,
    has_constant: bool,
}

impl Names<'_, '_, '_> {
    fn visit_name(&mut self, name: &Expression<'_>) {
        self.has_constant |= self.constants.name(name, self.place).is_some();
    }
}

impl<'a> Visit<'a> for Names<'_, '_, '_> {
    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        self.visit_name(&it.expression);
        walk::walk_computed_member_expression(self, it);
    }

    fn visit_property_key(&mut self, it: &PropertyKey<'a>) {
        if let Some(name) = it.as_expression() {
            self.visit_name(name);
        }
        walk::walk_property_key(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        if it.operator == BinaryOperator::In {
            self.visit_name(&it.left);
        }
        walk::walk_binary_expression(self, it);
    }
}

struct Unquote<'c, 'g, 'm, 'a> {
    ast: AstBuilder<'a>,
    /// The program's constants, and the place of the module.
    constants: Option<(&'c mut Constants<'g, 'm>, usize)>,
}

/// Whether text can be the name of a property. An index is something else to arrays, and names of
/// private members start with a `#` here.
pub fn is_name(text: &str) -> bool {
    !text.starts_with('#') && !text.bytes().all(|byte| byte.is_ascii_digit())
}

impl<'a> Unquote<'_, '_, '_, 'a> {
    /// The name that an expression in brackets always is.
    fn name(&mut self, expression: &Expression<'a>) -> Option<Str<'a>> {
        if let Expression::StringLiteral(it) = expression {
            return it.value.as_arena_str().filter(|it| is_name(it));
        }
        let (constants, place) = self.constants.as_mut()?;
        let name = constants.name(expression, *place)?;
        Some(Str::from_str_in(&name, &self.ast))
    }

    fn member(
        &mut self,
        it: &mut ComputedMemberExpression<'a>,
    ) -> Option<oxc_allocator::Box<'a, StaticMemberExpression<'a>>> {
        let name = self.name(&it.expression)?;
        let property = IdentifierName::new(it.expression.span(), name, &self.ast);
        let object = it.object.take_in(&self.ast);
        Some(StaticMemberExpression::boxed(
            it.span,
            object,
            property,
            it.optional,
            &self.ast,
        ))
    }

    fn key(&mut self, key: &mut PropertyKey<'a>, is_special: impl Fn(&str) -> bool) {
        let name = match &*key {
            PropertyKey::StaticStringLiteral(it) => {
                it.value.as_arena_str().filter(|it| is_name(it))
            }
            key => key.as_expression().and_then(|it| self.name(it)),
        };
        if let Some(name) = name.filter(|name| !is_special(name)) {
            *key = PropertyKey::new_static_identifier(key.span(), name, &self.ast);
        }
    }
}

impl<'a> VisitMut<'a> for Unquote<'_, '_, '_, 'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        walk_mut::walk_expression(self, it);
        if let Expression::ComputedMemberExpression(member) = it
            && let Some(member) = self.member(member)
        {
            *it = Expression::StaticMemberExpression(member);
        }
    }

    /// `name in object`.
    fn visit_binary_expression(&mut self, it: &mut BinaryExpression<'a>) {
        walk_mut::walk_binary_expression(self, it);
        if it.operator == BinaryOperator::In
            && !matches!(it.left, Expression::StringLiteral(_))
            && let Some(name) = self.name(&it.left)
        {
            it.left = Expression::new_string_literal(it.left.span(), name, None, &self.ast);
        }
    }

    fn visit_chain_element(&mut self, it: &mut ChainElement<'a>) {
        walk_mut::walk_chain_element(self, it);
        if let ChainElement::ComputedMemberExpression(member) = it
            && let Some(member) = self.member(member)
        {
            *it = ChainElement::StaticMemberExpression(member);
        }
    }

    fn visit_assignment_target(&mut self, it: &mut AssignmentTarget<'a>) {
        walk_mut::walk_assignment_target(self, it);
        if let AssignmentTarget::ComputedMemberExpression(member) = it
            && let Some(member) = self.member(member)
        {
            *it = AssignmentTarget::StaticMemberExpression(member);
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &mut SimpleAssignmentTarget<'a>) {
        walk_mut::walk_simple_assignment_target(self, it);
        if let SimpleAssignmentTarget::ComputedMemberExpression(member) = it
            && let Some(member) = self.member(member)
        {
            *it = SimpleAssignmentTarget::StaticMemberExpression(member);
        }
    }

    fn visit_object_property(&mut self, it: &mut ObjectProperty<'a>) {
        walk_mut::walk_object_property(self, it);
        // `__proto__: value` sets the prototype.
        self.key(&mut it.key, |name| name == "__proto__");
    }

    fn visit_method_definition(&mut self, it: &mut MethodDefinition<'a>) {
        walk_mut::walk_method_definition(self, it);
        // Static members become variables with names that have a dot.
        let is_static = it.r#static;
        let is_special = |name: &str| {
            matches!(name, "constructor" | "prototype") || is_static && !is_identifier_name(name)
        };
        self.key(&mut it.key, is_special);
    }

    fn visit_property_definition(&mut self, it: &mut PropertyDefinition<'a>) {
        walk_mut::walk_property_definition(self, it);
        // Static members become variables with names that have a dot.
        let is_static = it.r#static;
        let is_special = |name: &str| {
            matches!(name, "constructor" | "prototype") || is_static && !is_identifier_name(name)
        };
        self.key(&mut it.key, is_special);
    }
}

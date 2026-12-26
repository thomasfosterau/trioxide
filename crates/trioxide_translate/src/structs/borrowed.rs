//! Methods of object literals that untyped code calls on other objects.
//!
//! A method that uses `this` knows the objects of its literal. Untyped code gets those as objects
//! whose methods it can read, so it could call one on anything. What it does most is to copy all
//! properties of such an object, as `{ ...object }` does. A copy has what the method needs, and
//! becomes an object of the literal's kind when the method is called on it
//! (`js::method_receiver`). What this finds are the ways to get other objects there:
//!
//! - Code reads the method by its name without calling it.
//! - Objects can inherit from others that no class made, or be proxies for them.
//!
//! A copy that lacks some of the properties, which only code that calculates their names can make,
//! gets an error when the method is called on it.

use oxc_ast::ast::{
    Argument, AssignmentTargetPropertyIdentifier, AssignmentTargetPropertyProperty, BindingPattern,
    BindingProperty, CallExpression, ComputedMemberExpression, Declaration, ExportDeclaration,
    Expression, NewExpression, ObjectExpression, ObjectPropertyKind, Program, PropertyKey,
    StaticMemberExpression, WithStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_span::{GetSpan as _, Span};
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Form, Slot, Walker};

/// How a program can get methods to other objects, whatever those are.
#[derive(Debug, Default)]
pub(super) struct Borrows<'a> {
    /// The names of the properties that it reads other than to call them.
    taken: FxHashSet<&'a str>,
    /// Those that it gives objects which copy the others of another object.
    replaced: FxHashSet<&'a str>,
    /// The names of the methods of object literals.
    methods: FxHashSet<&'a str>,
    /// Whether an object can inherit from one that no class made, or be a proxy for it, or a `with`
    /// statement can read any property.
    inherits: bool,
}

/// Finds them in a module.
struct Finder<'b, 'a> {
    scoping: &'b Scoping,
    found: &'b mut Borrows<'a>,
    /// Where the function is that the last call found calls.
    callee: Option<Span>,
    /// How often the program calls each variable.
    calls: FxHashMap<SymbolId, usize>,
    /// The variables that a pattern gives properties, and the names of those.
    variables: Vec<(SymbolId, &'a str)>,
    /// Those that other modules can use.
    exported: FxHashSet<SymbolId>,
}

impl<'a> Borrows<'a> {
    pub(super) fn add(&mut self, program: &Program<'a>, scoping: &Scoping) {
        let mut finder = Finder {
            scoping,
            found: self,
            callee: None,
            calls: FxHashMap::default(),
            variables: Vec::new(),
            exported: FxHashSet::default(),
        };
        finder.visit_program(program);
        let Finder {
            calls,
            variables,
            exported,
            ..
        } = finder;
        // Without an object there is no `this` that the method could use.
        let is_only_called = |symbol: SymbolId| {
            let uses = scoping.get_resolved_reference_ids(symbol).len();
            uses == calls.get(&symbol).copied().unwrap_or(0) && !exported.contains(&symbol)
        };
        let taken = variables.into_iter().filter(|it| !is_only_called(it.0));
        self.taken.extend(taken.map(|(_, name)| name));
    }
}

impl<'a> Finder<'_, 'a> {
    fn take(&mut self, key: &PropertyKey<'a>) {
        match key {
            PropertyKey::StaticIdentifier(it) => {
                self.found.taken.insert(it.name.as_str());
            }
            PropertyKey::StringLiteral(it) => self.found.taken.extend(it.value.as_str()),
            _ => {}
        }
    }

    fn replace(&mut self, it: &ObjectExpression<'a>) {
        let names = it.properties.iter().filter_map(name_of);
        self.found.replaced.extend(names);
    }
}

impl<'a> Visit<'a> for Finder<'_, 'a> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(function) = &it.callee {
            let first = it.arguments.first().and_then(Argument::as_expression);
            match function.property.name.as_str() {
                "create" => {
                    let is_empty = matches!(first, None | Some(Expression::NullLiteral(_)));
                    let is_object = matches!(&function.object, Expression::Identifier(id)
                        if id.name == "Object" || id.name == "Reflect");
                    self.found.inherits |= is_object && !is_empty;
                }
                "setPrototypeOf" => {
                    let second = it.arguments.get(1).and_then(Argument::as_expression);
                    self.found.inherits |= !matches!(second, Some(Expression::NullLiteral(_)));
                }
                "assign" => {
                    for object in it.arguments.iter().filter_map(Argument::as_expression) {
                        if let Expression::ObjectExpression(it) = object {
                            self.replace(it);
                        }
                    }
                }
                _ => {}
            }
        }
        self.callee = Some(it.callee.get_inner_expression().span());
        if let Expression::Identifier(id) = &it.callee
            && let Some(id) = id.reference_id.get()
            && let Some(symbol) = self.scoping.get_reference(id).symbol_id()
        {
            *self.calls.entry(symbol).or_default() += 1;
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_with_statement(&mut self, it: &WithStatement<'a>) {
        // Any name in there can read a method.
        self.found.inherits = true;
        walk::walk_with_statement(self, it);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        self.found.inherits |=
            matches!(&it.callee, Expression::Identifier(id) if id.name == "Proxy");
        walk::walk_new_expression(self, it);
    }

    fn visit_object_expression(&mut self, it: &ObjectExpression<'a>) {
        if it.properties.iter().any(ObjectPropertyKind::is_spread) {
            self.replace(it);
        }
        for property in &it.properties {
            if is_method(property) {
                self.found.methods.extend(name_of(property));
            }
        }
        walk::walk_object_expression(self, it);
    }

    fn visit_property_key(&mut self, it: &PropertyKey<'a>) {
        self.found.inherits |= it.is_specific_static_name("__proto__");
        walk::walk_property_key(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        let name = it.property.name.as_str();
        if self.callee != Some(it.span) {
            self.found.taken.insert(name);
        }
        // No object that a literal makes gets to be the prototype of a global.
        let is_built_in = matches!(&it.object, Expression::Identifier(id)
        if id.reference_id.get().is_some_and(|it| {
            self.scoping.get_reference(it).symbol_id().is_none()
        }));
        self.found.inherits |= name == "__proto__" || name == "prototype" && !is_built_in;
        walk::walk_static_member_expression(self, it);
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        if let Expression::StringLiteral(name) = &it.expression {
            self.found.taken.extend(name.value.as_str());
        }
        walk::walk_computed_member_expression(self, it);
    }

    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        if let Declaration::VariableDeclaration(declaration) = &it.declaration {
            let ids = declaration.declarations.iter();
            let ids = ids.flat_map(|it| it.id.get_binding_identifiers());
            self.exported
                .extend(ids.filter_map(|id| id.symbol_id.get()));
        }
        walk::walk_export_declaration(self, it);
    }

    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        if let BindingPattern::BindingIdentifier(id) = &it.value
            && let PropertyKey::StaticIdentifier(key) = &it.key
            && let Some(symbol) = id.symbol_id.get()
        {
            self.variables.push((symbol, key.name.as_str()));
        } else {
            self.take(&it.key);
        }
        walk::walk_binding_property(self, it);
    }

    fn visit_assignment_target_property_property(
        &mut self,
        it: &AssignmentTargetPropertyProperty<'a>,
    ) {
        self.take(&it.name);
        walk::walk_assignment_target_property_property(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.found.taken.insert(it.binding.name.as_str());
        walk::walk_assignment_target_property_identifier(self, it);
    }
}

/// The name of a property, if the literal says it.
fn name_of<'a>(it: &ObjectPropertyKind<'a>) -> Option<&'a str> {
    let key = match it {
        ObjectPropertyKind::ObjectProperty(it) => &it.key,
        ObjectPropertyKind::MethodProperty(it) => &it.key,
        ObjectPropertyKind::SpreadProperty(_) => return None,
    };
    match key {
        PropertyKey::StaticIdentifier(it) => Some(it.name.as_str()),
        PropertyKey::StringLiteral(it) => it.value.as_str(),
        _ => None,
    }
}

/// Whether a property is a function that the literal has.
fn is_method(it: &ObjectPropertyKind<'_>) -> bool {
    match it {
        ObjectPropertyKind::MethodProperty(_) => true,
        ObjectPropertyKind::ObjectProperty(it) => {
            matches!(it.value, Expression::FunctionExpression(_))
        }
        ObjectPropertyKind::SpreadProperty(_) => false,
    }
}

impl Walker<'_, '_, '_> {
    /// Whether an object that a literal makes can get a method of another literal, and so become
    /// an object of that kind.
    pub(super) fn can_borrow(&self, it: &ObjectExpression<'_>) -> bool {
        let methods = &self.literals.borrows.methods;
        !methods.is_empty()
            && it.properties.iter().any(|it| {
                it.is_spread()
                    || !is_method(it) && name_of(it).is_some_and(|name| methods.contains(name))
            })
    }

    /// The properties of a kind of object that hold functions of a kind.
    fn holding(&self, object: usize, function: usize) -> impl Iterator<Item = usize> {
        let names = self.names(object).unwrap_or_default().into_iter();
        names.filter(move |name| {
            let class = self.slot(Slot::Field(object, *name)).class;
            class.is_some_and(|it| self.kind(it) == function)
        })
    }

    /// Whether the functions of a kind can be called on nothing but the objects that they know and
    /// copies of those, though untyped code gets them.
    pub(super) fn has_known_receiver(&self, kind: usize) -> bool {
        if !self.uses_this(kind) {
            return true;
        }
        let borrows = &self.literals.borrows;
        let is_loose = self.loose.iter().any(|it| self.kind(*it) == kind);
        !borrows.inherits
            && !is_loose
            && self.is_uniform(kind)
            && self.receiver(kind).is_some_and(|object| {
                let mut names = self.holding(object, kind);
                names.all(|it| !borrows.taken.contains(self.literals.names[it]))
            })
    }

    /// Whether untyped code gets methods of a kind of object that use `this`, so that others can
    /// become such objects.
    pub(super) fn is_adopting(&self, object: usize) -> bool {
        let names = self.names(object).unwrap_or_default();
        self.is_opened(object)
            && names.into_iter().any(|name| {
                let class = self.slot(Slot::Field(object, name)).class;
                class.map(|it| self.kind(it)).is_some_and(|it| {
                    self.form(it) == Form::Function
                        && !self.dropped[it]
                        && self.uses_this(it)
                        && self.is_opened(it)
                })
            })
    }

    /// Whether a copy of an object can have another value for a property.
    pub(super) fn is_replaced(&self, name: usize) -> bool {
        let name = self.literals.names[name];
        self.literals.borrows.replaced.contains(name)
    }
}

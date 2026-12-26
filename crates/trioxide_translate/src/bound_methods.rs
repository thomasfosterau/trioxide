//! Methods that a class binds to its instances.
//!
//! `this.tick.bind(this)` becomes an arrow function that calls `this.tick`, which is marked
//! and has the bound function's name ([`bound_name`]). A constructor's `this.tick = this.tick.bind(this)`
//! stays, as the arrow function would call itself; a struct's constructor leaves it out
//! ([`own_method`]).

use std::borrow::Cow;

use oxc_allocator::{Allocator, ArenaVec, TakeIn as _};
use oxc_ast::{
    ast::{
        Argument, ArrowFunctionBody, ArrowFunctionExpression, AssignmentTarget, BindingPattern,
        CallExpression, Class, ClassElement, Expression, FormalParameter, FormalParameterKind,
        FormalParameters, Function, ObjectExpression, ObjectPropertyKind, Program,
        PropertyDefinition, PropertyKey, SimpleAssignmentTarget,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_span::SPAN;
use oxc_str::Ident;
use oxc_syntax::{operator::AssignmentOperator, scope::ScopeFlags};
use rustc_hash::{FxHashMap, FxHashSet};

/// The name of the function that an arrow function stands for.
pub fn bound_name(it: &ArrowFunctionExpression<'_>) -> Option<String> {
    let ArrowFunctionBody::CallExpression(call) = &it.body else {
        return None;
    };
    let name = match &call.callee {
        Expression::StaticMemberExpression(it) => it.property.name.to_string(),
        Expression::PrivateFieldExpression(it) => format!("#{}", it.field.name),
        _ => return None,
    };
    it.pure.then(|| format!("bound {name}"))
}

/// The name of a method that a constructor binds with `this.name = this.name.bind(this)`.
pub fn own_method<'e>(it: &'e Expression<'_>) -> Option<&'e str> {
    let Expression::AssignmentExpression(it) = it else {
        return None;
    };
    let AssignmentTarget::StaticMemberExpression(target) = &it.left else {
        return None;
    };
    let Expression::CallExpression(call) = &it.right else {
        return None;
    };
    let name = target.property.name.as_str();
    let is_own = it.operator == AssignmentOperator::Assign
        && matches!(target.object, Expression::ThisExpression(_))
        && matches!(bound(call), Some(Name::Public(it)) if it == name);
    is_own.then_some(name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Name<'e> {
    Public(&'e str),
    Private(&'e str),
}

/// The method that `this.name.bind(this)` binds.
fn bound<'e>(it: &'e CallExpression<'_>) -> Option<Name<'e>> {
    let Expression::StaticMemberExpression(bind) = &it.callee else {
        return None;
    };
    let is_bind = bind.property.name == "bind"
        && !bind.optional
        && !it.optional
        && matches!(&it.arguments[..], [Argument::ThisExpression(_)]);
    if !is_bind {
        return None;
    }
    match &bind.object {
        Expression::StaticMemberExpression(it)
            if !it.optional && matches!(it.object, Expression::ThisExpression(_)) =>
        {
            Some(Name::Public(&it.property.name))
        }
        Expression::PrivateFieldExpression(it)
            if !it.optional && matches!(it.object, Expression::ThisExpression(_)) =>
        {
            Some(Name::Private(&it.field.name))
        }
        _ => None,
    }
}

/// What a module says about methods.
#[derive(Debug, Default)]
pub struct Methods {
    /// The names of the bound methods that were changed, except private ones.
    pub bound: FxHashSet<String>,
    /// The names of the properties that it assigns.
    pub assigned: FxHashSet<String>,
}

/// Changes the bound methods of a program, unless it assigns something to a property of that name,
/// or `assigned` has it because another module does.
pub fn lower<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    assigned: &FxHashSet<String>,
) -> Methods {
    let mut finder = Finder {
        assigned: assigned.clone(),
    };
    finder.visit_program(program);
    let mut binder = Binder {
        ast: AstBuilder::from_program(allocator, program),
        found: Methods {
            assigned: finder.assigned,
            ..Methods::default()
        },
        methods: FxHashMap::default(),
    };
    binder.visit_program(program);
    binder.found
}

/// Finds the names of properties that a program assigns.
struct Finder {
    assigned: FxHashSet<String>,
}

impl Finder {
    fn add(&mut self, key: &PropertyKey<'_>) {
        self.assigned.extend(
            key.static_name()
                .and_then(oxc_ast::StaticPropertyName::into_cow_str)
                .map(Cow::into_owned),
        );
    }

    fn add_keys(&mut self, object: &ObjectExpression<'_>) {
        for property in &object.properties {
            if let ObjectPropertyKind::ObjectProperty(it) = property {
                self.add(&it.key);
            }
        }
    }
}

impl<'a> Visit<'a> for Finder {
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::StaticMemberExpression(it) = it {
            self.assigned.insert(it.property.name.to_string());
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let callee = match &it.callee {
            Expression::StaticMemberExpression(it) => it.property.name.as_str(),
            _ => "",
        };
        match (callee, it.arguments.get(1)) {
            ("defineProperty", Some(Argument::StringLiteral(name))) => {
                self.assigned.extend(name.value.as_str().map(str::to_owned));
            }
            ("assign" | "defineProperties", _) => {
                for argument in it.arguments.iter().skip(1) {
                    if let Argument::ObjectExpression(object) = argument {
                        self.add_keys(object);
                    }
                }
            }
            _ => {}
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        self.add(&it.key);
        walk::walk_property_definition(self, it);
    }
}

struct Binder<'a> {
    ast: AstBuilder<'a>,
    found: Methods,
    /// How many parameters the methods of the class have that `this` is an instance of.
    methods: FxHashMap<(bool, Ident<'a>), usize>,
}

/// The number of parameters of a method, if it can't see any other arguments.
fn parameters(function: &Function<'_>) -> Option<usize> {
    struct UsesArguments(bool);

    impl<'a> Visit<'a> for UsesArguments {
        fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
            self.0 |= it.name == "arguments";
        }
    }

    let params = &function.params;
    let has_default = params.items.iter().any(|it| it.initializer.is_some());
    let mut finder = UsesArguments(false);
    finder.visit_function(function, ScopeFlags::Function);
    (params.rest.is_none() && !has_default && !finder.0).then_some(params.items.len())
}

impl<'a> Binder<'a> {
    fn within<T>(
        &mut self,
        methods: FxHashMap<(bool, Ident<'a>), usize>,
        visit: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let outer = std::mem::replace(&mut self.methods, methods);
        let result = visit(self);
        self.methods = outer;
        result
    }

    /// The arrow function for `this.name.bind(this)`.
    fn arrow(&mut self, it: &mut CallExpression<'a>) -> Option<Expression<'a>> {
        let (is_private, name) = match bound(it)? {
            Name::Public(name) => (false, name),
            Name::Private(name) => (true, name),
        };
        if !is_private && self.found.assigned.contains(name) {
            return None;
        }
        let count = self.methods.iter();
        let count = count
            .filter(|((private, method), _)| *private == is_private && method == name)
            .map(|(_, count)| *count)
            .next()?;
        if !is_private {
            self.found.bound.insert(name.to_owned());
        }
        let ast = &self.ast;
        let Expression::StaticMemberExpression(bind) = &mut it.callee else {
            return None;
        };
        let method = bind.object.take_in(ast);
        let names: Vec<Ident<'a>> = (0..count)
            .map(|index| Ident::from_str_in(&format!("a{index}"), ast))
            .collect();
        let items = names.iter().map(|name| {
            FormalParameter::new_plain(
                SPAN,
                BindingPattern::new_binding_identifier(SPAN, *name, ast),
                ast,
            )
        });
        let params = FormalParameters::boxed(
            SPAN,
            FormalParameterKind::ArrowFormalParameters,
            ArenaVec::from_iter_in(items, ast),
            None,
            ast,
        );
        let arguments = names
            .iter()
            .map(|name| Argument::new_identifier(SPAN, *name, ast));
        let call = Expression::new_call_expression(
            it.span,
            method,
            None,
            ArenaVec::from_iter_in(arguments, ast),
            false,
            ast,
        );
        let mut arrow = ArrowFunctionExpression::boxed(
            it.span,
            false,
            None,
            params,
            None,
            ArrowFunctionBody::from(call),
            ast,
        );
        arrow.pure = true;
        Some(Expression::ArrowFunctionExpression(arrow))
    }
}

impl<'a> VisitMut<'a> for Binder<'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if own_method(it).is_some() {
            return;
        }
        walk_mut::walk_expression(self, it);
        if let Expression::CallExpression(call) = it
            && let Some(arrow) = self.arrow(call)
        {
            *it = arrow;
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &mut ArrowFunctionExpression<'a>) {
        it.pure = false;
        walk_mut::walk_arrow_function_expression(self, it);
    }

    fn visit_function(&mut self, it: &mut Function<'a>, flags: ScopeFlags) {
        self.within(FxHashMap::default(), |this| {
            walk_mut::walk_function(this, it, flags);
        });
    }

    fn visit_class(&mut self, it: &mut Class<'a>) {
        let mut methods = FxHashMap::default();
        for element in &it.body.body {
            if let ClassElement::MethodDefinition(it) = element
                && it.kind.is_method()
                && !it.r#static
                && let Some(count) = parameters(&it.value)
            {
                match &it.key {
                    PropertyKey::StaticIdentifier(key) => {
                        methods.insert((false, key.name), count);
                    }
                    PropertyKey::PrivateIdentifier(key) => {
                        methods.insert((true, key.name), count);
                    }
                    _ => {}
                }
            }
        }
        if let Some(heritage) = &mut it.heritage {
            self.visit_expression(&mut heritage.expression);
        }
        for element in &mut it.body.body {
            match element {
                ClassElement::MethodDefinition(it) if !it.r#static => {
                    self.visit_property_key(&mut it.key);
                    self.within(methods.clone(), |this| {
                        walk_mut::walk_function(this, &mut it.value, ScopeFlags::Function);
                    });
                }
                ClassElement::PropertyDefinition(it) if !it.r#static => {
                    self.visit_property_key(&mut it.key);
                    if let Some(value) = &mut it.value {
                        self.within(methods.clone(), |this| this.visit_expression(value));
                    }
                }
                element => self.within(FxHashMap::default(), |this| {
                    walk_mut::walk_class_element(this, element);
                }),
            }
        }
    }
}

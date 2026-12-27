//! Classes that the program uses as values, like `new Map([['circle', Circle]])`.
//!
//! The value is the class object that goes with the objects that stand for the class's instances,
//! see [`super::opened`]. Constructing it makes a struct, and gives the object that stands for
//! that. Whatever has the object can construct it with any arguments.
//!
//! This only works if nothing gives instances other methods than those that the class has, as code
//! that knows the class calls these directly. See [`stay_as_declared`].

use oxc_ast::ast::{
    Argument, BindingPattern, CallExpression, Class, Expression, IdentifierReference, PropertyKey,
    SimpleAssignmentTarget, StaticMemberExpression, StringLiteral, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashSet;

use super::{Direct, ModuleContext, Slot, Ty, Walker, is_json_call};

impl<'a> Walker<'_, '_, 'a> {
    /// Goes through a name of a class that is used as a value.
    pub(super) fn use_class(&mut self, node: NodeId, class: usize) {
        let candidates = &self.context.candidates;
        let can_be_value = self.context.has_plain_classes
            && candidates
                .get(class)
                .is_some_and(|it| !it.is_early_variable());
        if !self.is_checking {
            if can_be_value && self.is_opened(class) {
                self.construct_anyhow(class);
            }
            return;
        }
        if can_be_value && !self.has_other_prototype(class) && self.open(class) {
            self.construct_anyhow(class);
            self.note_named(node, class);
            self.class_values.push((self.module, node, class));
        } else {
            self.drop_class(Some(class));
        }
    }

    /// Goes through `object.constructor`, which `node` is. If the program does more with that than
    /// to compare it, it may construct the class with it.
    pub(super) fn hand_out_class(&mut self, node: NodeId, object: &Expression<'a>) {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let class = self.ty(object).only();
        let Some(class) = class.filter(|it| *it < candidates.len()) else {
            return;
        };
        if (self.context.modules[self.module].only_reads)(node) {
            return;
        }
        let classes = families.below(class);
        let classes: Vec<_> = classes.filter(|it| self.constructed.contains(it)).collect();
        for class in classes {
            let can_be_value =
                self.context.has_plain_classes && !candidates[class].is_early_variable();
            if !self.is_checking {
                if can_be_value && self.is_opened(class) {
                    self.construct_anyhow(class);
                }
            } else if can_be_value && !self.has_other_prototype(class) && self.open(class) {
                self.construct_anyhow(class);
                self.handed_out.insert(class);
            } else {
                self.drop_class(Some(class));
            }
        }
    }

    /// Something constructs a class with arguments that nothing is known of.
    fn construct_anyhow(&mut self, class: usize) {
        self.note_constructed(class);
        let families = &self.context.families;
        let Some((owner, constructor)) = families.constructor(&self.context.candidates, class)
        else {
            return;
        };
        let place = self.place(owner, constructor);
        let parameters = self.direct(place).map_or(&[][..], Direct::parameters);
        for parameter in parameters {
            self.join(Slot::Variable((place.0, *parameter)), Ty::OTHER);
        }
    }
}

/// Whether nothing in the program could extend a class that it has as a value, or change the
/// prototype of one in a way that [`super::opened::Writes`] don't tell.
pub(super) fn stay_as_declared(
    modules: &[ModuleContext<'_, '_>],
    named_writes: &FxHashSet<(usize, NodeId)>,
) -> bool {
    let mut own = modules.iter().enumerate().filter(|(_, it)| !it.is_library);
    own.all(|(place, module)| {
        let mut finder = Finder {
            place,
            named_writes,
            module,
            found: false,
        };
        finder.visit_program(module.program);
        !finder.found
    })
}

struct Finder<'f, 'c, 'a> {
    place: usize,
    named_writes: &'f FxHashSet<(usize, NodeId)>,
    module: &'f ModuleContext<'c, 'a>,
    found: bool,
}

impl Finder<'_, '_, '_> {
    fn is_global(&self, id: &IdentifierReference<'_>) -> bool {
        let reference = id.reference_id.get();
        reference.is_some_and(|it| {
            let reference = self.module.scoping.get_reference(it);
            reference.symbol_id().is_none()
        })
    }

    /// Whether this is a name that isn't the program's, like `Array` or `globalThis.Array`.
    fn is_builtin(&self, it: &Expression<'_>) -> bool {
        match it {
            Expression::Identifier(id) => self.is_global(id),
            Expression::StaticMemberExpression(it) => matches!(&it.object,
                Expression::Identifier(id) if id.name == "globalThis" && self.is_global(id)),
            _ => false,
        }
    }

    /// Whether a name is that of a class or imported.
    fn can_be_class(&self, id: &IdentifierReference<'_>) -> bool {
        let scoping = self.module.scoping;
        let reference = id.reference_id.get().map(|it| scoping.get_reference(it));
        let symbol = reference.and_then(oxc_syntax::reference::Reference::symbol_id);
        symbol.is_some_and(|symbol| {
            let flags = scoping.symbol_flags(symbol);
            flags.is_import() || flags.is_class()
        })
    }

    /// Whether what a class extends is a certain class. An import that isn't one of the program's
    /// variables is one of the host's.
    fn is_certain(&self, extends: &Expression<'_>) -> bool {
        let id = match extends {
            Expression::Identifier(id) => id,
            Expression::StaticMemberExpression(it) => match &it.object {
                Expression::Identifier(id) => id,
                _ => return false,
            },
            Expression::NullLiteral(_) => return true,
            _ => return false,
        };
        let Some(reference) = id.reference_id.get() else {
            return false;
        };
        let Some(symbol) = self.module.scoping.get_reference(reference).symbol_id() else {
            return true;
        };
        let flags = self.module.scoping.symbol_flags(symbol);
        let is_changed = self.module.scoping.symbol_is_mutated(symbol);
        flags.is_import() || flags.is_class() && !is_changed
    }
}

/// The object that `Object.setPrototypeOf(object, …)` changes, or the same function of `Reflect`.
fn given_prototype<'e, 'a>(it: &'e CallExpression<'a>) -> Option<&'e IdentifierReference<'a>> {
    match (&it.callee, it.arguments.first()?) {
        (Expression::StaticMemberExpression(callee), Argument::Identifier(object))
            if callee.property.name == "setPrototypeOf" =>
        {
            Some(object)
        }
        _ => None,
    }
}

/// Whether a call is `Object.setPrototypeOf({}, …)` or that of what `JSON.parse` returns, which changes no class.
fn is_of_new_object(it: &CallExpression<'_>) -> bool {
    matches!(&it.callee, Expression::StaticMemberExpression(callee)
        if callee.property.name == "setPrototypeOf"
            && matches!(&callee.object, Expression::Identifier(id)
                if matches!(id.name.as_str(), "Object" | "Reflect")))
        && match it.arguments.first() {
            Some(Argument::ObjectExpression(_) | Argument::ArrayExpression(_)) => true,
            Some(Argument::CallExpression(call)) => is_json_call(call, "parse"),
            _ => false,
        }
}

/// Whether a call is `Object.setPrototypeOf(this, new.target.prototype)`.
fn gives_own_prototype(it: &CallExpression<'_>) -> bool {
    matches!(&it.callee, Expression::StaticMemberExpression(callee)
        if callee.property.name == "setPrototypeOf"
            && matches!(&callee.object, Expression::Identifier(id) if id.name == "Object"))
        && matches!(it.arguments.as_slice(),
            [Argument::ThisExpression(_), Argument::StaticMemberExpression(given)]
                if given.property.name == "prototype"
                    && matches!(given.object, Expression::NewTarget(_)))
}

impl<'a> Visit<'a> for Finder<'_, '_, 'a> {
    fn visit_class(&mut self, it: &Class<'a>) {
        if let Some(heritage) = &it.heritage {
            self.found |= !self.is_certain(&heritage.expression);
        }
        walk::walk_class(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if let Expression::StaticMemberExpression(object) = &it.object
            && object.property.name == "prototype"
        {
            // Of what this could be, only an assignment changes anything.
            self.visit_expression(&object.object);
            return;
        }
        if it.property.name == "prototype" {
            self.found |= !self.is_builtin(&it.object);
        }
        // `Object.setPrototypeOf(Circle, Square)` has `super()` construct a `Square`.
        self.found |= matches!(&*it.property.name, "setPrototypeOf" | "__proto__");
        walk::walk_static_member_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        // `super(…)` constructs what that of a class is.
        self.found |= given_prototype(it).is_some_and(|it| self.can_be_class(it));
        if is_of_new_object(it) {
            self.visit_arguments(&it.arguments);
            return;
        }
        // This is the prototype that the instance has.
        if !gives_own_prototype(it) {
            walk::walk_call_expression(self, it);
        }
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::ComputedMemberExpression(it) = it
            && let Expression::StaticMemberExpression(object) = &it.object
            && object.property.name == "prototype"
            && self.named_writes.contains(&(self.place, it.node_id.get()))
        {
            self.visit_expression(&object.object);
            self.visit_expression(&it.expression);
            return;
        }
        if let SimpleAssignmentTarget::StaticMemberExpression(it) = it
            && it.property.name == "prototype"
        {
            // That of a class can't be replaced.
            self.visit_expression(&it.object);
            return;
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        // `const { getPrototypeOf, prototype } = Object;` as in `Object.prototype`.
        if it.init.as_ref().is_some_and(|it| self.is_builtin(it))
            && let BindingPattern::ObjectPattern(pattern) = &it.id
        {
            for it in &pattern.properties {
                self.visit_binding_pattern(&it.value);
            }
            return;
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_property_key(&mut self, it: &PropertyKey<'a>) {
        self.found |= it.is_specific_id("prototype");
        walk::walk_property_key(self, it);
    }

    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        self.found |= it.value == "prototype";
    }
}

//! Instances that the program uses as values, which are put in objects for that.
//!
//! TypeScript has no types for what is thrown, so an instance that is thrown becomes any value.
//! The object that holds it gives it back where the program finds out its class.

use oxc_ast::ast::{
    AssignmentTargetPropertyIdentifier, AssignmentTargetPropertyProperty, BindingProperty,
    Expression, PropertyKey, SimpleAssignmentTarget, StaticMemberExpression, UnaryExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::{node::NodeId, operator::UnaryOperator};
use rustc_hash::FxHashSet;

use super::{Key, Property, Slot, Ty, Walker, errors::MESSAGE};

/// What the walk through the program finds out about that.
#[derive(Debug, Default)]
pub(super) struct Boxes<'a> {
    /// The candidates whose instances are thrown.
    pub thrown: FxHashSet<usize>,
    /// The expressions whose instances are put in objects, by module.
    pub nodes: Vec<(usize, NodeId)>,
    /// The `instanceof`s of any value, with the module and the class.
    pub tests: Vec<(usize, NodeId, usize)>,
    /// The names of the properties that are read and assigned where the object can be any value.
    pub read: FxHashSet<&'a str>,
    pub assigned: FxHashSet<&'a str>,
    /// The roots of the families whose instances change once they are made.
    pub changed: FxHashSet<usize>,
    /// Those whose `message` something assigns.
    pub messages: FxHashSet<usize>,
}

/// Whether the language or its library looks for a method with this name in any value.
fn is_special(name: &str) -> bool {
    super::opened::is_symbol(name)
        || matches!(
            name,
            "toJSON" | "toString" | "toLocaleString" | "valueOf" | "then" | "next" | "return"
        )
}

impl<'a> Walker<'_, '_, 'a> {
    /// The roots of the families whose instances can be put in objects: those of what is thrown.
    /// What nothing knows of the class can't call code of it, except for the constructor.
    pub(super) fn find_boxable(&self) -> FxHashSet<usize> {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let thrown = self.narrowed.thrown.iter().map(|it| families.root(*it));
        let all = 0..candidates.len();
        let errors = all.filter(|it| candidates[*it].native.is_some());
        thrown
            .chain(errors.map(|it| families.root(it)))
            .filter(|root| {
                families.members(*root).iter().all(|it| {
                    let candidate = &candidates[*it];
                    let mut methods = candidate.methods.iter();
                    !self.dropped[*it]
                        && !self.is_opened(*it)
                        && methods.all(
                            |(key, _)| !matches!(key.property(), Key::Public(name) if is_special(name)),
                        )
                })
            })
            .collect()
    }

    pub(super) fn is_boxable(&self, class: usize) -> bool {
        class < self.context.candidates.len()
            && !self.is_opened(class)
            && self.boxable.contains(&self.context.families.root(class))
    }

    /// Whether something of this type can be an object that holds an instance.
    pub(super) fn can_be_boxed(&self, ty: Ty) -> bool {
        self.kept(ty).is_none() && (ty.is_mixed || !ty.is_closed())
    }

    /// The type of the variable that an expression reads, if that can be any value and the
    /// program found out the class.
    pub(super) fn unbox(&self, expression: NodeId, ty: Ty) -> Ty {
        if self.boxable.is_empty() || !self.can_be_boxed(ty) {
            return ty;
        }
        let here = self.here();
        let Some(facts) = here.narrowing.facts(expression) else {
            return ty;
        };
        let classes = facts.is.iter().filter_map(|it| self.class_in(*it));
        let families = &self.context.families;
        classes
            .filter(|class| self.is_boxable(*class))
            // The one that says most.
            .max_by_key(|class| families.line(*class).count())
            .map_or(ty, Ty::instance)
    }

    /// Notes that an instance is used as any value.
    pub(super) fn use_as_value(&mut self, expression: &Expression<'a>, ty: Ty) {
        match ty.class {
            Some(class) if self.is_boxable(class) => {
                if ty.only().is_some() {
                    let node = (self.module, expression.node_id());
                    self.boxes.nodes.push(node);
                    if self.constructor.is_some() {
                        self.boxes.changed.insert(self.context.families.root(class));
                    }
                } else if self.kept(ty).is_some() {
                    self.drop_class(ty.class);
                }
                // It is in an object already otherwise.
            }
            _ if ty.is_nullable_primitive() => {
                self.faced.insert((self.module, expression.node_id()));
            }
            _ => {
                self.keep_foreign(expression);
                self.escape(expression, ty);
            }
        }
    }

    pub(super) fn note_read(&mut self, it: &StaticMemberExpression<'a>) {
        if self.is_checking && self.can_be_boxed(self.ty(&it.object)) {
            self.boxes.read.insert(it.property.name.as_str());
            // Copies of a function don't make more code that doesn't know what it uses.
            if self.is_unknown_object(&it.object)
                && self.counted_uses.insert((self.module, it.span))
            {
                *self
                    .unknown_uses
                    .entry(it.property.name.as_str())
                    .or_default() += 1;
            }
        }
    }

    /// Notes an assignment to a property of what may be any value. In a method of a class
    /// whose instances aren't structs, `this` is none of those.
    pub(super) fn note_assigned(&mut self, object: &Expression<'a>, name: &'a str) {
        let is_own = self.has_own_this && matches!(object, Expression::ThisExpression(_));
        if !is_own && self.can_be_boxed(self.ty(object)) {
            self.boxes.assigned.insert(name);
        }
    }

    /// Notes that something assigns a field of an instance of `class`.
    pub(super) fn note_changed(&mut self, it: Property<'_, 'a>, class: usize) {
        let is_new =
            self.constructor.is_some() && matches!(it.object, Expression::ThisExpression(_));
        if it.key == Key::Public(MESSAGE) {
            self.boxes.messages.insert(class);
        }
        if !is_new {
            self.boxes.changed.insert(class);
        }
    }

    /// Whether nothing changes what the instances of a family show once they are made.
    pub(super) fn is_fixed(&self, root: usize) -> bool {
        let fields = 0..self.context.families.fields(root).len();
        !self.boxes.changed.contains(&root)
            && fields
                .map(|field| self.slot(Slot::Field(root, field)))
                .all(|ty| ty.class.is_none())
    }

    /// Adds what the modules that this doesn't go through do with properties, whose values can
    /// come from here without an import.
    fn look_outside(&mut self, modules: &[usize]) {
        let mut names = Names::default();
        for (place, module) in self.context.modules.iter().enumerate() {
            if !modules.contains(&place) {
                names.visit_program(module.program);
            }
        }
        self.boxes.read.extend(names.read);
        self.boxes.assigned.extend(names.assigned);
    }

    /// Drops what can't be in objects because of how the program uses any values.
    pub(super) fn check_boxed(&mut self, modules: &[usize]) {
        self.check_errors();
        if self.boxable.is_empty() {
            return;
        }
        self.look_outside(modules);
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let roots: Vec<usize> = self.boxable.iter().copied().collect();
        for root in roots {
            let members = families.members(root).iter();
            let mut methods = members.flat_map(|it| &self.context.candidates[*it].methods);
            let is_called = methods.any(|(key, _)| {
                matches!(key.property(), Key::Public(name)
                    if self.boxes.read.contains(name) || self.boxes.assigned.contains(name))
            });
            let mut members = families.members(root).iter();
            let is_error = members.all(|it| families.native(candidates, *it).is_some());
            let mut fields = families.fields(root).iter().enumerate();
            let is_used = fields.any(|(index, (key, _))| {
                let Key::Public(name) = key else {
                    return false;
                };
                // The object has only a copy of what the instance holds.
                let class = self.slot(Slot::Field(root, index)).class;
                let is_copy = class.is_some_and(|class| !self.is_boxable(class));
                // Assigning the message of an object for an error changes the instance.
                let is_noted = *name == MESSAGE && is_error;
                !is_noted && self.boxes.assigned.contains(name)
                    || is_copy && self.boxes.read.contains(name)
            });
            let converts = self.json_methods(root).is_none_or(|(it, _)| !it.is_empty());
            if is_called || is_used || converts || self.property_slots(root).is_none() {
                // One that such code can use in more ways takes its place.
                self.hand_out(Ty::instance(root));
            } else if self.constructed.iter().any(|it| families.root(*it) == root) {
                self.shown.push(root);
            }
        }
    }
}

/// The names of the properties that code reads and assigns, other than those of `this`.
#[derive(Default)]
struct Names<'a> {
    read: FxHashSet<&'a str>,
    assigned: FxHashSet<&'a str>,
}

impl<'a> Visit<'a> for Names<'a> {
    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if !matches!(it.object, Expression::ThisExpression(_)) {
            self.read.insert(it.property.name.as_str());
        }
        walk::walk_static_member_expression(self, it);
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::StaticMemberExpression(it) = it
            && !matches!(it.object, Expression::ThisExpression(_))
        {
            self.assigned.insert(it.property.name.as_str());
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::Delete
            && let Expression::StaticMemberExpression(member) = &it.argument
        {
            self.assigned.insert(member.property.name.as_str());
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        if let PropertyKey::StaticIdentifier(it) = &it.key {
            self.read.insert(it.name.as_str());
        }
        walk::walk_binding_property(self, it);
    }

    fn visit_assignment_target_property_property(
        &mut self,
        it: &AssignmentTargetPropertyProperty<'a>,
    ) {
        if let PropertyKey::StaticIdentifier(it) = &it.name {
            self.read.insert(it.name.as_str());
        }
        walk::walk_assignment_target_property_property(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.read.insert(it.binding.name.as_str());
        walk::walk_assignment_target_property_identifier(self, it);
    }
}

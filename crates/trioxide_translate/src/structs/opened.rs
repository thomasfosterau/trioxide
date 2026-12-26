//! Classes whose instances also go where any value can be.
//!
//! Code that doesn't know the class gets an object that stands for the instance, with its public
//! fields as properties and a prototype with its methods. So the class is a struct for all other
//! code. What such code could do with an instance counts as done:
//!
//! - It can call all public methods, with any arguments, and gets what they return.
//! - It reads all public fields.
//! - It assigns the public fields that have the name of a property that the program assigns to an
//!   object it knows nothing of. If the program assigns properties whose names it calculates,
//!   those are all fields.

use oxc_ast::ast::{
    CallExpression, Expression, PrivateIdentifier, SimpleAssignmentTarget, StaticMemberExpression,
    UnaryExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::operator::UnaryOperator;
use rustc_hash::FxHashSet;

use super::{Assigned, Direct, Key, ModuleContext, Property, Slot, Ty, Walker};
use crate::analysis::Type;

impl<'a> Walker<'_, '_, 'a> {
    /// The value of `expression`, of type `ty`, goes where any value can be.
    pub(super) fn escape(&mut self, expression: &Expression<'a>, ty: Ty) {
        let Some(class) = ty.class else {
            return;
        };
        if !self.open(class) {
            self.drop_class(Some(class));
        } else if self.kept(ty).is_some() {
            self.faced.insert((self.module, expression.node_id()));
        }
    }

    /// The same for a value that no expression has.
    pub(super) fn hand_out(&mut self, ty: Ty) {
        if let Some(class) = ty.class
            && !self.open(class)
        {
            self.drop_class(Some(class));
        }
    }

    /// Lets instances of a class be in any value, and returns whether that works.
    fn open(&mut self, class: usize) -> bool {
        if self.opened.contains(&class) {
            return true;
        }
        if !self.can_open(class) {
            return false;
        }
        self.opened.insert(class);
        self.has_dropped = true;
        true
    }

    fn can_open(&self, class: usize) -> bool {
        let Some(candidate) = self.context.candidates.get(class) else {
            return false;
        };
        let families = &self.context.families;
        let is_callable =
            |(key, function): &(Key<'a>, &'a oxc_ast::ast::Function<'a>)| match key.property() {
                Key::Public(name) => {
                    let direct = self.direct(self.place(class, function));
                    direct.is_some_and(|it| !it.is_coroutine()) && !is_symbol(name)
                }
                _ => true,
            };
        candidate.class.is_some()
            && candidate.extends.is_none()
            // Errors are more than objects with these properties.
            && candidate.native.is_none()
            && families.root(class) == class
            && families.members(class) == [class]
            && self.properties(class).is_some()
            && candidate.methods.iter().all(is_callable)
    }

    /// Goes through what code that doesn't know the classes could do with their instances.
    pub(super) fn expose(&mut self) {
        let opened = self.opened.iter().copied();
        let opened: Vec<usize> = opened.filter(|it| self.constructed.contains(it)).collect();
        for class in opened {
            let candidate = &self.context.candidates[class];
            let methods = candidate.methods.iter();
            let methods = methods.filter(|(key, _)| matches!(key.property(), Key::Public(_)));
            for &(_, function) in methods {
                let place = self.place(class, function);
                if !self
                    .called
                    .iter()
                    .any(|(owner, it)| self.place(*owner, it) == place)
                {
                    self.called.push((class, function));
                    self.has_changed = true;
                }
                let parameters = self.direct(place).map_or(&[][..], Direct::parameters);
                for parameter in parameters {
                    self.join(Slot::Variable((place.0, *parameter)), Ty::OTHER);
                }
                if self.is_checking {
                    self.hand_out(self.slot(Slot::Result(place)));
                }
            }
            for field in self.properties(class).unwrap_or_default() {
                let slot = Slot::Field(class, field);
                let (key, _) = self.context.families.fields(class)[field];
                if let Key::Public(name) = key
                    && let Some(ty) = self.written_names.get(name).copied()
                {
                    self.join(slot, ty);
                }
                if self.writes_any {
                    self.join(slot, Ty::OTHER);
                }
                if self.is_checking {
                    let ty = self.slot(slot);
                    self.hand_out(ty);
                    // Which of those it is isn't known.
                    let ty = if ty.is_nullish() || ty == Ty::default() {
                        Type::Any
                    } else {
                        ty.item_type()
                    };
                    self.module = candidate.module;
                    self.value(class, field, Assigned::Known(ty));
                }
            }
            let is_replaced = |name: &str| self.written_names.contains_key(name);
            let is_changed = candidate.methods.iter().any(|(key, _)| {
                matches!(*key, Key::Public(name) if is_replaced(name))
                    || matches!(key.property(), Key::Public(name) if self.deleted.contains(name))
            }) || candidate
                .fields
                .iter()
                .any(|field| matches!(field.key, Key::Public(name) if self.deleted.contains(name)));
            if self.is_checking && is_changed {
                self.drop_class(Some(class));
            }
        }
    }

    /// Notes that code uses a property of `object` as a struct's, if it isn't its own.
    pub(super) fn note_known_use(&mut self, object: &Expression<'a>) {
        let class = self.ty(object).class;
        if class != self.this {
            self.known_uses.extend(class);
        }
    }

    /// Drops open classes that gain nothing from being structs: all code that uses instances gets
    /// them as objects then, which cost more than ordinary ones.
    pub(super) fn check_opened(&mut self) {
        let opened = self.opened.iter().copied();
        let unused: Vec<usize> = opened.filter(|it| !self.known_uses.contains(it)).collect();
        for class in unused {
            self.drop_class(Some(class));
        }
    }

    /// Notes an assignment of a field, unless it is one of a constructor to its own instance.
    pub(super) fn note_reassigned(&mut self, it: Property<'_, 'a>, class: usize, field: usize) {
        let own = self.this.map(|class| &self.context.candidates[class]);
        let constructor = own.and_then(|it| it.constructor);
        let is_constructor = constructor.is_some_and(|it| Some(it.node_id.get()) == self.function);
        if !(is_constructor && matches!(it.object, Expression::ThisExpression(_))) {
            self.reassigned.insert((class, field));
        }
    }

    /// Whether code uses an object without knowing what it is.
    fn is_unknown_object(&self, object: &Expression<'a>) -> bool {
        let ty = self.ty(object);
        let is_candidate = |class| class < self.context.candidates.len();
        ty.has_others() || ty.class.is_some_and(is_candidate)
    }

    /// Something of type `ty` is assigned to `name` of an object that this doesn't know.
    pub(super) fn note_written(&mut self, name: &str, ty: Ty) {
        // Only those of classes matter, whose names live as long as the program.
        let candidates = self.context.candidates.iter();
        let mut keys = candidates.flat_map(|it| {
            let methods = it.methods.iter().map(|(key, _)| key.property());
            methods.chain(it.fields.iter().map(|field| field.key))
        });
        let known = keys.find_map(|key| match key {
            Key::Public(it) if it == name => Some(it),
            _ => None,
        });
        let Some(name) = known else {
            return;
        };
        let current = self.written_names.get(name).copied().unwrap_or_default();
        let joined = self.either(current, ty);
        if joined != current || !self.written_names.contains_key(name) {
            self.written_names.insert(name, joined);
            self.has_changed = true;
        }
    }

    fn may_write_any(&mut self) {
        self.has_changed |= !std::mem::replace(&mut self.writes_any, true);
    }

    /// Something of type `given` is assigned to `it`.
    pub(super) fn note_target(&mut self, it: &SimpleAssignmentTarget<'a>, given: Ty) {
        match it {
            SimpleAssignmentTarget::StaticMemberExpression(it)
                if self.is_unknown_object(&it.object) =>
            {
                self.note_written(&it.property.name, given);
            }
            SimpleAssignmentTarget::ComputedMemberExpression(it)
                if self.is_unknown_object(&it.object) =>
            {
                if let Expression::StringLiteral(name) = &it.expression {
                    self.note_written(name.value.as_str().unwrap_or_default(), given);
                    return;
                }
                let key = self.ty(&it.expression);
                if key != Ty::default() && !key.is_number() {
                    self.may_write_any();
                }
            }
            _ => {}
        }
    }

    /// `delete` removes a property. One that isn't named throws when it is a field.
    pub(super) fn note_deleted(&mut self, it: &Expression<'a>) {
        if let Expression::StaticMemberExpression(it) = it {
            let name = it.property.name.as_str();
            if self.is_unknown_object(&it.object) && !self.deleted.contains(name) {
                self.deleted.insert(name.to_owned());
                self.has_changed = true;
            }
        }
    }

    /// Notes a use of a function of `Object` or `Reflect` that assigns or defines properties.
    pub(super) fn note_function(&mut self, it: &StaticMemberExpression<'a>) {
        if is_writer(it)
            && matches!(&it.object, Expression::Identifier(id) if self.symbol(id).is_none())
        {
            self.may_write_any();
        }
    }

    /// Notes what modules do that this doesn't go through.
    pub(super) fn add_writes(&mut self, writes: &Writes<'a>) {
        for name in &writes.assigned {
            self.note_written(name, Ty::OTHER);
        }
        self.deleted
            .extend(writes.deleted.iter().map(|it| (*it).to_owned()));
        self.writes_any |= writes.any;
    }

    /// Whether a call is `Object.assign` with a new object as its target.
    pub(super) fn is_fresh_assign(&self, it: &CallExpression<'a>) -> bool {
        self.is_global_call(it)
            && matches!(&it.callee, Expression::StaticMemberExpression(member)
                if member.property.name == "assign"
                    && matches!(&member.object, Expression::Identifier(id) if id.name == "Object"))
            && matches!(
                it.arguments.first().and_then(|it| it.as_expression()),
                Some(Expression::ObjectExpression(_))
            )
    }

    /// Something looks for a private name in an object that this doesn't know. The object that
    /// stands for an instance has none.
    pub(super) fn checks_private(&mut self, it: &PrivateIdentifier<'a>) {
        if !self.is_checking {
            return;
        }
        let Some(id) = (self.here().private_id)(it.node_id.get()) else {
            return;
        };
        let candidates = self.context.candidates.iter().enumerate();
        let owners = candidates.filter(|(_, it)| {
            let mut methods = it.methods.iter();
            methods.any(|(key, _)| key.property() == Key::Private(id))
                || it.field(Key::Private(id)).is_some()
        });
        let owners: Vec<usize> = owners.map(|(index, _)| index).collect();
        for owner in owners {
            self.drop_class(Some(owner));
        }
    }
}

/// Whether the name of a method stands for a well-known symbol, as `structs/iterables.rs` has them.
pub(super) fn is_symbol(name: &str) -> bool {
    name.starts_with("Symbol(")
}

/// Whether this is a function of `Object` or `Reflect` that assigns or defines properties, if the
/// name stands for the global.
fn is_writer(it: &StaticMemberExpression<'_>) -> bool {
    let name = it.property.name.as_str();
    match &it.object {
        Expression::Identifier(object) if object.name == "Object" => {
            matches!(name, "assign" | "defineProperty" | "defineProperties")
        }
        Expression::Identifier(object) if object.name == "Reflect" => {
            matches!(name, "set" | "defineProperty")
        }
        _ => false,
    }
}

/// What code does with properties of whatever objects it has.
#[derive(Default)]
pub(super) struct Writes<'a> {
    assigned: FxHashSet<&'a str>,
    deleted: FxHashSet<&'a str>,
    /// It assigns some whose names it calculates.
    any: bool,
}

impl<'a> Writes<'a> {
    /// What all other modules than `inside` do. Values can get there without an import.
    pub(super) fn outside(modules: &[ModuleContext<'_, 'a>], inside: &[usize]) -> Self {
        let mut writes = Self::default();
        for (place, module) in modules.iter().enumerate() {
            if !inside.contains(&place) {
                writes.visit_program(module.program);
            }
        }
        writes
    }
}

impl<'a> Visit<'a> for Writes<'a> {
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        match it {
            SimpleAssignmentTarget::StaticMemberExpression(it) => {
                self.assigned.insert(it.property.name.as_str());
            }
            SimpleAssignmentTarget::ComputedMemberExpression(it) => match &it.expression {
                Expression::NumericLiteral(_) => {}
                Expression::StringLiteral(name) => self.assigned.extend(name.value.as_str()),
                _ => self.any = true,
            },
            _ => {}
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        self.any |= is_writer(it);
        walk::walk_static_member_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::Delete
            && let Expression::StaticMemberExpression(member) = &it.argument
        {
            self.deleted.insert(member.property.name.as_str());
        }
        walk::walk_unary_expression(self, it);
    }
}

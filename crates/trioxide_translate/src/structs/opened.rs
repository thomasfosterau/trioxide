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
//! - It gives an instance a property instead of a method with a name that the program assigns to
//!   such an object. Code that knows the class then looks for that before it calls the method.

use oxc_ast::ast::{
    CallExpression, Expression, Function, ObjectPropertyKind, PrivateFieldExpression,
    PrivateIdentifier, PropertyKey, SimpleAssignmentTarget, StaticMemberExpression,
    UnaryExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::UnaryOperator;
use rustc_hash::FxHashSet;

use super::{Assigned, Context, Direct, Key, Kinds, Property, Shown, Slot, Ty, Walker};
use crate::analysis::Type;

/// How many steps `js::Late` has room for.
const LATE_STEPS: usize = 16;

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

    /// Whether instances of a class can be in any value.
    pub(super) fn is_opened(&self, class: usize) -> bool {
        self.opened.contains(&self.context.families.root(class))
    }

    /// Lets instances of a class and those that share its struct be in any value, and returns
    /// whether that works.
    pub(super) fn open(&mut self, class: usize) -> bool {
        if self.is_opened(class) {
            return true;
        }
        if class >= self.context.candidates.len() {
            return false;
        }
        let root = self.context.families.root(class);
        if !self.can_open(root) {
            return false;
        }
        self.opened.insert(root);
        self.has_dropped = true;
        true
    }

    fn can_open(&self, root: usize) -> bool {
        let is_callable = |class: usize, key: Key<'_>, function| match key.property() {
            Key::Public(_) => self.direct(self.place(class, function)).is_some(),
            _ => true,
        };
        self.can_show_fields(root)
            && self.context.families.members(root).iter().all(|&class| {
                let candidate = &self.context.candidates[class];
                let mut methods = candidate.methods.iter();
                // Errors are more than objects with these properties.
                candidate.native.is_none()
                    && methods.all(|(key, function)| is_callable(class, *key, function))
            })
    }

    /// The public fields of the instances of exactly `class`, and when they get them.
    pub(super) fn shown(&self, class: usize) -> Option<Vec<Shown>> {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let root = families.root(class);
        // What stands for what classes have in common has no fields, and is no class.
        let line = families
            .line(class)
            .filter(|it| candidates[*it].class.is_some());
        let mut line: Vec<usize> = line.collect();
        line.reverse();
        let mut all: Vec<Shown> = Vec::new();
        for (above, candidate) in line.into_iter().map(|it| &candidates[it]).enumerate() {
            for field in &candidate.fields {
                let (Key::Public(name) | Key::Bound(name)) = field.key else {
                    continue;
                };
                if !name.is_ascii() {
                    return None;
                }
                let is_there = field.is_definite || field.is_declared && candidate.is_hidden;
                let given = Shown {
                    field: families.slot(root, field.key)?,
                    class: is_there.then_some(above),
                    is_bound: matches!(field.key, Key::Bound(_)),
                };
                match all.iter().find(|it| it.field == given.field) {
                    Some(other) if other.class.is_some() != is_there => return None,
                    Some(_) => {}
                    None => all.push(given),
                }
            }
        }
        Some(all)
    }

    /// Whether objects that stand for the instances of a family can show which fields those have.
    fn can_show_fields(&self, root: usize) -> bool {
        let members = self.context.families.members(root).iter();
        let given: Option<Vec<_>> = members.map(|class| self.shown(*class)).collect();
        let Some(given) = given else {
            return false;
        };
        let late: Vec<usize> = given
            .iter()
            .flatten()
            .filter(|it| it.class.is_none())
            .map(|it| it.field)
            .collect();
        // What `js::Late` has room for. An assignment is also noted for instances of a class that
        // always has the field, if another class of the family doesn't.
        let has_room = |given: &Vec<Shown>| {
            let above = given.iter().filter_map(|it| it.class).max().unwrap_or(0);
            let noted = given.iter().filter(|it| late.contains(&it.field)).count();
            noted + above <= LATE_STEPS
        };
        late.is_empty() || late.iter().all(|it| *it < 0x7F) && given.iter().all(has_room)
    }

    /// Whether instances of a family only get some of their public fields at some time.
    fn has_late_fields(&self, root: usize) -> bool {
        let mut members = self.context.families.members(root).iter();
        members.any(|class| {
            let given = self.shown(*class).unwrap_or_default();
            given.iter().any(|it| it.class.is_none())
        })
    }

    /// The public methods, getters and setters that instances of a family can have.
    pub(super) fn public_methods(&self, root: usize) -> Vec<(usize, &'a Function<'a>)> {
        let members = self.context.families.members(root).iter();
        let used = members.filter(|it| self.used.contains(it));
        used.flat_map(|class| {
            let methods = self.context.candidates[*class].methods.iter();
            let methods = methods.filter(|(key, _)| matches!(key.property(), Key::Public(_)));
            methods.map(|(_, function)| (*class, *function))
        })
        .collect()
    }

    /// Goes through what code that doesn't know the classes could do with their instances.
    pub(super) fn expose(&mut self) {
        let is_made = |root: &usize| {
            let mut members = self.context.families.members(*root).iter();
            members.any(|it| self.constructed.contains(it))
        };
        let opened: Vec<usize> = self.opened.iter().copied().filter(is_made).collect();
        for root in opened {
            for (class, function) in self.public_methods(root) {
                self.expose_method(class, function);
            }
            let members = self.context.families.members(root).iter().copied();
            let used: Vec<usize> = members.filter(|it| self.used.contains(it)).collect();
            for class in used {
                self.expose_fields(root, class);
                if self.is_checking && self.may_delete(class) {
                    self.drop_class(Some(root));
                }
            }
        }
    }

    fn expose_method(&mut self, class: usize, function: &'a Function<'a>) {
        let place = self.place(class, function);
        let mut called = self.called.iter();
        if !called.any(|(owner, it)| self.place(*owner, it) == place) {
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

    fn expose_fields(&mut self, root: usize, class: usize) {
        let shown = self.shown(class).unwrap_or_default();
        let is_vouched_for = self.is_vouched_for(class);
        for Shown { field, .. } in shown.into_iter().filter(|it| !it.is_bound) {
            let slot = Slot::Field(root, field);
            let (key, _) = self.context.families.fields(root)[field];
            if !is_vouched_for
                && let Key::Public(name) = key
                && let Some(ty) = self.written_names.get(name).copied()
            {
                self.join(slot, ty);
            }
            if self.writes_any && !is_vouched_for {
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
                self.module = self.context.candidates[class].module;
                self.value(root, field, Assigned::Known(ty));
            }
        }
    }

    /// See [`ModuleContext::vouches`].
    fn is_vouched_for(&self, class: usize) -> bool {
        self.context.modules[self.context.candidates[class].module].vouches
    }

    /// Whether code that doesn't know a class may give an instance a property that takes the place
    /// of a method. Then only the object that stands for the instance knows what a call runs.
    pub(super) fn may_replace(&self, class: usize, key: Key<'_>) -> bool {
        matches!(key, Key::Public(name) if self.written_names.contains_key(name))
            && self.is_opened(class)
            && !self.is_vouched_for(class)
    }

    /// The names of all methods of an instance for which that holds.
    pub(super) fn replaceable(&self, class: usize) -> Vec<String> {
        let mut names = Vec::new();
        for of in self.context.families.line(class) {
            for (key, _) in &self.context.candidates[of].methods {
                if let Key::Public(name) = *key
                    && self.may_replace(class, *key)
                    && !names.iter().any(|it| it == name)
                {
                    names.push(name.to_owned());
                }
            }
        }
        names
    }

    /// Whether code that doesn't know a class may delete a field of it.
    fn may_delete(&self, class: usize) -> bool {
        let mut fields = self.context.candidates[class].fields.iter();
        !self.is_vouched_for(class)
            && fields.any(|it| matches!(it.key, Key::Public(name) if self.deleted.contains(name)))
    }

    /// Notes that code uses a property of `object` as a struct's, if it isn't its own.
    pub(super) fn note_known_use(&mut self, object: &Expression<'a>) {
        let class = self.ty(object).class;
        if class != self.this && !matches!(object, Expression::Super(_)) {
            self.known_uses
                .extend(class.map(|it| self.context.families.root(it)));
        }
    }

    /// Drops open classes that can't be structs, or gain nothing from it: all code that uses instances gets
    /// them as objects then, which cost more than ordinary ones.
    pub(super) fn check_opened(&mut self) {
        let is_unused = |root: &usize| !self.known_uses.contains(root);
        let opened = self.opened.iter().copied();
        let given_up: Vec<usize> = opened
            .filter(|it| is_unused(it) || self.is_frozen_but_assigned(*it))
            .collect();
        for class in given_up {
            self.drop_class(Some(class));
        }
    }

    /// Whether the program makes fields of instances read-only and also assigns to some. A
    /// struct's field can't throw then.
    fn is_frozen_but_assigned(&self, root: usize) -> bool {
        self.frozen.contains(&root)
            && (self.has_late_fields(root)
                || self.reassigned.iter().any(|(class, _)| *class == root))
    }

    /// Notes a call that can make fields of an instance read-only.
    pub(super) fn note_frozen(&mut self, it: &CallExpression<'a>) {
        if self.is_checking
            && self.is_global_call(it)
            && let Expression::StaticMemberExpression(member) = &it.callee
            && matches!(
                member.property.name.as_str(),
                "freeze" | "defineProperty" | "defineProperties" | "seal" | "preventExtensions"
            )
            && let Some(object) = it.arguments.first().and_then(|it| it.as_expression())
            && let Some(class) = self.ty(object).class
            && class < self.context.candidates.len()
        {
            let root = self.context.families.root(class);
            let is_read_only =
                !matches!(member.property.name.as_str(), "seal" | "preventExtensions");
            if is_read_only || self.has_late_fields(root) {
                self.frozen.insert(root);
            }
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
        if self.is_checking {
            self.check_has(it);
        }
    }

    /// An assignment may give an instance a field that its class doesn't have, but one that
    /// extends it does. Where a class only assigns the field, one that it extends may have declared
    /// it, and TypeScript left that out.
    fn check_has(&mut self, it: Property<'_, 'a>) {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let (Some(class), Key::Public(name)) = (self.ty(it.object).only(), it.key) else {
            return;
        };
        if class >= candidates.len() {
            return;
        }
        let facts = self.here().narrowing.facts(it.object.node_id());
        let is_possible = |made: usize| {
            let is = |other: usize| families.line(made).any(|it| it == other);
            is(class)
                && facts.is_none_or(|facts| {
                    let mut others = facts.is.iter().filter_map(|it| self.class_in(*it));
                    others.all(is) && !facts.not.iter().any(|not| self.is_always(made, *not))
                })
        };
        let has_field = |class: usize| candidates[class].field(it.key).is_some();
        let lacks = |made: usize| !families.line(made).any(has_field) && is_possible(made);
        if !self.constructed.iter().any(|it| lacks(*it)) {
            return;
        }
        if self.can_grow(class, name) {
            self.grow(class, name);
        } else if self.constructed.contains(&class) && lacks(class) {
            self.drop_class(Some(class));
        }
    }

    /// Whether code uses an object without knowing what it is.
    fn is_unknown_object(&self, object: &Expression<'a>) -> bool {
        let ty = self.ty(object);
        let is_candidate = |class| class < self.context.candidates.len();
        ty.others.has(Kinds::FACE) || ty.class.is_some_and(is_candidate)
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

    /// Whether an assignment can't be one of a member of a class.
    fn is_named_write(&self, target: NodeId) -> bool {
        self.context
            .named_writes
            .targets
            .contains(&(self.module, target))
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
                if self.is_unknown_object(&it.object) && !self.is_named_write(it.node_id.get()) =>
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

    /// Notes the properties that a call of a function of `Object` or `Reflect` gives an object, if
    /// it names them.
    pub(super) fn note_given(&mut self, it: &CallExpression<'a>) {
        let object = it.arguments.first().and_then(|it| it.as_expression());
        if self.is_global_call(it) && object.is_some_and(|it| self.is_unknown_object(it)) {
            for name in given_names(it) {
                self.note_written(name, Ty::OTHER);
            }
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

    /// Whether this is a private field that the program calls, of an instance that it knows. The
    /// call gets the object that stands for the instance, but not the field from there.
    pub(super) fn is_field_of_opened(&self, it: &PrivateFieldExpression<'a>) -> bool {
        let ty = self.ty(&it.object);
        ty.only().is_some_and(|class| !self.is_boxable(class))
            && !ty.undefined
            && !ty.null
            && self.private(it).is_some_and(|it| self.field(it).is_some())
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

/// The names of the properties that such a function gives its first argument, where the call has
/// them: `Object.assign(it, { name })`, `Object.defineProperty(it, 'name', …)`.
fn given_names<'a>(it: &CallExpression<'a>) -> Vec<&'a str> {
    let Expression::StaticMemberExpression(function) = &it.callee else {
        return Vec::new();
    };
    if !is_writer(function) {
        return Vec::new();
    }
    let others = it.arguments.iter().skip(1);
    let mut others = others.filter_map(|it| it.as_expression());
    let mut names = Vec::new();
    match function.property.name.as_str() {
        "assign" | "defineProperties" => {
            for object in others {
                if let Expression::ObjectExpression(it) = object {
                    let keys = it.properties.iter().filter_map(|it| match it {
                        ObjectPropertyKind::ObjectProperty(it) => Some(&it.key),
                        ObjectPropertyKind::MethodProperty(it) => Some(&it.key),
                        ObjectPropertyKind::SpreadProperty(_) => None,
                    });
                    let keys = keys.filter_map(|it| match it {
                        PropertyKey::StaticIdentifier(key) => Some(key.name.as_str()),
                        PropertyKey::StringLiteral(key) => key.value.as_str(),
                        _ => None,
                    });
                    names.extend(keys);
                }
            }
        }
        _ => {
            if let Some(Expression::StringLiteral(name)) = others.next() {
                names.extend(name.value.as_str());
            }
        }
    }
    names
}

/// What code does with properties of whatever objects it has.
#[derive(Default)]
pub(super) struct Writes<'a> {
    /// Assignments in the module that this is at which can't be ones of a member.
    named: FxHashSet<NodeId>,
    assigned: FxHashSet<&'a str>,
    deleted: FxHashSet<&'a str>,
    /// It assigns some whose names it calculates.
    any: bool,
}

impl<'a> Writes<'a> {
    /// What all other modules than `inside` do. Values can get there without an import. The
    /// implementations of Node's modules only assign properties of a program's instances if they
    /// are documented to, so a value that doesn't fit there is left for the field itself to find.
    pub(super) fn outside(context: &Context<'_, 'a>, inside: &[usize]) -> Self {
        let modules = &context.modules;
        let mut writes = Self::default();
        let is_own = inside.iter().any(|it| modules[*it].is_library);
        for (place, module) in modules.iter().enumerate() {
            if !inside.contains(&place) && (is_own || !module.is_library) {
                let named = context.named_writes.targets.iter();
                let named = named.filter(|(module, _)| *module == place);
                writes.named = named.map(|(_, node)| *node).collect();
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
            SimpleAssignmentTarget::ComputedMemberExpression(it)
                if self.named.contains(&it.node_id.get()) => {}
            SimpleAssignmentTarget::ComputedMemberExpression(it) => match &it.expression {
                Expression::NumericLiteral(_) => {}
                Expression::StringLiteral(name) => self.assigned.extend(name.value.as_str()),
                _ => self.any = true,
            },
            _ => {}
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.assigned.extend(given_names(it));
        walk::walk_call_expression(self, it);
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

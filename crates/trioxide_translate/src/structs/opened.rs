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
//!   those are all fields, unless its types say that they aren't: see `dictionary_writes.rs`.
//! - It gives an instance a property instead of a method with a name that the program assigns to
//!   such an object. Code that knows the class then looks for that before it calls the method.
//!   Names that only ever get instances or new objects don't count: those are for other objects,
//!   with a field of that name. Should one go to such an instance after all, assigning it throws.
//!
//! The same goes for objects that literals make, as long as each literal says for good which
//! properties its objects have, and for lists: see `structs/lists.rs`. As they cost more than
//! ordinary objects where only unknown code uses them, those that go there right from their literal
//! stay ordinary ones.

use std::collections::BTreeSet;

use oxc_ast::ast::{
    Argument, AssignmentExpression, AssignmentTarget, CallExpression, ComputedMemberExpression,
    Expression, Function, ObjectPropertyKind, PrivateFieldExpression, PrivateIdentifier,
    PropertyKey, SimpleAssignmentTarget, StaticMemberExpression, UnaryExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_span::Span;
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::UnaryOperator;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

use trioxide_types::Written;

use super::{
    Assigned, Context, Direct, Form, Key, Kinds, Property, Shown, Slot, Ty, Walker,
    dictionary_writes::Dictionaries, lists::UnknownLists,
};
use crate::analysis::Type;

/// How many steps each word of a `js::Late` has room for.
pub(super) const ROOM: usize = 16;

/// How many steps are worth it. An object that stands for an instance has to be told each.
const LATE_STEPS: usize = 4 * ROOM;

/// How many uses by code that doesn't know a class never matter.
const FEW_USES: f64 = 24.0;

/// How many times more of these than of others there have to be.
const FOREIGN_SHARE: f64 = 1.5;

impl<'a> Walker<'_, '_, 'a> {
    /// The value of `expression`, of type `ty`, goes where any value can be.
    pub(super) fn escape(&mut self, expression: &Expression<'a>, ty: Ty) {
        let Some(class) = ty.class else {
            return;
        };
        if self.drop_new(expression) {
            return;
        }
        if !self.is_opened(class) && self.is_idle(expression) {
            self.idle.values.push(class);
            return;
        }
        if !self.let_out(class) {
            return;
        }
        if self.claimed(expression, self.own_ty(expression)).is_some() {
            // The object that it is already will do.
            self.unneeded.insert((self.module, expression.node_id()));
        } else if self.kept(ty).is_some() {
            self.faced.insert((self.module, expression.node_id()));
        }
    }

    /// Has the instances of a class or kind be objects for other code, or drops it.
    pub(super) fn let_out(&mut self, class: usize) -> bool {
        self.note_loose(class);
        let is_open = self.open(class);
        if !is_open {
            self.drop_class(Some(class));
        }
        is_open
    }

    /// If this is an object literal or a function expression, has it make an object. Others of its
    /// kind don't have to: what they are used for doesn't change if this one is any value.
    fn drop_new(&mut self, expression: &Expression<'a>) -> bool {
        let it = expression.get_inner_expression();
        let is_new = matches!(
            it,
            Expression::ArrayExpression(_)
                | Expression::ArrowFunctionExpression(_)
                | Expression::FunctionExpression(_)
                | Expression::ObjectExpression(_)
        );
        let place = (self.module, it.node_id());
        let Some(literal) = self.literals.by_node.get(&place).filter(|_| is_new) else {
            return false;
        };
        let literal = literal + self.context.candidates.len();
        if self.is_idle(expression) {
            self.idle.new.push(literal);
            return true;
        }
        self.has_dropped |= !std::mem::replace(&mut self.dropped[literal], true);
        true
    }

    /// The same for a value that no expression has.
    pub(super) fn hand_out(&mut self, ty: Ty) {
        if let Some(class) = ty.class {
            self.note_loose(class);
        }
        self.reveal(ty);
    }

    fn note_loose(&mut self, class: usize) {
        if self.form(class) == Form::Function {
            self.loose.insert(class);
        }
    }

    /// The same for the value of a property of an object that untyped code gets.
    fn reveal(&mut self, ty: Ty) {
        if let Some(class) = ty.class
            && !self.open(class)
        {
            self.drop_class(Some(class));
        }
    }

    /// Whether instances of a class can be in any value.
    pub(super) fn is_opened(&self, class: usize) -> bool {
        if class < self.context.candidates.len() {
            return self.opened.contains(&self.context.families.root(class));
        }
        let mut literals = self.opened.range(self.context.candidates.len()..);
        // Kinds can have become the same since.
        literals.any(|it| self.kind(*it) == self.kind(class)) && self.can_open_literal(class)
    }

    pub(super) fn can_open_literal(&self, literal: usize) -> bool {
        match self.form(literal) {
            Form::Object | Form::Function => true,
            Form::List => self.can_open_list(literal),
            _ => false,
        }
    }

    /// The kinds of object literals and functions whose objects can be in any value.
    fn opened_literals(&self) -> BTreeSet<usize> {
        let literals = self.opened.range(self.context.candidates.len()..);
        let kinds = literals.map(|it| self.kind(*it));
        // Code that never runs makes none.
        let is_made =
            |it: &usize| !self.dropped[*it] && (!self.is_checking || self.evaluated.contains(it));
        kinds
            .filter(|it| self.can_open_literal(*it) && is_made(it))
            .collect()
    }

    /// Lets instances of a class and those that share its struct be in any value, and returns
    /// whether that works.
    pub(super) fn open(&mut self, class: usize) -> bool {
        if self.is_opened(class) {
            return true;
        }
        let is_literal = class >= self.context.candidates.len();
        let root = self.context.families.root(class);
        let can_open = if is_literal {
            self.can_open_literal(class)
        } else {
            self.can_open(root)
        };
        if !can_open {
            return false;
        }
        self.opened
            .insert(if is_literal { self.kind(class) } else { root });
        self.has_dropped = true;
        true
    }

    fn can_open(&self, root: usize) -> bool {
        let is_callable = |class: usize, key: Key<'_>, function| match key.property() {
            Key::Public(_) => self.direct(self.place(class, function)).is_some(),
            _ => true,
        };
        // Methods need an instance as `this`, which an object with the same prototype isn't.
        let has_methods = |class: &usize| {
            let mut methods = self.context.candidates[*class].methods.iter();
            methods.any(|(key, _)| matches!(key.property(), Key::Public(_)))
        };
        let mut members = self.context.families.members(root).iter();
        let is_cloned = self.context.changes.clones && members.any(has_methods);
        self.can_show_fields(root)
            && !is_cloned
            && self.context.families.members(root).iter().all(|&class| {
                let candidate = &self.context.candidates[class];
                let mut methods = candidate.methods.iter();
                // Errors are more than objects with these properties.
                candidate.native.is_none()
                    && candidate.keeps.is_none()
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
                let is_there = field.is_definite || field.is_present;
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
        if root >= self.context.candidates.len() {
            return self.late_property(root).is_some();
        }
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
        let classes = self.opened.range(..self.context.candidates.len());
        let opened: Vec<usize> = classes.copied().filter(is_made).collect();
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
        for kind in self.opened_literals() {
            match self.form(kind) {
                Form::Function => self.expose_function(kind),
                Form::List => self.expose_list(kind),
                _ => self.expose_literal(kind),
            }
        }
    }

    /// The same for the properties of objects that literals make.
    fn expose_literal(&mut self, kind: usize) {
        let is_adopting = self.is_adopting(kind);
        let is_any_written = self.may_be_one(kind, self.writes_any);
        for name in self.names(kind).unwrap_or_default() {
            let slot = Slot::Field(kind, name);
            let written = self.written_names.get(self.literals.names[name]).copied();
            let written = if is_any_written {
                Some(Ty::OTHER)
            } else {
                written
            };
            if is_adopting {
                // Others can have other texts, say, than any object of the literal.
                let given = match self.slot(slot) {
                    _ if self.is_replaced(name) => Ty::OTHER,
                    ty => ty.primitives(),
                };
                self.join(slot, given);
            }
            let written = written.or_else(|| {
                let is_by_library = self.library_names.contains(self.literals.names[name]);
                is_by_library.then(|| self.slot(slot).assignable())
            });
            if let Some(ty) = written {
                self.join(slot, ty);
                self.has_changed |= self.changed.insert((kind, name));
                self.assigned.insert((kind, name, None));
            }
            if self.is_checking {
                let ty = self.slot(slot);
                self.reveal(ty);
                if written.is_some() || is_adopting {
                    self.module = self.literals.modules[kind - self.context.candidates.len()];
                    self.value(kind, name, Assigned::Known(any_of(ty)));
                }
            }
        }
    }

    /// The one property that code gives objects of an opened kind which their literal didn't, if the
    /// property is never `undefined`.
    pub(super) fn late_property(&self, kind: usize) -> Option<usize> {
        if !self.is_opened(kind) {
            return None;
        }
        let is_it =
            |(of, other): &(usize, usize), name: usize| *other == name && self.kind(*of) == kind;
        let made = self.objects.iter().filter(|it| self.kind(it.kind) == kind);
        let made: Vec<_> = made.collect();
        let is_late = |name: &usize| {
            let mut lacking = made.iter().filter(|it| !it.names.contains(name));
            lacking.any(|it| self.may_get(it, *name))
        };
        let all = self.names(kind)?;
        // `js::Late` has no room for the numbers of more.
        if all.len() >= 0x7F {
            return None;
        }
        let names: Vec<usize> = all.into_iter().filter(is_late).collect();
        match names[..] {
            [name] if !self.undefined.iter().any(|it| is_it(it, name)) => Some(name),
            _ => None,
        }
    }

    /// Whether the properties of a kind of object that literals make are known for good, and other
    /// code can't remove any of them or give an object one that only others of the kind have.
    fn has_fixed_properties(&self, kind: usize) -> bool {
        let Some(names) = self.names(kind) else {
            return false;
        };
        let is_any_written = self.may_be_one(kind, self.writes_any);
        let is_searched = self.searched.iter().any(|it| self.kind(it.2) == kind);
        let is_plain = |&name: &usize| {
            let text = self.literals.names[name];
            let is_lacked = self.slot(Slot::Lacks(kind, name)) != Ty::default();
            // Numbers come first, in their own order.
            let is_number = text.starts_with(|first: char| first.is_ascii_digit());
            let is_written = is_any_written || self.written_names.contains_key(text);
            let is_added = is_lacked && is_written;
            !is_number && !is_added && !self.deleted.contains(text)
        };
        let late = self.late_property(kind);
        let first: Vec<usize> = names
            .iter()
            .copied()
            .filter(|it| Some(*it) != late)
            .collect();
        !self.may_be_one(kind, self.deletes_any)
            && !is_searched
            && names.iter().all(is_plain)
            && self.has_shapes(kind, &first)
    }

    fn expose_method(&mut self, class: usize, function: &'a Function<'a>) {
        let place = self.place(class, function);
        let mut called = self.called.iter();
        if !called.any(|(owner, it)| self.place(*owner, it) == place) {
            self.called.push((class, function));
            self.has_changed = true;
        }
        let parameters = self.direct(place).map_or(&[][..], Direct::parameters);
        let rest = self.direct(place).and_then(Direct::made_rest);
        if let Some(list) = rest.and_then(|it| self.made_in(place.0, it.list)) {
            self.join(Slot::Element(list), Ty::OTHER);
        }
        for parameter in parameters {
            self.join(Slot::Variable((place.0, *parameter)), Ty::OTHER);
        }
        if self.is_checking {
            self.hand_out(self.slot(Slot::Result(place)));
        }
    }

    fn expose_fields(&mut self, root: usize, class: usize) {
        let shown = self.shown(class).unwrap_or_default();
        let is_any_written = self.may_be_one(root, self.writes_any);
        for Shown { field, .. } in shown.into_iter().filter(|it| !it.is_bound) {
            let slot = Slot::Field(root, field);
            let (key, _) = self.context.families.fields(root)[field];
            if let Key::Public(name) = key
                && let Some(ty) = self.written_names.get(name).copied()
            {
                self.join(slot, ty);
            }
            if is_any_written {
                self.join(slot, Ty::OTHER);
            }
            if self.is_checking {
                let ty = self.slot(slot);
                self.hand_out(ty);
                self.module = self.context.candidates[class].module;
                self.value(root, field, Assigned::Known(any_of(ty)));
            }
        }
    }

    /// Whether code that doesn't know a class may give an instance a property that takes the place
    /// of a method. Then only the object that stands for the instance knows what a call runs.
    pub(super) fn may_replace(&self, class: usize, key: Key<'_>) -> bool {
        let Key::Public(name) = key else {
            return false;
        };
        self.replacing_names.contains(name) && self.is_opened(class)
    }

    /// Whether code can give an object something of a type instead of a method, or to have none.
    /// An instance of a class or an object that a literal makes is meant for some other object that
    /// has a field with that name.
    fn may_stand_for_method(&self, given: Ty) -> bool {
        let is_object = given
            .only()
            .is_some_and(|kind| self.form(kind) != Form::Function);
        given != Ty::default() && (given.undefined || given.null || !is_object)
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
        fields.any(|it| matches!(it.key, Key::Public(name) if self.deleted.contains(name)))
    }

    /// Notes that code uses a property of `object` as a struct's, if it isn't its own.
    pub(super) fn note_known_use(&mut self, object: &Expression<'a>) {
        let class = self.ty(object).class;
        if class != self.this
            && !matches!(object, Expression::Super(_))
            && let Some(class) = class
        {
            self.note_known_kind(self.context.families.root(class));
        }
    }

    /// The same for a kind of function that code calls.
    pub(super) fn note_known_kind(&mut self, kind: usize) {
        let count = self.known_uses.entry(self.kind(kind)).or_default();
        *count += u32::from(self.is_checking);
    }

    /// Drops open classes that can't be structs, or gain nothing from it: all code that uses instances gets
    /// them as objects then, which cost more than ordinary ones.
    pub(super) fn check_opened(&mut self) {
        let owners = self.owners();
        let is_unused = |root: &usize| !self.known_uses.contains_key(root);
        let is_given_up = |it: &usize| {
            is_unused(it) || self.is_frozen_but_assigned(*it) || self.may_miss_copied(*it)
        };
        let first = self.context.candidates.len();
        let is_given_up_class =
            |it: &usize| is_given_up(it) || self.is_mostly_foreign(*it, &owners);
        let classes = self.opened.range(..first).copied();
        let classes = classes.filter(is_given_up_class);
        let literals = self.opened_literals().into_iter();
        let can_stay = |kind: usize| match self.form(kind) {
            Form::Function => self.has_known_receiver(kind),
            Form::List => self.can_list_stay(kind),
            _ => self.has_fixed_properties(kind),
        };
        let literals = literals.filter(|it| is_given_up(it) || !can_stay(*it));
        let given_up: Vec<usize> = classes.chain(literals).collect();
        for class in given_up {
            self.drop_class(Some(class));
        }
    }

    /// How many classes and object literals have a property of each name.
    fn owners(&self) -> FxHashMap<&'a str, u32> {
        let mut owners = FxHashMap::default();
        for class in &self.context.candidates {
            for field in &class.fields {
                if let Key::Public(name) = field.key {
                    *owners.entry(name).or_default() += 1;
                }
            }
        }
        for name in self.records.borrow().iter().flatten().flatten() {
            *owners.entry(self.literals.names[*name]).or_default() += 1;
        }
        owners
    }

    /// About how many places read fields of a kind without knowing what the object is. Those that
    /// read a property that others have too count for each in part.
    fn foreign_uses(&self, kind: usize, owners: &FxHashMap<&'a str, u32>) -> f64 {
        let fields = self.context.families.fields(kind).iter();
        let uses = fields.filter_map(|(key, _)| match key {
            // Most of these are of arrays, strings and functions.
            Key::Public("length" | "size" | "name") => None,
            Key::Public(name) => {
                let count = f64::from(*self.unknown_uses.get(name)?);
                Some(count / f64::from(owners.get(name).copied().unwrap_or(1)))
            }
            _ => None,
        });
        uses.sum()
    }

    /// Whether so much more code uses instances without knowing what they are than knowing it, that
    /// they are better objects: such code gets those faster than a struct's face.
    fn is_mostly_foreign(&self, kind: usize, owners: &FxHashMap<&'a str, u32>) -> bool {
        let known = self.known_uses.get(&kind).copied().unwrap_or(0);
        let foreign = self.foreign_uses(kind, owners);
        foreign > FEW_USES && foreign > FOREIGN_SHARE * f64::from(known)
    }

    /// Whether code copies the properties that a kind is known to have, while code that doesn't
    /// know it may have added others.
    fn may_miss_copied(&self, kind: usize) -> bool {
        let families = &self.context.families;
        let root_of = |it: usize| self.kind(families.root(it));
        let is_known = |name: &str| match self.names(kind) {
            Some(names) => names.iter().any(|it| self.literals.names[*it] == name),
            None => families
                .fields(kind)
                .iter()
                .any(|(key, _)| matches!(key, Key::Public(it) if *it == name)),
        };
        self.copied.iter().any(|it| root_of(*it) == kind)
            && (self.may_be_one(kind, self.writes_any)
                || self.writes_others
                || self.written_names.keys().any(|it| !is_known(it)))
    }

    /// Whether the program makes fields of instances read-only and also assigns to some. A
    /// struct's field can't throw then.
    fn is_frozen_but_assigned(&self, root: usize) -> bool {
        let mut reassigned = self.reassigned.iter();
        self.frozen.contains(&root)
            && (self.has_late_fields(root)
                || reassigned.any(|(class, _)| self.kind(*class) == root))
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
            && self.note_restricted(&member.property.name, object)
            && let Some(class) = self.ty(object).class
        {
            let root = self.kind(self.context.families.root(class));
            let is_read_only =
                !matches!(member.property.name.as_str(), "seal" | "preventExtensions");
            if is_read_only || self.has_late_fields(root) {
                self.frozen.insert(root);
            }
        }
    }

    /// Notes a call of `setPrototypeOf` with an object that a literal made. A property that only others of
    /// its kind have can come from the prototype then.
    pub(super) fn note_prototype(&mut self, it: &CallExpression<'a>) {
        if self.is_checking
            && self.is_global_call(it)
            && let Expression::StaticMemberExpression(member) = &it.callee
            && member.property.name == "setPrototypeOf"
            && let Some(object) = it.arguments.first().and_then(|it| it.as_expression())
            && let Some(kind) = self.ty(object).class
            && self.form(kind) == Form::Object
        {
            self.drop_class(Some(kind));
        }
    }

    /// Notes a call like `mock.method(object, 'name')`, which can give an object properties that a
    /// struct can't have.
    pub(super) fn note_mocked(&mut self, it: &CallExpression<'a>) {
        if self.is_checking
            && self.context.has_mocks
            && let Expression::StaticMemberExpression(member) = &it.callee
            && matches!(
                member.property.name.as_str(),
                "getter" | "method" | "property" | "setter"
            )
            && let Some(object) = it.arguments.first().and_then(|it| it.as_expression())
        {
            self.drop_class(self.ty(object).class);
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

    /// Whether code uses an object without knowing what it is. In a method of a class whose
    /// instances aren't structs, `this` is none that is one for other code.
    pub(super) fn is_unknown_object(&self, object: &Expression<'a>) -> bool {
        if self.has_own_this && matches!(object, Expression::ThisExpression(_)) {
            return false;
        }
        let ty = self.ty(object);
        let is_object = |class| matches!(self.form(class), Form::Class | Form::Object);
        ty.others.has(Kinds::FACE) || ty.class.is_some_and(is_object)
    }

    /// Something of type `ty` is assigned to `name` of an object that this doesn't know.
    pub(super) fn note_written(&mut self, name: &str, ty: Ty) {
        let may_replace = self.may_stand_for_method(ty);
        self.note_write(name, ty, may_replace);
    }

    /// The same, with whether that can stand for a method.
    fn note_write(&mut self, name: &str, ty: Ty, may_replace: bool) {
        // Only those of classes and literals matter, whose names live as long as the program.
        let known = self.context.names.get(name).copied();
        let literal = || self.literals.by_name.get_key_value(name).map(|(it, _)| *it);
        let known = known.or_else(literal);
        let Some(name) = known else {
            self.writes_others = true;
            return;
        };
        let current = self.written_names.get(name).copied().unwrap_or_default();
        let before = self.met.borrow().len();
        let joined = self.either(current, ty);
        // An object is also unknown for as long as the classes that it can be of aren't one family
        // yet. So those that meet elsewhere come first.
        let met = self.met.get_mut().split_off(before);
        self.met_in_unknown.extend(met);
        if joined != current || !self.written_names.contains_key(name) {
            self.written_names.insert(name, joined);
            self.has_changed = true;
        }
        self.has_changed |= may_replace && self.replacing_names.insert(name);
    }

    fn may_write_any(&mut self) {
        self.has_changed |= self.writes_any.add(Dictionaries::any());
    }

    /// What `object[key]` can stand for by the program's types, if they say it.
    pub(super) fn reached(&self, it: &ComputedMemberExpression<'a>) -> Option<&Written> {
        self.here().written.get(&it.span)
    }

    /// The dictionaries that `object[key]` can stand for a property of by the program's types, if
    /// it is assigned or deleted.
    pub(super) fn dictionary(&self, it: &ComputedMemberExpression<'a>) -> Option<Dictionaries> {
        match self.reached(it)? {
            Written::Dictionary(sorts) => Some(Dictionaries::of(*sorts)),
            Written::Named(_) | Written::Numbered => None,
        }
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
        self.note_element_target(it, given);
        match it {
            SimpleAssignmentTarget::StaticMemberExpression(it)
                if self.is_unknown_object(&it.object) =>
            {
                let name = &it.property.name;
                if self.ty(&it.object).others.has(Kinds::FACE) {
                    self.note_written(name, given);
                } else {
                    // Its own field gets the type. For others only that some object got such a
                    // property matters, or classes would be one because of a name they share.
                    let may_replace = self.may_stand_for_method(given);
                    self.note_write(name, Ty::default(), may_replace);
                }
            }
            SimpleAssignmentTarget::ComputedMemberExpression(it)
                if self.is_unknown_object(&it.object) && !self.is_named_write(it.node_id.get()) =>
            {
                if let Expression::StringLiteral(name) = &it.expression {
                    self.note_written(name.value.as_str().unwrap_or_default(), given);
                    return;
                }
                match self.reached(it).cloned() {
                    Some(Written::Named(names)) => {
                        for name in names {
                            self.note_written(&name, given);
                        }
                        return;
                    }
                    Some(Written::Dictionary(sorts)) => {
                        self.writes_others = true;
                        self.has_changed |= self.writes_any.add(Dictionaries::of(sorts));
                        return;
                    }
                    Some(Written::Numbered) => {
                        self.writes_others = true;
                        return;
                    }
                    None => {}
                }
                let key = self.ty(&it.expression);
                if key.is_number() {
                    self.writes_others = true;
                } else if key != Ty::default() {
                    self.may_write_any();
                }
            }
            _ => {}
        }
    }

    /// `delete` removes a property. One that isn't named throws when it is a field.
    pub(super) fn note_deleted(&mut self, it: &Expression<'a>) {
        self.note_element_deleted(it);
        if let Expression::StaticMemberExpression(it) = it {
            let name = it.property.name.as_str();
            if self.is_unknown_object(&it.object) && !self.deleted.contains(name) {
                self.deleted.insert(name.to_owned());
                self.has_changed = true;
            }
        } else if let Expression::ComputedMemberExpression(it) = it
            && self.is_unknown_object(&it.object)
            && !self.ty(&it.expression).is_number()
        {
            let any = match self.reached(it).cloned() {
                Some(Written::Named(names)) => {
                    let count = self.deleted.len();
                    self.deleted.extend(names);
                    self.has_changed |= self.deleted.len() != count;
                    return;
                }
                Some(Written::Dictionary(sorts)) => Dictionaries::of(sorts),
                Some(Written::Numbered) => return,
                None => Dictionaries::any(),
            };
            self.has_changed |= self.deletes_any.add(any);
        }
    }

    /// Notes a use of a function of `Object` or `Reflect` that assigns or defines properties.
    pub(super) fn note_function(&mut self, it: &StaticMemberExpression<'a>) {
        if (is_writer(it) || is_deleter(it))
            && matches!(&it.object, Expression::Identifier(id) if self.symbol(id).is_none())
        {
            if is_deleter(it) {
                self.deletes_any.add(Dictionaries::any());
            } else if self.named_function != Some(it.node_id.get()) {
                self.may_write_any();
            }
        }
    }

    /// Notes the properties that a call of a function of `Object` or `Reflect` gives an object, if
    /// it names them. Returns what [`Self::named_function`] was.
    pub(super) fn note_given(&mut self, it: &CallExpression<'a>) -> Option<NodeId> {
        let object = it.arguments.first().and_then(|it| it.as_expression());
        if self.is_global_call(it) && object.is_some_and(|it| self.is_unknown_object(it)) {
            for name in given_names(it) {
                self.note_written(name, Ty::OTHER);
            }
        }
        let function = named_function(it);
        std::mem::replace(&mut self.named_function, function)
    }

    /// Notes what modules do that this doesn't go through.
    pub(super) fn add_writes(&mut self, writes: &Writes<'_, 'a>) {
        for name in &writes.assigned {
            self.note_written(name, Ty::OTHER);
        }
        // Regular expressions' methods take other objects too, and assign this one.
        self.note_written("lastIndex", Ty::OTHER);
        for name in &writes.given_objects {
            self.note_write(name, Ty::OTHER, false);
        }
        for name in &writes.assigned_by_types {
            self.note_written(name, Ty::OTHER);
        }
        self.deleted.extend(writes.deleted_by_types.iter().cloned());
        self.deleted
            .extend(writes.deleted.iter().map(|it| (*it).to_owned()));
        self.writes_any.add(writes.any);
        self.writes_others |= writes.numbers;
        self.deletes_any.add(writes.deletes_any);
        self.unknown_lists.add_all(&writes.lists);
        self.library_names.clone_from(&writes.by_library);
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

/// The type of what a field of type `ty` holds when any code can have assigned it.
pub(super) fn any_of(ty: Ty) -> Type {
    // Which of those it is isn't known.
    if ty.is_nullish() || ty == Ty::default() {
        Type::Any
    } else {
        ty.item_type()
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

/// Whether this is `Reflect.deleteProperty`, if the name stands for the global.
fn is_deleter(it: &StaticMemberExpression<'_>) -> bool {
    it.property.name == "deleteProperty"
        && matches!(&it.object, Expression::Identifier(object) if object.name == "Reflect")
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

/// The callee of a call of such a function, if [`given_names`] finds the names of all properties
/// that it assigns.
fn named_function(it: &CallExpression<'_>) -> Option<NodeId> {
    let Expression::StaticMemberExpression(function) = &it.callee else {
        return None;
    };
    let others = it.arguments.get(1..)?;
    let is_named = |it: &Argument<'_>| match it {
        Argument::ObjectExpression(it) => it.properties.iter().all(|it| {
            let key = match it {
                ObjectPropertyKind::ObjectProperty(it) => &it.key,
                ObjectPropertyKind::MethodProperty(it) => &it.key,
                ObjectPropertyKind::SpreadProperty(_) => return false,
            };
            match key {
                PropertyKey::StaticIdentifier(_) => true,
                PropertyKey::StringLiteral(it) => it.value.as_str().is_some(),
                _ => false,
            }
        }),
        _ => false,
    };
    let is_known = match function.property.name.as_str() {
        "assign" | "defineProperties" => others.iter().all(is_named),
        _ => {
            matches!(others.first(), Some(Argument::StringLiteral(it)) if it.value.as_str().is_some())
        }
    };
    (is_known && is_writer(function)).then(|| function.node_id.get())
}

/// What code does with properties of whatever objects it has.
#[derive(Default)]
pub(super) struct Writes<'c, 'a> {
    /// Assignments in the module that this is at which can't be ones of a member.
    named: FxHashSet<NodeId>,
    assigned: FxHashSet<&'a str>,
    /// Those that it only gives new objects, which don't stand for methods.
    given_objects: FxHashSet<&'a str>,
    /// Assignments in the module that this is at which do that.
    objects: FxHashSet<NodeId>,
    deleted: FxHashSet<&'a str>,
    /// The names that types say for others.
    assigned_by_types: FxHashSet<String>,
    deleted_by_types: FxHashSet<String>,
    /// What the module's types say, see [`ModuleContext::written`].
    written: Option<&'c FxHashMap<Span, Written>>,
    /// The functions of calls that have the names of all they assign.
    named_functions: FxHashSet<NodeId>,
    /// The objects of which it assigns some whose names it calculates.
    any: Dictionaries,
    /// It assigns some that are named by a number.
    numbers: bool,
    /// Those of which it deletes some whose names it calculates.
    deletes_any: Dictionaries,
    /// What Node's modules assign that may be properties of a program's objects.
    by_library: FxHashSet<&'a str>,
    /// What it does with arrays.
    lists: UnknownLists,
}

impl<'c, 'a> Writes<'c, 'a> {
    /// What all other modules than `inside` do. Values can get there without an import. The
    /// implementations of Node's modules only assign properties of a program's instances if they
    /// are documented to, so a value that doesn't fit there is left for the field itself to find.
    pub(super) fn outside(context: &Context<'c, 'a>, inside: &[usize]) -> Self {
        let modules = &context.modules;
        let mut writes = Self::default();
        writes.by_library.extend(crate::library::ASSIGNED);
        let is_own = inside.iter().any(|it| modules[*it].is_library);
        for (place, module) in modules.iter().enumerate() {
            if !inside.contains(&place) && (is_own || !module.is_library) {
                let named = context.named_writes.targets.iter();
                let named = named.filter(|(module, _)| *module == place);
                writes.named = named.map(|(_, node)| *node).collect();
                let classes = context.candidates.iter();
                let mut objects = GivenObjects {
                    scoping: module.scoping,
                    classes: classes
                        .filter(|it| it.module == place)
                        .map(|it| it.symbol)
                        .collect(),
                    targets: FxHashSet::default(),
                };
                objects.visit_program(module.program);
                writes.objects = objects.targets;
                writes.written = Some(module.written);
                writes.visit_program(module.program);
            } else if !inside.contains(&place) {
                let mut library = LibraryWrites(&mut writes.by_library);
                library.visit_program(module.program);
            }
        }
        writes
    }
}

/// Collects the properties that get a new instance of a class of the module or what an object
/// literal makes.
struct GivenObjects<'c> {
    scoping: &'c Scoping,
    classes: FxHashSet<SymbolId>,
    targets: FxHashSet<NodeId>,
}

impl<'a> Visit<'a> for GivenObjects<'_> {
    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        let is_object = match &it.right {
            Expression::ObjectExpression(_) => true,
            Expression::NewExpression(it) => matches!(&it.callee, Expression::Identifier(id)
                if self.scoping.get_reference(id.reference_id()).symbol_id()
                    .is_some_and(|it| self.classes.contains(&it))),
            _ => false,
        };
        if let AssignmentTarget::StaticMemberExpression(target) = &it.left
            && is_object
        {
            self.targets.insert(target.node_id.get());
        }
        walk::walk_assignment_expression(self, it);
    }
}

/// Collects the names of what a module assigns to other objects than `this`.
struct LibraryWrites<'w, 'a>(&'w mut FxHashSet<&'a str>);

impl<'a> Visit<'a> for LibraryWrites<'_, 'a> {
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        if let SimpleAssignmentTarget::StaticMemberExpression(it) = it
            && !matches!(it.object, Expression::ThisExpression(_))
        {
            self.0.insert(it.property.name.as_str());
        }
        walk::walk_simple_assignment_target(self, it);
    }
}

impl Writes<'_, '_> {
    fn reached(&self, it: &ComputedMemberExpression<'_>) -> Option<&Written> {
        self.written?.get(&it.span)
    }
}

impl<'a> Visit<'a> for Writes<'_, 'a> {
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        self.lists.note_target(it);
        match it {
            SimpleAssignmentTarget::StaticMemberExpression(it) => {
                let is_object = self.objects.contains(&it.node_id.get());
                let names = if is_object {
                    &mut self.given_objects
                } else {
                    &mut self.assigned
                };
                names.insert(it.property.name.as_str());
            }
            SimpleAssignmentTarget::ComputedMemberExpression(it)
                if self.named.contains(&it.node_id.get()) => {}
            SimpleAssignmentTarget::ComputedMemberExpression(it) => match &it.expression {
                Expression::NumericLiteral(_) => self.numbers = true,
                Expression::StringLiteral(name) => self.assigned.extend(name.value.as_str()),
                _ => match self.reached(it).cloned() {
                    Some(Written::Named(names)) => self.assigned_by_types.extend(names),
                    Some(Written::Dictionary(sorts)) => {
                        self.numbers = true;
                        self.any.add(Dictionaries::of(sorts));
                    }
                    Some(Written::Numbered) => self.numbers = true,
                    None => {
                        self.any.add(Dictionaries::any());
                    }
                },
            },
            _ => {}
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.assigned.extend(given_names(it));
        self.named_functions.extend(named_function(it));
        walk::walk_call_expression(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if is_writer(it) && !self.named_functions.contains(&it.node_id.get()) {
            self.any.add(Dictionaries::any());
        }
        if is_deleter(it) {
            self.deletes_any.add(Dictionaries::any());
        }
        self.lists.note_member(it.property.name.as_str());
        walk::walk_static_member_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::Delete {
            match &it.argument {
                Expression::StaticMemberExpression(member) => {
                    self.deleted.insert(member.property.name.as_str());
                }
                Expression::ComputedMemberExpression(it) => match self.reached(it).cloned() {
                    Some(Written::Named(names)) => self.deleted_by_types.extend(names),
                    Some(Written::Dictionary(sorts)) => {
                        self.deletes_any.add(Dictionaries::of(sorts));
                    }
                    Some(Written::Numbered) => {}
                    None => {
                        self.deletes_any.add(Dictionaries::any());
                    }
                },
                _ => {}
            }
        }
        walk::walk_unary_expression(self, it);
    }
}

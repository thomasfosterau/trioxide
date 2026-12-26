//! Classes that extend `Map` or `Set`.
//!
//! What such an instance is besides an object is a field of the struct that holds a collection of
//! its own. The class makes a kind of collection like `new Map` does, so its keys and values have
//! Rust types too. The language's methods, called on an instance or with `super`, are those of
//! that collection. An object can't stand for such an instance, so the class stays JavaScript if
//! something needs one.

use oxc_ast::ast::{Argument, BinaryExpression, CallExpression, Class, Expression};
use oxc_ast_visit::Visit as _;
use oxc_syntax::{node::NodeId, operator::BinaryOperator};

use super::{Candidate, Families, FieldSource, Form, Key, Slot, Ty, Walker};

/// The name of the field, which no property of a struct has.
pub(super) const FIELD: &str = "[[Data]]";

/// The collection that a class extends, unless that name is a variable.
pub(super) fn extended(class: &Class<'_>) -> Option<Form> {
    match &class.heritage.as_ref()?.expression {
        Expression::Identifier(id) => named(&id.name),
        _ => None,
    }
}

pub(super) fn named(name: &str) -> Option<Form> {
    match name {
        "Map" => Some(Form::Map),
        "Set" => Some(Form::Set),
        _ => None,
    }
}

/// Whether instances inherit something with a name from `Map` or `Set`.
pub(super) fn is_inherited(name: &str) -> bool {
    matches!(
        name,
        "add"
            | "clear"
            | "delete"
            | "difference"
            | "entries"
            | "forEach"
            | "get"
            | "getOrInsert"
            | "getOrInsertComputed"
            | "has"
            | "intersection"
            | "isDisjointFrom"
            | "isSubsetOf"
            | "isSupersetOf"
            | "keys"
            | "set"
            | "size"
            | "symmetricDifference"
            | "union"
            | "values"
            | "Symbol(Symbol.iterator)"
    )
}

/// Whether these can be passed to the constructor of a collection.
pub(super) fn can_give(arguments: &[Argument<'_>]) -> bool {
    arguments.len() <= 1 && arguments.iter().all(|it| it.as_expression().is_some())
}

impl<'a> Candidate<'a> {
    pub(super) fn kept() -> FieldSource<'a> {
        FieldSource {
            key: Key::Kept,
            name: FIELD,
            is_declared: false,
            initializer: None,
            is_definite: true,
            is_present: false,
        }
    }

    /// Whether the class has no field, and overrides nothing if it doesn't extend the collection
    /// itself, with the name of something that instances inherit.
    pub(super) fn fits_kept(&self, is_direct: bool) -> bool {
        let is_known = |key: Key<'_>| match key.property() {
            Key::Public(name) | Key::Bound(name) => is_inherited(name),
            _ => false,
        };
        let mut fields = self.fields.iter();
        let mut methods = self.methods.iter();
        !fields.any(|it| is_known(it.key)) && (is_direct || !methods.any(|(key, _)| is_known(*key)))
    }
}

impl<'a> Families<'a> {
    /// The class of a line that extends a collection, if one does.
    pub(super) fn keeper(&self, all: &[Candidate<'a>], class: usize) -> Option<usize> {
        let mut line = (class < all.len()).then(|| self.line(class))?;
        line.find(|it| all[*it].keeps.is_some())
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// The kind of the collection that instances of a class are.
    pub(super) fn kept_kind(&self, class: usize) -> Option<(usize, Form)> {
        let candidates = &self.context.candidates;
        let owner = &candidates[self.context.families.keeper(candidates, class)?];
        let kind = self.made_in(owner.module, owner.node()?)?;
        Some((kind, owner.keeps?))
    }

    /// The same for the value of an expression, or for `super`, of which something uses a method
    /// or getter that isn't one of the program.
    pub(super) fn kept_by(&self, object: &Expression<'a>, name: &str) -> Option<(usize, Form)> {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let key = Key::Public(name);
        if matches!(object, Expression::Super(_)) {
            let parent = families.parent(self.this?);
            let mut above = parent.into_iter().flat_map(|it| families.line(it));
            return (!above.any(|it| candidates[it].has_code(key)))
                .then(|| self.kept_kind(self.this?))?;
        }
        let class = self.ty(object).only()?;
        let kind = self.kept_kind(class)?;
        let is_overridden = families
            .below(class)
            .flat_map(|it| families.line(it))
            .any(|it| candidates[it].has_code(key));
        (!is_overridden && !self.may_replace(class, key)).then_some(kind)
    }

    /// Whether what is on the left of an `instanceof` of `Map` or `Set` is such a collection, if
    /// that is known unless it is `null` or `undefined`.
    pub(super) fn kept_test(&self, it: &BinaryExpression<'a>) -> Option<bool> {
        let Expression::Identifier(right) = &it.right else {
            return None;
        };
        let form = named(&right.name).filter(|_| it.operator == BinaryOperator::Instanceof)?;
        if self.symbol(right).is_some() || self.literals.are_collections_changed {
            return None;
        }
        let left = self.ty(&it.left);
        self.kept(left)?;
        let class = left.class?;
        if class >= self.context.candidates.len() {
            return Some(self.form(class) == form);
        }
        let form_of = |it| {
            let owner = self.context.families.keeper(&self.context.candidates, it);
            owner.and_then(|it| self.context.candidates[it].keeps)
        };
        let mut below = self.context.families.below(class);
        let is_one = form_of(class) == Some(form);
        below
            .all(|it| (form_of(it) == Some(form)) == is_one)
            .then_some(is_one)
    }

    /// The type of the object of a method call, which returns it.
    pub(super) fn ty_of_receiver(&self, it: &CallExpression<'a>) -> Ty {
        match &it.callee {
            Expression::StaticMemberExpression(it) => match &it.object {
                Expression::Super(_) => self.this.map_or(Ty::OTHER, Ty::instance),
                object => Ty {
                    null: false,
                    undefined: false,
                    ..self.ty(object)
                },
            },
            _ => Ty::OTHER,
        }
    }

    /// Goes through the object of a use of [`Self::kept_by`], or of any collection.
    pub(super) fn walk_keeper(&mut self, object: &Expression<'a>) {
        let is_super = matches!(object, Expression::Super(_));
        let class = if is_super {
            self.this
        } else {
            self.ty(object).only()
        };
        let node = (self.module, object.node_id());
        if self.is_checking
            && let Some(class) = class
        {
            if self.kept_kind(class).is_some() {
                self.kept.push(node);
            }
            if is_super {
                self.types.insert(node, Ty::instance(class));
            }
        }
        if !is_super {
            self.walk(object);
        }
    }

    /// Gives a class that extends a collection the kind that it makes.
    pub(super) fn keep(&mut self, class: usize) {
        if self.context.candidates[class].keeps.is_none() {
            return;
        }
        let root = self.context.families.root(class);
        if let Some((kind, _)) = self.kept_kind(class)
            && let Some(field) = self.context.families.slot(root, Key::Kept)
        {
            let ty = self.either(self.slot(Slot::Field(root, field)), Ty::instance(kind));
            self.join(Slot::Field(root, field), ty);
        }
    }

    /// Goes through what the constructor of the collection gets for an instance of `class`.
    /// `call` is the `new` or `super(…)`.
    pub(super) fn give_kept(&mut self, call: NodeId, class: usize, arguments: &[Argument<'a>]) {
        let from = arguments.first().and_then(Argument::as_expression);
        let Some((kind, form)) = self.kept_kind(class) else {
            if let Some(from) = from {
                self.visit_expression(from);
            }
            return;
        };
        // `super(entries)` where nothing passes any.
        let from = from.filter(|it| !(is_plain(it) && self.ty(it).is_nullish()));
        if self.is_checking && from.is_some() {
            // The constructor calls it for each entry.
            let key = Key::Public(if form == Form::Set { "add" } else { "set" });
            let (candidates, families) = (&self.context.candidates, &self.context.families);
            let mut below = families.below(class);
            if below.any(|it| families.method(candidates, it, key).is_some()) {
                self.drop_class(Some(class));
            }
        }
        self.walk_new_collection(call, from, kind, form);
    }

    /// Drops the classes that extend a collection which has no struct, or another than that of
    /// others in the family.
    pub(super) fn check_kept(&mut self) {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        for class in self.used.clone() {
            if candidates[class].keeps.is_none() {
                continue;
            }
            let root = families.root(class);
            let field = families.slot(root, Key::Kept);
            let held = field.and_then(|it| self.slot(Slot::Field(root, it)).only());
            match self.kept_kind(class) {
                Some((kind, _)) if held.map(|it| self.kind(it)) == Some(kind) => {
                    self.check_items(kind);
                }
                _ => self.drop_class(Some(class)),
            }
        }
    }
}

/// Whether evaluating an expression does nothing.
pub fn is_plain(it: &Expression<'_>) -> bool {
    matches!(it, Expression::Identifier(_) | Expression::NullLiteral(_))
}

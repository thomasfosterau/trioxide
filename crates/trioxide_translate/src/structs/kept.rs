//! Classes that extend `Map`, `Set` or `Array`.
//!
//! What such an instance is besides an object is a field of the struct that holds a collection of
//! its own. The class makes a kind of collection like `new Map` does, so its keys and values have
//! Rust types too. The language's methods, called on an instance or with `super`, are those of
//! that collection. An object can't stand for such an instance, so the class stays JavaScript if
//! something needs one.

use oxc_ast::ast::{
    Argument, AssignmentTarget, BinaryExpression, CallExpression, Class, Expression, Statement,
};
use oxc_ast_visit::Visit as _;
use oxc_syntax::{node::NodeId, operator::BinaryOperator};

use super::{
    Candidate, Families, FieldSource, Form, INDEXES, Key, ListMethod, Primitive, Slot, Ty, Walker,
};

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
        "Array" => Some(Form::List),
        _ => None,
    }
}

/// Whether instances of a class that extends a collection inherit something with a name from it.
pub(super) fn is_inherited(form: Form, name: &str) -> bool {
    if form == Form::List {
        return is_of_array(name);
    }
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

fn is_of_array(name: &str) -> bool {
    matches!(
        name,
        "at" | "concat"
            | "copyWithin"
            | "entries"
            | "every"
            | "fill"
            | "filter"
            | "find"
            | "findIndex"
            | "findLast"
            | "findLastIndex"
            | "flat"
            | "flatMap"
            | "forEach"
            | "includes"
            | "indexOf"
            | "join"
            | "keys"
            | "lastIndexOf"
            | "length"
            | "map"
            | "pop"
            | "push"
            | "reduce"
            | "reduceRight"
            | "reverse"
            | "shift"
            | "slice"
            | "some"
            | "sort"
            | "splice"
            | "toReversed"
            | "toSorted"
            | "toSpliced"
            | "unshift"
            | "values"
            | "with"
            | "Symbol(Symbol.iterator)"
            | "Symbol(Symbol.isConcatSpreadable)"
            | "Symbol(Symbol.unscopables)"
    )
}

/// Whether these can be passed to the constructor of a collection.
pub(super) fn can_give(form: Form, arguments: &[Argument<'_>]) -> bool {
    form == Form::List
        || arguments.len() <= 1 && arguments.iter().all(|it| it.as_expression().is_some())
}

/// Whether evaluating an expression for a field or a parameter of a constructor neither throws nor
/// does anything that something could notice.
fn is_inert(it: &Expression<'_>) -> bool {
    match it.get_inner_expression() {
        Expression::ArrayExpression(it) => it.elements.is_empty(),
        Expression::ObjectExpression(it) => it.properties.is_empty(),
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
        Expression::NewExpression(it) => {
            let is_collection = matches!(&it.callee, Expression::Identifier(id)
                if matches!(&*id.name, "Map" | "Set"));
            is_collection && it.arguments.is_empty()
        }
        it => is_plain(it) || it.is_literal(),
    }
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
    pub(super) fn fits_kept(&self, form: Form, is_direct: bool) -> bool {
        let is_known = |key: Key<'_>| match key.property() {
            Key::Public(name) | Key::Bound(name) => is_inherited(form, name),
            _ => false,
        };
        let mut fields = self.fields.iter();
        let mut methods = self.methods.iter();
        !fields.any(|it| is_known(it.key)) && (is_direct || !methods.any(|(key, _)| is_known(*key)))
    }

    /// Whether `new` of a class that extends `Array`, with a length, which is what `map` and the
    /// like do for their result, does nothing that something could notice but make the instance.
    fn is_plainly_made(&self) -> bool {
        let mut initializers = self.fields.iter().filter_map(|it| it.initializer);
        if !initializers.all(|(_, it)| is_inert(it)) {
            return false;
        }
        let Some(constructor) = self.constructor else {
            return true;
        };
        let rest = constructor.params.rest.as_ref();
        let rest = rest.and_then(|it| it.rest.argument.get_binding_identifier());
        let mut parameters = constructor.params.items.iter();
        let statements = constructor.body.as_ref().map(|it| &it.statements[..]);
        parameters.all(|it| {
            it.pattern.is_binding_identifier() && it.initializer.as_ref().is_none_or(|it| is_inert(it))
        }) && statements.unwrap_or_default().iter().all(|it| {
            let Statement::ExpressionStatement(it) = it else {
                return matches!(it, Statement::EmptyStatement(_));
            };
            match &it.expression {
                Expression::CallExpression(it) if matches!(it.callee, Expression::Super(_)) => {
                    it.arguments.iter().all(|it| match it {
                        // An array of the length.
                        Argument::SpreadElement(it) => {
                            matches!(&it.argument, Expression::Identifier(id)
                                if rest.is_some_and(|rest| rest.name == id.name))
                        }
                        it => it.as_expression().is_some_and(is_inert),
                    })
                }
                Expression::AssignmentExpression(it) => {
                    let is_field = it.left.as_member_expression().is_some_and(|it| {
                        matches!(it.object(), Expression::ThisExpression(_)) && !it.is_computed()
                    });
                    let is_length = matches!(&it.left,
                        AssignmentTarget::StaticMemberExpression(it) if it.property.name == "length");
                    is_field && !is_length && it.operator.is_assign() && is_inert(&it.right)
                }
                _ => false,
            }
        })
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
        self.has_form(&it.left, form)
    }

    /// Whether what an expression evaluates to is a collection of the language of some form, or an
    /// instance of a class that extends it, if that is known unless it is `null` or `undefined`.
    pub(super) fn has_form(&self, it: &Expression<'a>, form: Form) -> Option<bool> {
        let ty = self.ty(it);
        self.kept(ty)?;
        let class = ty.class?;
        if class >= self.context.candidates.len() {
            let own = self.form(class);
            return Some(own == form || own == Form::Tuple && form == Form::List);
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
        self.walk_keeper_of(object, "");
    }

    /// The same for something that reads the property called `name`, which throws if the object is
    /// `null` or `undefined`.
    pub(super) fn walk_keeper_of(&mut self, object: &Expression<'a>, name: &str) {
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
            if self.form(class) == Form::List {
                self.note_known_kind(class);
            }
            if self.kept_kind(class).is_some() {
                self.kept.push((node.0, node.1, name.to_owned()));
            } else if INDEXES.contains(&name) {
                self.indexed.insert(class);
            } else {
                self.listed.insert(class);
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
        if let Some((list, Form::List)) = self.kept_kind(class) {
            self.give_list(class, list, arguments);
            return;
        }
        let from = arguments.first().and_then(Argument::as_expression);
        let Some((kind, form)) = self.kept_kind(class) else {
            for argument in arguments {
                self.visit_argument(argument);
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

    /// The same for the constructor of `Array`, which takes elements, or a length if a Number is
    /// all that it gets.
    fn give_list(&mut self, class: usize, list: usize, arguments: &[Argument<'a>]) {
        if let [argument] = arguments
            && let Some(length) = argument.as_expression()
            && (self.ty(length).is_number() || self.may_be_number(self.ty(length)))
        {
            self.visit_expression(length);
            self.join(Slot::Element(list), Ty::UNDEFINED);
            if self.is_checking && self.ty(length) != Ty::NUMBER {
                self.drop_class(Some(class));
            }
            return;
        }
        for argument in arguments {
            match argument {
                Argument::SpreadElement(it) => self.walk_spread(&it.argument, list),
                it => self.flow(it.to_expression(), Slot::Element(list)),
            }
        }
        if arguments.iter().any(Argument::is_spread)
            && self.may_be_number(self.slot(Slot::Element(list)))
        {
            self.join(Slot::Element(list), Ty::UNDEFINED);
        }
    }

    /// Whether some values of a type are Numbers, as far as is known.
    fn may_be_number(&self, ty: Ty) -> bool {
        let is_other = matches!(ty.primitive(), Some(Primitive::String | Primitive::Boolean));
        ty != Ty::default() && !is_other && self.kept(ty).is_none()
    }

    /// The same as [`Self::list`] for something that uses only the property called `name`.
    pub(super) fn list_with(&self, it: &Expression<'a>, name: &str) -> Option<usize> {
        match self.kept_by(it, name) {
            Some((list, Form::List)) => Some(list),
            Some(_) => None,
            None => {
                let class = self.ty(it).only()?;
                (self.form(class) == Form::List).then_some(class)
            }
        }
    }

    /// Notes a call of a method that makes an instance of the same class as its object, where the
    /// struct is a list. Nothing can tell unless it looks at what the list is.
    pub(super) fn note_species(&mut self, it: &CallExpression<'a>, method: ListMethod) {
        let makes_one = matches!(
            method,
            ListMethod::Concat
                | ListMethod::Filter
                | ListMethod::Flat
                | ListMethod::FlatMap
                | ListMethod::Map
                | ListMethod::Slice
                | ListMethod::Splice
        );
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return;
        };
        let class = match &member.object {
            Expression::Super(_) => self.this,
            object => self.ty(object).only(),
        };
        let Some(class) = class.filter(|_| makes_one && self.is_checking) else {
            return;
        };
        let Some((list, _)) = self.kept_kind(class) else {
            return;
        };
        let made = match method {
            ListMethod::Map | ListMethod::FlatMap => self.made(it.node_id.get()),
            ListMethod::Flat => self.flattened(list),
            _ => Some(list),
        };
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        let mut all = families.below(class).flat_map(|it| families.line(it));
        match made {
            Some(made) if all.all(|it| candidates[it].is_plainly_made()) => {
                self.species.push((made, class));
            }
            _ => self.drop_class(Some(class)),
        }
    }

    /// Drops the classes of [`Self::note_species`] where the program prints such a list, which
    /// shows the class, or tests what it is an instance of.
    pub(super) fn check_species(&mut self) {
        for (list, class) in std::mem::take(&mut self.species) {
            let root = self.kind(list);
            let is_seen = |all: &[usize]| all.iter().any(|it| self.kind(*it) == root);
            if self.made_kind(list).is_none() || is_seen(&self.shown) || is_seen(&self.tested_lists)
            {
                self.drop_class(Some(class));
            }
        }
    }

    fn made_kind(&self, list: usize) -> Option<usize> {
        let kind = self.kind(list);
        (!self.dropped[kind] && self.form(kind) == Form::List).then_some(kind)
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

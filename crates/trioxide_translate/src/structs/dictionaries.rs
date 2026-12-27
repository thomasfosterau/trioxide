//! Objects that are dictionaries (`Record<string, T>`), and arrays that are tuples.
//!
//! Every object literal starts as one that is a struct with a field for each property, and every
//! array literal as a list. Once the program names a property of an object by a String that it
//! calculates, all literals of that kind are taken for dictionaries instead. Once a list would
//! have elements of different types, its literals are taken for tuples, with a field for each
//! element. Then the analysis starts over.

use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, BindingPattern, CallExpression,
    ComputedMemberExpression, Expression, ForInStatement, ForStatementLeft, ObjectExpression,
    StaticMemberExpression,
};
use oxc_ast_visit::{Visit as _, walk};
use oxc_syntax::{node::NodeId, symbol::SymbolId};

use trioxide_types::Sorts;

use super::{
    Form, Given, Items, Key, Kinds, Literals, Part, Primitive, Property, Slot, Ty, Walker,
    dictionary_writes::{Dictionaries, sorts_of},
    is_inherited, parts,
};
use crate::globals::Pattern;

/// The names of the elements of a tuple, which has no more than these.
pub const INDEXES: [&str; 8] = ["0", "1", "2", "3", "4", "5", "6", "7"];

/// The code finds the properties of dictionaries that start with no more than these by their place.
const MAX_PLACES: usize = 32;

/// What else a literal can be taken for than the kind it starts as.
#[derive(Debug, Clone, Copy)]
pub(super) enum Turn {
    Record,
    /// With as many elements.
    Tuple(usize),
}

/// What `Object.keys(object)`, `Object.values(object)` and `Object.entries(object)` go through.
/// If `Object` is a variable, then this is no such call.
pub fn object_items<'e, 'a>(it: &'e CallExpression<'a>) -> Option<(&'e Expression<'a>, Items)> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let is_object = matches!(&member.object, Expression::Identifier(id) if id.name == "Object");
    if !is_object || it.optional || member.optional {
        return None;
    }
    let items = match member.property.name.as_str() {
        "keys" => Items::Keys,
        "values" => Items::Values,
        "entries" => Items::Entries,
        _ => return None,
    };
    match &it.arguments[..] {
        [object] => Some((object.as_expression()?, items)),
        _ => None,
    }
}

/// Whether this is `Object.create(null)`. If `Object` is a variable, then this is no such call.
pub fn is_bare_object(it: &CallExpression<'_>) -> bool {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return false;
    };
    matches!(&member.object, Expression::Identifier(id) if id.name == "Object")
        && member.property.name == "create"
        && !it.optional
        && !member.optional
        && matches!(&it.arguments[..], [Argument::NullLiteral(_)])
}

/// What `Object.fromEntries(entries)` goes through. If `Object` is a variable, then this is no such
/// call.
pub fn from_entries<'e, 'a>(it: &'e CallExpression<'a>) -> Option<&'e Expression<'a>> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let is_object = matches!(&member.object, Expression::Identifier(id) if id.name == "Object");
    let is_plain = !it.optional && !member.optional && member.property.name == "fromEntries";
    match &it.arguments[..] {
        [entries] if is_object && is_plain => entries.as_expression(),
        _ => None,
    }
}

/// The target and source of `Object.assign(target, source)`. If `Object` is a variable, then this
/// is no such call.
pub fn object_assign<'e, 'a>(
    it: &'e CallExpression<'a>,
) -> Option<(&'e Expression<'a>, &'e Expression<'a>)> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let is_object = matches!(&member.object, Expression::Identifier(id) if id.name == "Object");
    if !is_object || it.optional || member.optional || member.property.name != "assign" {
        return None;
    }
    match &it.arguments[..] {
        [target, source] => Some((target.as_expression()?, source.as_expression()?)),
        _ => None,
    }
}

/// The object and name in `Object.hasOwn(object, name)` and `object.hasOwnProperty(name)`.
pub fn own_test<'e, 'a>(
    it: &'e CallExpression<'a>,
) -> Option<(&'e Expression<'a>, &'e Expression<'a>)> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    if it.optional || member.optional {
        return None;
    }
    let is_object = matches!(&member.object, Expression::Identifier(id) if id.name == "Object");
    match (member.property.name.as_str(), &it.arguments[..]) {
        ("hasOwn", [object, name]) if is_object => {
            Some((object.as_expression()?, name.as_expression()?))
        }
        ("hasOwnProperty", [name]) => Some((&member.object, name.as_expression()?)),
        _ => None,
    }
}

/// What a String is split at.
#[derive(Debug, Clone)]
pub enum Separator<'e, 'a> {
    Text(&'e Expression<'a>),
    Pattern(Pattern),
}

impl Separator<'_, '_> {
    /// Whether nothing can see when it is evaluated.
    fn has_no_effects(&self) -> bool {
        match self {
            Self::Text(it) => it.is_literal() || matches!(it, Expression::Identifier(_)),
            Self::Pattern(_) => true,
        }
    }
}

/// The receiver and separator of `text.split(separator)`.
pub fn split_call<'e, 'a>(
    it: &'e CallExpression<'a>,
) -> Option<(&'e Expression<'a>, Separator<'e, 'a>)> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    if it.optional || member.optional || member.property.name != "split" {
        return None;
    }
    let [separator] = &it.arguments[..] else {
        return None;
    };
    let separator = match separator {
        Argument::RegExpLiteral(it) => Separator::Pattern(Pattern::splitting(it)?),
        it => Separator::Text(it.as_expression()?),
    };
    Some((&member.object, separator))
}

/// The parts of `text.match(pattern)`, `text.matchAll(pattern)` or `pattern.exec(text)`.
#[derive(Debug, Clone, Copy)]
pub struct MatchCall<'e, 'a> {
    pub text: &'e Expression<'a>,
    pub pattern: &'e Expression<'a>,
    pub method: MatchMethod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMethod {
    Exec,
    Match,
    MatchAll,
}

/// Those of a call that looks like one.
pub fn match_call<'e, 'a>(it: &'e CallExpression<'a>) -> Option<MatchCall<'e, 'a>> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    let [argument] = &it.arguments[..] else {
        return None;
    };
    if it.optional || member.optional {
        return None;
    }
    let argument = argument.as_expression()?;
    let (text, pattern, method) = match member.property.name.as_str() {
        "exec" => (argument, &member.object, MatchMethod::Exec),
        "match" => (&member.object, argument, MatchMethod::Match),
        "matchAll" => (&member.object, argument, MatchMethod::MatchAll),
        _ => return None,
    };
    let is_pattern = matches!(
        pattern,
        Expression::RegExpLiteral(_) | Expression::Identifier(_)
    );
    is_pattern.then_some(MatchCall {
        text,
        pattern,
        method,
    })
}

/// See [`Walker::matched`].
#[derive(Debug, Clone, Copy)]
pub(super) struct Matched {
    pub ty: Ty,
    /// The kind of the list of what one match and its groups are.
    of: usize,
    element: Ty,
    /// Whether it isn't just the matches of a global one: then the array has properties too.
    has_groups: bool,
}

/// The variable that a `for`-`in` loop gives names, if it declares it.
pub fn name_variable(it: &ForInStatement<'_>) -> Option<SymbolId> {
    let ForStatementLeft::VariableDeclaration(declaration) = &it.left else {
        return None;
    };
    match &declaration.declarations[..] {
        [declarator] if !declaration.kind.is_var() && declarator.init.is_none() => {
            match &declarator.id {
                BindingPattern::BindingIdentifier(id) => id.symbol_id.get(),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The name of the element that `tuple[0]` and so on read.
pub fn element_name(it: &ComputedMemberExpression<'_>) -> Option<&'static str> {
    let Expression::NumericLiteral(index) = &it.expression else {
        return None;
    };
    let mut indexes = (0_u8..).zip(INDEXES);
    indexes
        .find(|(number, _)| f64::from(*number).to_bits() == index.value.to_bits())
        .map(|(_, name)| name)
}

/// The name in `record.name`, unless every object has such a property.
pub fn plain_name<'e>(it: &'e StaticMemberExpression<'_>) -> Option<&'e str> {
    let name = it.property.name.as_str();
    (!is_inherited(name)).then_some(name)
}

impl Literals<'_> {
    /// Adds the arrays with a key and a value that end up in the last literal.
    pub(super) fn add_entries(&mut self) {
        let list = self.forms.len() - 1;
        let tuple = self.forms.len();
        self.add_part(Form::Tuple);
        self.records[tuple] = Some(self.element_numbers(2));
        self.entries.insert(list, tuple);
    }

    /// Numbers the lists of `text.matchAll(pattern)`, if `it` is that. It makes an iterator, so
    /// this is only for what goes through all of it.
    pub(super) fn add_matches(&mut self, it: &Expression<'_>) {
        if let Expression::CallExpression(call) = it
            && match_call(call).is_some_and(|it| it.method == MatchMethod::MatchAll)
        {
            self.add(call.node_id.get(), Form::List);
            let list = self.forms.len() - 1;
            self.entries.insert(list, self.forms.len());
            self.add_part(Form::List);
        }
    }

    /// The numbers of the names of a tuple's elements.
    fn element_numbers(&mut self, count: usize) -> Vec<usize> {
        let names = INDEXES.iter().take(count);
        names.map(|name| self.number(name)).collect()
    }

    /// Has a literal be of the other kind that it can be.
    pub(super) fn turn(&mut self, literal: usize) {
        let (form, names) = match self.turns[literal].take() {
            Some(Turn::Record) => (Form::Record, None),
            Some(Turn::Tuple(count)) => (Form::Tuple, Some(self.element_numbers(count))),
            None => return,
        };
        let names = std::mem::replace(&mut self.records[literal], names);
        let form = std::mem::replace(&mut self.forms[literal], form);
        self.turned.push((literal, form, names));
    }

    /// Has the literals that turned out not to be of the other kind be what they were, and returns
    /// whether there are any. An object that isn't a dictionary can be opened.
    pub(super) fn turn_back(&mut self, dropped: &[bool]) -> bool {
        let turned = std::mem::take(&mut self.turned);
        let count = turned.len();
        for (literal, form, names) in turned {
            if dropped[literal] {
                self.forms[literal] = form;
                self.records[literal] = names;
            } else {
                self.turned.push((literal, form, names));
            }
        }
        self.turned.len() < count
    }

    /// The literals that are dictionaries by the program's types, or tuples by what they hold, but
    /// that can't be translated as ones. They would be of one kind with other objects again, or
    /// make their elements be, and those would be lost with them.
    pub(super) fn turned_in_vain(&self) -> impl Iterator<Item = usize> {
        let apart = self.apart.iter().copied();
        apart.filter(|literal| !self.turned.iter().any(|it| it.0 == *literal))
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// See [`Struct::first_names`](super::Struct::first_names).
    pub(super) fn first_names(&self, kind: usize) -> Vec<String> {
        if self.form(kind) != Form::Record || !self.is_text(Slot::Key(kind)) {
            return Vec::new();
        }
        let own = self
            .first_names
            .iter()
            .filter(|(of, _)| self.kind(*of) == kind);
        let longest = own.map(|(_, names)| names).max_by_key(|names| names.len());
        let names = longest.filter(|names| (2..=MAX_PLACES).contains(&names.len()));
        names
            .into_iter()
            .flatten()
            .map(|name| (*name).to_owned())
            .collect()
    }

    /// See [`Struct::is_numbered`](super::Struct::is_numbered).
    pub(super) fn is_numbered(&self, kind: usize) -> bool {
        let numbered = self.numbered.borrow();
        self.form(kind) == Form::Record && numbered.iter().any(|of| self.kind(*of) == kind)
    }

    /// Has the literals of a kind be of the other one that they can be, and returns whether they
    /// can.
    pub(super) fn turn(&mut self, kind: usize) -> bool {
        self.turn_literals(self.literals_of(kind))
    }

    /// If the elements of an array literal are of kinds that can't be one, such as a dictionary and
    /// another object, or that have little in common, whether it can be a tuple instead of a list.
    /// It can't if what else is a list of its kind holds such things.
    pub(super) fn holds_different(&self, it: &ArrayExpression<'a>, list: usize) -> Option<bool> {
        let class = |element: &ArrayExpressionElement<'a>| {
            let class = self.ty(element.as_expression()?).class?;
            Some(self.kind(class))
        };
        let mut classes = it.elements.iter().filter_map(class);
        let first = classes.next()?;
        if let Some(held) = self.slot(Slot::Element(list)).class {
            let held = self.kind(held);
            if classes
                .clone()
                .chain([first])
                .any(|it| self.is_unlike(held, it))
            {
                return Some(false);
            }
        }
        let is_diverse = classes.any(|it| self.is_unlike(first, it));
        is_diverse.then(|| self.can_be_tuple(list))
    }

    /// Whether two kinds shouldn't become one because a list holds both.
    fn is_unlike(&self, one: usize, other: usize) -> bool {
        match (self.form(one), self.form(other)) {
            (Form::Object, Form::Object) if one != other => {
                let (Some(names), Some(others)) = (self.names(one), self.names(other)) else {
                    return false;
                };
                let shared = names.iter().filter(|name| others.contains(name));
                let shared: Vec<_> = shared.copied().collect();
                // One that tells the variants of a union apart.
                let can_be_tag = |of: usize, name| {
                    let ty = self.slot(Slot::Field(of, name));
                    let is_known = matches!(ty.others, Kinds::TEXT | Kinds::TRUE | Kinds::FALSE);
                    is_known || ty == Ty::default()
                };
                let has_tag = shared
                    .iter()
                    .any(|name| can_be_tag(one, *name) && can_be_tag(other, *name));
                !has_tag && 2 * shared.len() < names.len().min(others.len())
            }
            (Form::List, Form::Tuple) | (Form::Tuple, Form::List) => false,
            (one, other) => one != other,
        }
    }

    /// Whether all literals of a kind of list have the same few elements.
    fn can_be_tuple(&self, list: usize) -> bool {
        let count = |literal: usize| match self.literals.turns[literal] {
            Some(Turn::Tuple(count)) => Some(count),
            _ => None,
        };
        let mut counts = self.literals_of(list).into_iter().map(count);
        let first = counts.next().flatten();
        first.is_some() && counts.all(|it| it == first)
    }

    /// Has lists of different things be tuples, or else arrays.
    pub(super) fn part_diverse(&mut self) {
        for (list, can_be_tuple) in std::mem::take(&mut self.diverse) {
            let list = self.kind(list);
            if can_be_tuple && self.can_be_tuple(list) {
                self.apart.extend(self.literals_of(list));
                self.turn(list);
            } else {
                self.drop_class(Some(list));
            }
        }
    }

    /// The names of what the literals of a dictionary give it, if all of those had the same before
    /// they turned out to be one.
    pub(super) fn turned_names(&self, kind: usize) -> Vec<String> {
        let mut all = self.literals_of(kind).into_iter().map(|literal| {
            let mut turned = self.literals.turned.iter();
            let (_, form, names) = turned.find(|it| it.0 == literal)?;
            names.as_ref().filter(|_| *form == Form::Object)
        });
        let first = all
            .next()
            .flatten()
            .filter(|_| self.form(kind) == Form::Record);
        let Some(first) = first.filter(|first| all.all(|it| it == Some(first))) else {
            return Vec::new();
        };
        let names = first.iter().map(|name| self.literals.field_name(*name));
        names.collect()
    }

    /// The literals of a kind.
    pub(super) fn literals_of(&self, kind: usize) -> Vec<usize> {
        let first = self.context.candidates.len();
        (first..self.dropped.len())
            .filter(|literal| !self.dropped[*literal] && self.kind(*literal) == kind)
            .map(|literal| literal - first)
            .collect()
    }

    fn turn_literals(&mut self, own: Vec<usize>) -> bool {
        let mut turns = own.iter().map(|literal| self.literals.turns[*literal]);
        if own.is_empty() || !turns.all(|turn| turn.is_some()) {
            return false;
        }
        self.has_dropped = true;
        // Nothing may be known yet of what calls the other copy of a function, so nothing would say
        // that the same literal there is one too.
        let first = self.context.candidates.len();
        let copies = self.literals.copied.values();
        let copies: Vec<usize> = copies
            .filter(|all| all.iter().any(|it| own.contains(it)))
            .flatten()
            .copied()
            .filter(|it| !own.contains(it) && !self.dropped[first + it])
            .collect();
        self.turned.extend(own.into_iter().chain(copies));
        true
    }

    /// The kind of dictionary that is all that an expression can evaluate to besides `null` and
    /// `undefined`.
    pub(super) fn record(&self, expression: &Expression<'a>) -> Option<usize> {
        let kind = self.ty(expression).only()?;
        (self.form(kind) == Form::Record).then_some(kind)
    }

    /// Whether an expression names a property as a dictionary has them, as far as is known: with
    /// a String or a Number, or `undefined`.
    pub(super) fn is_name(&self, it: &Expression<'a>) -> bool {
        let ty = Ty {
            undefined: false,
            ..self.ty(it)
        };
        ty.is_string() || ty == Ty::NUMBER || ty == Ty::default()
    }

    /// Whether this is `record.name`.
    pub(super) fn is_entry(&self, it: Property<'_, 'a>) -> bool {
        let Key::Public(name) = it.key else {
            return false;
        };
        let Some(record) = self.record(it.object).filter(|_| !is_inherited(name)) else {
            return false;
        };
        if self.text(name) != Ty::TEXT {
            self.named.borrow_mut().insert(record);
        }
        true
    }

    /// Whether an expression can name a property of this dictionary. Notes names that aren't
    /// literals of the program.
    pub(super) fn names_entry(&self, record: usize, name: &Expression<'a>) -> bool {
        let ty = self.ty(name);
        if ty.is_text() && ty.undefined {
            self.text("undefined");
        } else if ty != Ty::default() && !ty.is_text() {
            self.named.borrow_mut().insert(record);
        }
        if self.is_checking && ty.primitive() == Some(Primitive::Number) {
            self.numbered.borrow_mut().insert(record);
        }
        self.is_name(name)
    }

    /// Gives the keys of dictionaries the type of the names that were noted.
    pub(super) fn join_names(&mut self) {
        for record in self.named.take() {
            self.join(Slot::Key(self.kind(record)), Ty::STRING);
        }
    }

    /// Something names a property of an object that isn't a dictionary yet. `written` is what an
    /// assignment can reach by the program's types.
    pub(super) fn note_name(
        &mut self,
        object: &Expression<'a>,
        name: &Expression<'a>,
        written: Option<Dictionaries>,
    ) {
        if self.is_checking
            && let Some(kind) = self.ty(object).only()
            && self.form(kind) == Form::Object
            && self.is_name(name)
        {
            self.enumerated.insert(kind);
            self.by_calculated_name
                .entry(kind)
                .or_default()
                .add(written.unwrap_or_default());
        }
    }

    /// The same for `object[name]`.
    pub(super) fn note_member_name(&mut self, it: &ComputedMemberExpression<'a>) {
        self.note_name(&it.object, &it.expression, self.dictionary(it));
        let place = (self.module, it.node_id.get());
        if self.is_checking
            && self.literals.written_by_name.contains(&place)
            && let Some(kind) = self.ty(&it.object).only()
        {
            self.written_by_name.insert(kind);
        }
    }

    /// Whether objects of which code only reads properties by calculated names are better off as
    /// structs: one has several properties, not all with the same sort of value. As dictionaries
    /// they would have none of these types.
    fn is_worth_fields(&self, kind: usize, own: &[usize]) -> bool {
        !self.written_by_name.contains(&kind)
            && own.iter().any(|literal| {
                self.held.get(literal).is_some_and(|held| {
                    let sorts = held.iter().map(|ty| sorts_of(*ty));
                    let mut sorts = sorts.filter(|it| *it != Sorts::NONE);
                    let first = sorts.next();
                    sorts.any(|it| Some(it) != first)
                })
            })
    }

    /// The same for a property that is only read.
    pub(super) fn note_read_name(&mut self, it: &ComputedMemberExpression<'a>) {
        let kind = self.ty(&it.object).only();
        let is_new = kind.is_some_and(|kind| !self.enumerated.contains(&kind));
        self.note_member_name(it);
        if let Some(kind) = kind.filter(|_| is_new) {
            self.enumerated.remove(&kind);
        }
        if !self.ty(&it.expression).is_text() {
            self.named_freely.extend(kind);
        }
    }

    /// Whether the program reads properties of a kind of object by names that it calculates, and
    /// these are no dictionaries.
    pub(super) fn is_looked_up(&self, kind: usize) -> bool {
        let literals = &self.literals.looked_up;
        !literals.is_empty()
            && self.form(kind) == Form::Object
            && !self.is_opened(kind)
            && !self.is_split(kind)
            && {
                let mut own = self.literals_of(kind).into_iter();
                own.all(|literal| literals.contains(&literal))
            }
    }

    /// The kind of such an object that `object[name]` reads a property of.
    pub(super) fn looked_up(&self, it: &ComputedMemberExpression<'a>) -> Option<usize> {
        if self.literals.looked_up.is_empty() {
            return None;
        }
        let kind = self.ty(&it.object).only()?;
        let is_known = self.is_looked_up(kind) && self.is_name(&it.expression);
        is_known.then_some(kind)
    }

    /// Goes through such an expression, and returns whether it is one.
    pub(super) fn walk_looked_up(&mut self, it: &ComputedMemberExpression<'a>) -> bool {
        let Some(kind) = self.looked_up(it) else {
            return false;
        };
        self.walk(&it.object);
        self.visit_expression(&it.expression);
        for name in self.names(kind).unwrap_or_default() {
            let ty = self.slot(Slot::Field(self.kind(kind), name));
            self.join(Slot::Element(self.kind(kind)), ty);
            self.check_fits(ty, Slot::Element(self.kind(kind)), true);
        }
        self.join(Slot::Element(self.kind(kind)), Ty::UNDEFINED);
        true
    }

    /// Whether objects are better structs than dictionaries if the program reads properties by
    /// names that it calculates: if the properties have several types, as those of a dictionary have
    /// one.
    fn has_several_types(&self, kind: usize) -> bool {
        let names = self.names(kind).unwrap_or_default();
        if names.is_empty() || names.len() > MAX_PLACES {
            return false;
        }
        // A table of functions or classes says nothing about its own uses if they are fields.
        let is_code = |ty: &Ty| {
            ty.others.has(Kinds::UNKNOWN)
                || ty.class.is_some_and(|it| self.form(it) == Form::Function)
        };
        let own = self.literals_of(kind);
        let mut held = own.iter().filter_map(|it| self.held.get(it)).flatten();
        if held.any(is_code) {
            return false;
        }
        let types = names.iter().map(|name| self.slot(Slot::Field(kind, *name)));
        let ty = types.fold(Ty::default(), Ty::join);
        ty != Ty::default() && ty.only().is_none() && ty.primitive().is_none()
    }

    /// Has the objects be dictionaries of which something calculates the names of properties. If the
    /// program's types say what some of those dictionaries hold, then literals that have something
    /// else stay as they are.
    pub(super) fn turn_named(&mut self) {
        for (kind, dictionaries) in std::mem::take(&mut self.by_calculated_name) {
            let own = self.literals_of(kind);
            let is_struct = !self.enumerated.contains(&kind)
                && !self.is_split(kind)
                // Those can have properties that the program doesn't declare.
                && (!self.named_freely.contains(&kind)
                    || !self.parsed.iter().any(|it| self.kind(*it) == kind))
                && !own.iter().any(|it| self.literals.looked_up.contains(it))
                && self.has_several_types(kind);
            if is_struct {
                self.has_dropped = true;
                self.looked_up.extend(own);
                continue;
            }
            if self.is_worth_fields(kind, &own) {
                continue;
            }
            let named: Vec<usize> = own
                .iter()
                .copied()
                .filter(|literal| {
                    self.held
                        .get(literal)
                        .is_none_or(|it| dictionaries.may_hold(it))
                })
                .collect();
            let is_known = dictionaries.has_any() && !named.is_empty();
            if !is_known || named.len() == own.len() {
                self.turn_literals(own);
            } else if self.turn_literals(named.clone()) {
                self.apart.extend(named);
            }
        }
    }

    /// The property that `tuple[0]` and so on read.
    pub(super) fn tuple_element<'e>(
        &self,
        it: &'e ComputedMemberExpression<'a>,
    ) -> Option<Property<'e, 'a>> {
        let name = element_name(it)?;
        let kind = self.ty(&it.object).only()?;
        (self.form(kind) == Form::Tuple).then_some(Property {
            object: &it.object,
            key: Key::Public(name),
        })
    }

    /// The type of the element at `index` of a tuple or list, and what holds it.
    pub(super) fn element_of(&self, kind: usize, index: usize) -> Option<(Ty, Slot)> {
        match self.form(kind) {
            Form::Tuple => {
                let name = *self.literals.by_name.get(INDEXES.get(index)?)?;
                let slot = Slot::Field(kind, name);
                let has_it = self.names(kind)?.contains(&name);
                has_it.then(|| (self.slot(slot), slot))
            }
            Form::List => {
                let slot = Slot::Element(kind);
                Some((self.slot(slot).join(Ty::UNDEFINED), slot))
            }
            _ => None,
        }
    }

    /// The same for the arrays with a key and a value that a list holds.
    pub(super) fn entry_of(&self, list: usize) -> Option<[(Ty, Slot); 2]> {
        let element = self.slot(Slot::Element(list));
        let entry = element
            .only()
            .filter(|_| !element.undefined && !element.null)?;
        Some([self.element_of(entry, 0)?, self.element_of(entry, 1)?])
    }

    /// The object that an expression goes through, if that is a dictionary, and what that gives.
    pub(super) fn record_items<'e>(
        &self,
        it: &'e Expression<'a>,
    ) -> Option<(usize, &'e Expression<'a>, Items)> {
        let Expression::CallExpression(call) = it.get_inner_expression() else {
            return None;
        };
        let (object, items) = object_items(call)?;
        let ty = self.ty(object);
        let kind = self.record(object).filter(|_| !ty.undefined && !ty.null)?;
        self.is_global_call(call).then_some((kind, object, items))
    }

    /// Whether what a method belongs to is a global.
    pub(super) fn is_global_call(&self, it: &CallExpression<'a>) -> bool {
        matches!(&it.callee, Expression::StaticMemberExpression(member)
            if matches!(&member.object, Expression::Identifier(id) if self.symbol(id).is_none()))
    }

    /// The type of what `Object.entries(record)` and the like return, if this is one.
    pub(super) fn ty_of_items(&self, it: &CallExpression<'a>) -> Option<Ty> {
        let (object, _) = object_items(it)?;
        let list = self.made(it.node_id.get())?;
        let ty = self.ty(object);
        if ty == Ty::default() {
            return Some(ty);
        }
        let is_record = self.record(object).is_some() && !ty.undefined && !ty.null;
        let is_known = is_record && self.is_global_call(it) || self.listed_object(it).is_some();
        is_known.then(|| Ty::instance(list))
    }

    /// The array with a key and a value that `Object.entries(object)` makes, which every such call
    /// has. If it is dropped, then the call isn't one of [`Self::listed_object`].
    fn entry_literal(&self, module: usize, node: NodeId) -> Option<usize> {
        let list = self.literals.by_node.get(&(module, node))?;
        let tuple = self.literals.entries.get(list)?;
        Some(self.context.candidates.len() + tuple)
    }

    /// The kind of object that isn't a dictionary of which such a call lists the properties, which
    /// are always the same.
    fn listed_object(&self, it: &CallExpression<'a>) -> Option<usize> {
        let (object, _) = object_items(it)?;
        let ty = self.ty(object);
        let kind = ty.only().filter(|_| !ty.undefined && !ty.null)?;
        let tuple = self.entry_literal(self.module, it.node_id.get())?;
        if self.form(kind) != Form::Object
            || self.dropped[tuple]
            || self.context.changes.globals
            || !self.is_global_call(it)
        {
            return None;
        }
        // Those that are numbers come first.
        let is_number = |name: &usize| {
            let name = self.literals.names[*name];
            name.starts_with(|it: char| it.is_ascii_digit())
        };
        let names = self.names(kind)?;
        (!names.is_empty() && !names.iter().any(is_number)).then_some(kind)
    }

    /// Goes through such a call.
    fn walk_listed(&mut self, it: &CallExpression<'a>, kind: usize) {
        let node = it.node_id.get();
        let (Some((object, items)), Some(list), Some(tuple)) = (
            object_items(it),
            self.made(node),
            self.entry_literal(self.module, node),
        ) else {
            return;
        };
        self.walk(object);
        for name in self.names(kind).unwrap_or_default() {
            let (list, tuple) = (self.kind(list), self.kind(tuple));
            let field = Slot::Field(self.kind(kind), name);
            let key = self.text(self.literals.names[name]);
            let ty = match items {
                Items::Keys => key,
                Items::Entries => {
                    let value = self.slot(field);
                    self.join_element(tuple, 0, key);
                    self.join_element(self.kind(tuple), 1, value);
                    Ty::instance(self.kind(tuple))
                }
                _ => self.slot(field),
            };
            self.join(Slot::Element(list), ty);
            self.check_fits(ty, Slot::Element(self.kind(list)), true);
        }
        if self.is_checking {
            if matches!(items, Items::Entries) {
                self.finish_tuple(self.kind(tuple), 2);
            }
            self.check_items(self.kind(list));
            self.listed_fields.push((self.module, node, kind));
        }
    }

    /// Has calls take any object if not all of the kind that they list have the same properties, in
    /// the same order.
    pub(super) fn check_listed(&mut self) {
        for (module, node, kind) in std::mem::take(&mut self.listed_fields) {
            let kind = self.kind(kind);
            let lacks = |name: &usize| self.slot(Slot::Lacks(kind, *name)) != Ty::default();
            let names = self.names(kind).unwrap_or_default();
            let order = self
                .order(kind, &mut Vec::new())
                .filter(|_| !self.is_opened(kind) && !names.iter().any(lacks));
            if let Some(order) = order {
                let literal = kind - self.context.candidates.len();
                self.records.borrow_mut()[literal] = Some(order);
            } else if let Some(tuple) = self.entry_literal(module, node) {
                self.has_dropped |= !std::mem::replace(&mut self.dropped[tuple], true);
            }
        }
    }

    /// The list that `Object.keys(object)` makes for something else than a dictionary.
    pub(super) fn names_list(&self, it: &CallExpression<'a>) -> Option<usize> {
        let (object, items) = object_items(it)?;
        let is_known = matches!(items, Items::Keys)
            && !self.context.changes.globals
            && self.is_global_call(it)
            && self.ty(object) != Ty::default();
        self.made(it.node_id.get()).filter(|_| is_known)
    }

    /// The list that `Object.entries(object)` makes for something that is no dictionary, and the kind
    /// of its elements.
    pub(super) fn entries_list(&self, it: &CallExpression<'a>) -> Option<(usize, usize)> {
        let (object, items) = object_items(it)?;
        let is_known = matches!(items, Items::Entries)
            && !self.context.changes.globals
            && self.is_global_call(it)
            && self.record(object).is_none();
        let list = self.made(it.node_id.get()).filter(|_| is_known)?;
        let made = self.literals.by_node.get(&(self.module, it.node_id.get()));
        let tuple = self.context.candidates.len() + self.literals.entries.get(made?)?;
        (!self.dropped[tuple]).then(|| (list, self.kind(tuple)))
    }

    /// Goes through such a call.
    pub(super) fn walk_entries_list(&mut self, it: &CallExpression<'a>, tuple: usize) {
        walk::walk_call_expression(self, it);
        // It may turn out to be a dictionary.
        if object_items(it).is_none_or(|(object, _)| self.ty(object) == Ty::default()) {
            return;
        }
        for (index, ty) in [Ty::STRING, Ty::OTHER].into_iter().enumerate() {
            self.join_element(self.kind(tuple), index, ty);
        }
        self.finish_tuple(self.kind(tuple), 2);
        let Some(list) = self.made(it.node_id.get()) else {
            return;
        };
        let ty = Ty::instance(self.kind(tuple));
        self.join(Slot::Element(list), ty);
        self.check_fits(ty, Slot::Element(self.kind(list)), true);
        if self.is_checking {
            self.check_items(self.kind(list));
        }
    }

    /// Goes through such a call.
    pub(super) fn walk_object_items(&mut self, it: &CallExpression<'a>) {
        let Some((object, items)) = object_items(it) else {
            return;
        };
        if let Some(kind) = self.listed_object(it) {
            self.walk_listed(it, kind);
            return;
        }
        let kinds = self.record(object).zip(self.made(it.node_id.get()));
        let Some((kind, list)) = kinds else {
            self.walk(object);
            return;
        };
        self.walk_entries(it.node_id.get(), object, (kind, items), Slot::Element(list));
        if self.is_checking {
            self.check_items(self.kind(list));
        }
    }

    /// Goes through `object`, of which `to` gets what `items` are. `literal` makes what `to` is
    /// part of.
    pub(super) fn walk_entries(
        &mut self,
        literal: NodeId,
        object: &Expression<'a>,
        (kind, items): (usize, Items),
        to: Slot,
    ) {
        self.walk_keeper(object);
        if let Some(from) = super::item_slot(kind, items) {
            let ty = self.slot(from);
            self.join(to, ty);
            self.check_fits(ty, to, true);
            return;
        }
        let list = self.literals.by_node.get(&(self.module, literal));
        let tuple = list.and_then(|list| self.literals.entries.get(list));
        let tuple = tuple.map(|tuple| self.context.candidates.len() + tuple);
        let Some(tuple) = tuple.filter(|tuple| !self.dropped[*tuple]) else {
            // An array of any values can still get arrays for the entries.
            if self.is_checking
                && let Slot::Element(target) | Slot::Key(target) = to
            {
                self.drop_class(Some(target));
            }
            return;
        };
        self.join(to, Ty::instance(self.kind(tuple)));
        let slots = [Slot::Key(kind), Slot::Element(kind)];
        for (index, from) in slots.into_iter().enumerate() {
            let ty = self.slot(from);
            self.join_element(self.kind(tuple), index, ty);
        }
        self.finish_tuple(self.kind(tuple), 2);
        let ty = Ty::instance(self.kind(tuple));
        self.check_fits(ty, to, true);
    }

    /// Goes through `from`, whose items an array of any values gets. Returns whether that is
    /// known to be a `Map` or `Set`, or an iterator of one.
    pub(super) fn walk_given_items(&mut self, from: &Expression<'a>) -> bool {
        let Some((kind, object, items)) = self.iterated(from) else {
            return false;
        };
        let slots = match (self.form(kind), items) {
            (Form::Map, Items::Entries) => vec![Slot::Key(kind), Slot::Element(kind)],
            (Form::Map | Form::Set, _) if let Some(slot) = super::item_slot(kind, items) => {
                vec![slot]
            }
            _ => return false,
        };
        self.walk_keeper(object);
        if self.is_checking {
            for slot in slots {
                self.hand_out(self.slot(slot));
            }
        }
        true
    }

    /// Something of type `ty` becomes the element at `index` of a tuple.
    fn join_element(&mut self, tuple: usize, index: usize, ty: Ty) {
        let slot = Slot::Field(tuple, self.literals.by_name[INDEXES[index]]);
        self.join(slot, ty);
        self.check_fits(ty, slot, true);
        if let Slot::Field(tuple, name) = slot {
            self.value(tuple, name, super::Assigned::Known(ty.item_type()));
        }
    }

    /// Notes that a tuple with `count` elements is made. Others of its kind can have more.
    pub(super) fn finish_tuple(&mut self, tuple: usize, count: usize) {
        for name in self.names(tuple).unwrap_or_default() {
            let has_it = INDEXES[..count]
                .iter()
                .any(|it| self.literals.by_name[it] == name);
            if !has_it {
                self.join(Slot::Field(tuple, name), Ty::UNDEFINED);
                self.value(tuple, name, super::Assigned::Undefined);
                if self.is_checking {
                    self.uneven.push(tuple);
                }
            }
        }
        if self.is_checking {
            self.evaluated.push(tuple);
            self.orders.push((tuple, Vec::<Given>::new()));
        }
    }

    /// Goes through an object literal that makes a dictionary.
    pub(super) fn walk_record(&mut self, it: &ObjectExpression<'a>, kind: usize) {
        self.join(Slot::Key(kind), Ty::TEXT);
        if self.is_checking {
            let names = parts(it)
                .unwrap_or_default()
                .into_iter()
                .map_while(|part| match part {
                    Part::Property(name, _) => Some(name),
                    _ => None,
                });
            self.first_names.push((kind, names.collect()));
        }
        for part in parts(it).unwrap_or_default() {
            let kind = self.kind(kind);
            match part {
                Part::Property(name, value) => {
                    let name = self.text(name);
                    self.join(Slot::Key(kind), name);
                    self.flow(value, Slot::Element(kind));
                }
                Part::Computed(name, value) => {
                    if !self.names_entry(kind, name) && self.is_checking {
                        self.drop_class(Some(kind));
                    }
                    self.visit_expression(name);
                    self.flow(value, Slot::Element(self.kind(kind)));
                }
                Part::Spread(from) => {
                    if let Some(from) = self.record(from) {
                        self.either(Ty::instance(from), Ty::instance(kind));
                    } else if self.is_checking {
                        let other = self.ty(from).only();
                        let is_object = other.filter(|it| self.form(*it) == Form::Object);
                        if !is_object.is_some_and(|other| self.turn(other)) {
                            self.drop_class(self.ty(from).class);
                            self.drop_class(Some(kind));
                        }
                    }
                    self.walk(from);
                }
            }
        }
        if self.is_checking {
            self.check_items(self.kind(kind));
        }
    }

    /// The dictionary that `Object.create(null)` makes.
    pub(super) fn bare_record(&self, it: &CallExpression<'a>) -> Option<usize> {
        let is_known =
            is_bare_object(it) && self.is_global_call(it) && !self.context.changes.globals;
        is_known.then(|| self.made(it.node_id.get())).flatten()
    }

    /// The dictionary that `Object.fromEntries(entries)` makes, with the entries.
    pub(super) fn record_from<'e>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<(usize, &'e Expression<'a>)> {
        let entries = from_entries(it)?;
        let is_known = self.is_global_call(it) && !self.context.changes.globals;
        let record = self.made(it.node_id.get()).filter(|_| is_known)?;
        Some((record, entries))
    }

    /// The list of keys and values that `Object.fromEntries(list)` goes through, if it makes an
    /// object that is no dictionary.
    pub(super) fn loose_entries<'e>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<(&'e Expression<'a>, Ty)> {
        let from = from_entries(it)?;
        let is_known = self.is_global_call(it) && !self.context.changes.globals;
        let list = self.list(from).filter(|_| is_known)?;
        let [(key, _), (value, _)] = self.entry_of(list)?;
        (key.primitive() == Some(Primitive::String)).then_some((from, value))
    }

    /// Goes through such a call.
    pub(super) fn walk_record_from(&mut self, record: usize, from: &Expression<'a>) {
        let entry = if let Some((other, object, Items::Entries)) = self.iterated(from)
            && matches!(self.form(other), Form::Map | Form::Record)
        {
            self.walk_keeper(object);
            let slots = [Slot::Key(other), Slot::Element(other)];
            Some(slots.map(|slot| self.slot(slot)))
        } else if let Some(list) = self.list(from)
            && let Some(entry) = self.entry_of(list)
        {
            self.walk_keeper(from);
            self.check_iterable(from, record);
            Some(entry.map(|(ty, _)| ty))
        } else {
            self.visit_iterable(from, false);
            None
        };
        let Some([name, value]) = entry else {
            if self.is_checking {
                self.drop_class(Some(record));
            }
            return;
        };
        if name.primitive() == Some(Primitive::String) {
            if name.is_text() {
                self.text("undefined");
            }
            let name = Ty {
                undefined: false,
                ..name
            };
            self.join(Slot::Key(self.kind(record)), name);
        } else if name.primitive() == Some(Primitive::Number) {
            self.join(Slot::Key(self.kind(record)), Ty::STRING);
            if self.is_checking {
                self.numbered.borrow_mut().insert(record);
            }
        } else if self.is_checking {
            self.drop_class(Some(record));
        }
        let to = Slot::Element(self.kind(record));
        self.join(to, value);
        self.check_fits(value, to, true);
        if self.is_checking {
            self.check_items(self.kind(record));
        }
    }

    /// Goes through `for (const name in object)`, and returns whether it is that.
    pub(super) fn walk_names(&mut self, it: &ForInStatement<'a>) -> bool {
        let Some(symbol) = name_variable(it) else {
            return false;
        };
        let record = self.record(&it.right);
        if self.is_tracked((self.module, symbol)) {
            let name = record.map_or(Ty::STRING, |record| self.slot(Slot::Key(record)));
            self.join(Slot::Variable((self.module, symbol)), name);
        }
        if record.is_none() {
            self.enumerated.extend(self.ty(&it.right).class);
            self.guarded(|this| walk::walk_for_in_statement(this, it));
            return true;
        }
        self.walk(&it.right);
        self.visit_statement(&it.body);
        true
    }

    /// The object and name that [`own_test`] finds, if `Object` is the global.
    pub(super) fn own_test<'e>(
        &self,
        it: &'e CallExpression<'a>,
    ) -> Option<(&'e Expression<'a>, &'e Expression<'a>)> {
        own_test(it).filter(|_| it.arguments.len() == 1 || self.is_global_call(it))
    }

    /// What a regular expression that a literal makes finds in a String, `null` or a list of
    /// Strings, and the type of its elements. For `matchAll`, it is a list of such lists.
    pub(super) fn matched(&self, it: &CallExpression<'a>) -> Option<Matched> {
        let call = match_call(it)?;
        let list = self.made(it.node_id.get())?;
        let changes = self.context.changes;
        let is_all = call.method == MatchMethod::MatchAll;
        // It would only find each match when the loop gets there.
        if changes.patterns || changes.strings || is_all && changes.last_match {
            return None;
        }
        let pattern = match call.pattern {
            Expression::RegExpLiteral(it) => Pattern::new(it),
            it => self.held_pattern(it)?.clone(),
        };
        let is_global = pattern.flags.contains('g');
        if is_all && !is_global {
            return None;
        }
        let inside = is_all.then(|| {
            let list = self
                .literals
                .by_node
                .get(&(self.module, it.node_id.get()))?;
            let inside = self.context.candidates.len() + self.literals.entries.get(list)?;
            (!self.dropped[inside]).then(|| self.kind(inside))
        });
        let of = inside.unwrap_or(Some(list))?;
        let is_every = call.method == MatchMethod::Match && is_global;
        let element = if is_every || !pattern.source.contains('(') {
            Ty::STRING
        } else {
            Ty::STRING.join(Ty::UNDEFINED)
        };
        let text = self.ty(call.text);
        if text == Ty::default() {
            return Some(Matched {
                ty: text,
                of,
                element,
                has_groups: false,
            });
        }
        let is_text = text.primitive() == Some(Primitive::String);
        let ty = if is_all {
            Ty::instance(list)
        } else {
            Ty::instance(list).join(Ty::NULL)
        };
        is_text.then_some(Matched {
            ty,
            of,
            element,
            has_groups: !is_every,
        })
    }

    /// Goes through a call that finds such lists.
    pub(super) fn walk_matched(&mut self, it: &CallExpression<'a>, matched: &Matched) {
        walk::walk_call_expression(self, it);
        // Also as long as the text isn't known, or the list would count as one that stays empty.
        self.join(Slot::Element(matched.of), matched.element);
        let Some(list) = matched.ty.class else {
            return;
        };
        if matched.of != list {
            self.join(Slot::Element(list), Ty::instance(matched.of));
        }
        if self.is_checking {
            self.check_items(self.kind(matched.of));
            if matched.of != list {
                self.check_items(self.kind(list));
            }
            if matched.has_groups {
                self.matches.push(matched.of);
            }
        }
    }

    /// The regular expression that a variable always holds.
    fn held_pattern(&self, it: &Expression<'a>) -> Option<&Pattern> {
        let Expression::Identifier(id) = it else {
            return None;
        };
        let (module, symbol) = self.symbol(id)?;
        self.context.modules[module].regexps.get(&symbol)
    }

    /// The list that splitting a String makes, and whether some of it can be `undefined`. It is no
    /// type at all as long as that of the String isn't known.
    pub(super) fn split_list(&self, it: &CallExpression<'a>) -> Option<(Ty, bool)> {
        let (text, separator) = split_call(it)?;
        let list = self.made(it.node_id.get())?;
        let changes = self.context.changes;
        let pattern = match &separator {
            Separator::Text(it) => self.held_pattern(it),
            Separator::Pattern(it) => Some(it),
        };
        let types = match &separator {
            Separator::Text(it) if pattern.is_none() => [self.ty(text), self.ty(it)],
            _ => [self.ty(text), Ty::STRING],
        };
        if changes.strings || pattern.is_some() && changes.patterns {
            return None;
        }
        if types.contains(&Ty::default()) {
            return Some((Ty::default(), false));
        }
        // Calling this on `undefined` throws, before it evaluates the separator.
        let is_text = types[0].is_string()
            || types[0].primitive() == Some(Primitive::String) && separator.has_no_effects();
        let has_groups = pattern.is_some_and(|it| it.source.contains('('));
        (is_text && types[1].is_string()).then_some((Ty::instance(list), has_groups))
    }
}

//! Gives a property of a tagged union several fields where its variants have values of different
//! types there, such as `value` in `{ kind: 'num', value: 1 }` and `{ kind: 'neg', value: expr }`.
//!
//! Each literal says which variant it makes, and where the program reads the property, tests of
//! `kind` have to say which one it can be there. Variants that some place doesn't tell apart share
//! a field. So the fields only hold values of one type more often than the property does.

use std::collections::BTreeSet;

use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;

use super::{Form, Kinds, Literals, Property, TO_JSON, Ty, Walker};

/// Comes before the text of the variant in the name of a field that isn't for all of them.
const MARK: char = '\0';

/// The name of the property that a field holds.
pub fn property_name(field: &str) -> &str {
    field.split(MARK).next().unwrap_or(field)
}

/// One of the fields of a property. It has a number like the names of properties do.
#[derive(Debug, Clone)]
pub(super) struct Part<'a> {
    /// The number of the property's name.
    name: usize,
    /// That of the property that says which variant an object is.
    tag: usize,
    /// What that holds in those with this field.
    texts: Vec<&'a str>,
}

/// The number of the field for a property of a variant that nothing makes yet.
pub(super) const NO_FIELD: usize = usize::MAX;

/// What an analysis finds out about the fields for the next one.
pub(super) enum Change {
    /// The literals each get a field for the property with the number `name` by the text that they
    /// give the property `tag`.
    Split {
        literals: Vec<usize>,
        name: usize,
        tag: usize,
    },
    /// The literals get one field for each property for good.
    Unsplit(Vec<usize>),
    /// Something reads one or the other field.
    Merge(usize, usize),
}

/// What an analysis notes for that.
#[derive(Default)]
pub(super) struct Noted {
    /// The kinds with a property that holds values of different types, and the number of its name.
    conflicts: BTreeSet<(usize, usize)>,
    /// The fields that something reads one of.
    same: BTreeSet<(usize, usize)>,
    /// The kinds whose fields something finds by the names of their properties.
    named: BTreeSet<usize>,
    /// The fields that the program reads of what an expression evaluates to, by its module and
    /// node, and the properties that they are for.
    reads: FxHashMap<(usize, NodeId), Vec<(usize, usize)>>,
}

impl<'a> Literals<'a> {
    /// The name of a field, which is different for each.
    pub(super) fn field_name(&self, field: usize) -> String {
        let name = self.names[field];
        match self.parts.get(&field) {
            Some(part) => format!("{name}{MARK}{}", part.texts[0]),
            None => name.to_owned(),
        }
    }

    /// The field in which a literal puts the value of the property with the number `name`.
    pub(super) fn field_of(&self, literal: usize, name: usize) -> usize {
        let record = self.records[literal].iter().flatten().copied();
        record
            .into_iter()
            .find(|field| self.property_of(*field) == name)
            .unwrap_or(name)
    }

    /// The number of the name of the property that a field holds.
    fn property_of(&self, field: usize) -> usize {
        self.parts.get(&field).map_or(field, |part| part.name)
    }

    fn text(&self, literal: usize, name: usize) -> Option<&'a str> {
        let mut texts = self.texts[literal].iter();
        let (_, text) = texts.find(|(of, _)| *of == name)?;
        Some(*text)
    }

    pub(super) fn change(&mut self, change: Change) {
        match change {
            Change::Split {
                literals,
                name,
                tag,
            } => {
                for literal in literals {
                    if let Some(text) = self.text(literal, tag) {
                        let field = self.part(name, tag, text);
                        self.replace(literal, |it| if it == name { field } else { it });
                    }
                }
            }
            Change::Unsplit(literals) => {
                for literal in literals {
                    let Some(record) = self.records[literal].take() else {
                        continue;
                    };
                    let names = record.into_iter().map(|it| self.property_of(it));
                    self.records[literal] = Some(names.collect());
                    self.unsplit.insert(literal);
                }
            }
            Change::Merge(one, other) => {
                // Another one may have been the same as one of these.
                let (one, other) = (self.merged(one), self.merged(other));
                if one == other {
                    return;
                }
                if let Some(part) = self.parts.get(&other).cloned()
                    && let Some(into) = self.parts.get_mut(&one)
                {
                    into.texts.extend(part.texts);
                }
                self.merged.insert(other, one);
                for literal in 0..self.records.len() {
                    self.replace(literal, |it| if it == other { one } else { it });
                }
            }
        }
    }

    fn merged(&self, mut field: usize) -> usize {
        while let Some(into) = self.merged.get(&field) {
            field = *into;
        }
        field
    }

    /// The field of the property `name` of objects whose `tag` holds this text.
    fn part(&mut self, name: usize, tag: usize, text: &'a str) -> usize {
        let is_it =
            |part: &Part<'_>| part.name == name && part.tag == tag && part.texts.contains(&text);
        let mut all = self.parts.iter();
        if let Some((field, _)) =
            all.find(|(field, part)| is_it(part) && !self.merged.contains_key(field))
        {
            return *field;
        }
        let field = self.names.len();
        self.names.push(self.names[name]);
        let texts = vec![text];
        self.parts.insert(field, Part { name, tag, texts });
        field
    }

    fn replace(&mut self, literal: usize, field: impl Fn(usize) -> usize) {
        for it in self.records[literal].iter_mut().flatten() {
            *it = field(*it);
        }
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// Notes the type that a property of a kind of object has now.
    pub(super) fn note_types(&mut self, kind: usize, name: usize, ty: Ty) {
        let kinds = [
            Kinds::NUMBER,
            Kinds::BOOLEAN,
            Kinds::STRING,
            Kinds::BIGINT,
            Kinds::UNKNOWN,
        ];
        let count = kinds.into_iter().filter(|it| ty.others.has(*it)).count();
        let is_function = ty.class.is_some_and(|it| self.form(it) == Form::Function);
        if (ty.is_mixed || count + usize::from(ty.class.is_some()) > 1) && !is_function {
            self.noted.get_mut().conflicts.insert((kind, name));
        }
    }

    /// The field that a property is in, of an object of a kind that has these fields.
    pub(super) fn field_among(
        &self,
        fields: &[usize],
        kind: usize,
        it: Property<'_, 'a>,
        name: usize,
    ) -> Option<usize> {
        let parts = &self.literals.parts;
        let is_part = |field: &&usize| parts.get(field).is_some_and(|it| it.name == name);
        let mut all = fields.iter().filter(is_part).copied().peekable();
        if parts.is_empty() || all.peek().is_none() {
            return fields.contains(&name).then_some(name);
        }
        if fields.contains(&name) {
            self.noted.borrow_mut().conflicts.insert((kind, name));
            return Some(name);
        }
        let first = all.peek().copied();
        let narrowing = &self.here().narrowing;
        let object = it.object.node_id();
        let is_possible = |field: &usize| {
            let part = &parts[field];
            let tag = self.literals.names[part.tag];
            let mut texts = part.texts.iter();
            texts.any(|text| narrowing.allows(object, tag, text))
        };
        let mut possible = all.filter(is_possible);
        let field = match possible.next() {
            Some(field) => field,
            // Kinds may still become one that has it.
            None if !self.is_checking => return Some(NO_FIELD),
            // Nothing runs where it can't be any.
            None => first?,
        };
        let mut noted = self.noted.borrow_mut();
        noted.same.extend(possible.map(|other| (field, other)));
        let reads = noted.reads.entry((self.module, object)).or_default();
        reads.retain(|(of, _)| *of != name);
        reads.push((name, field));
        Some(field)
    }

    /// Whether objects of a kind have several fields for a property.
    pub(super) fn is_split(&self, kind: usize) -> bool {
        let parts = &self.literals.parts;
        !parts.is_empty()
            && self
                .names(kind)
                .is_some_and(|fields| fields.iter().any(|it| parts.contains_key(it)))
    }

    /// Has the objects of a kind have one field for each property, as something finds those by
    /// their names. Returns whether that isn't so yet.
    pub(super) fn unsplit(&self, kind: usize) -> bool {
        let is_split = self.is_split(kind);
        if is_split {
            self.noted.borrow_mut().named.insert(kind);
        }
        is_split
    }

    /// What to change before the program is analysed again, if anything. `opened` has the literals
    /// whose objects could be in any value before this analysis.
    pub(super) fn changes(&self, opened: &BTreeSet<usize>) -> Vec<Change> {
        let mut noted = self.noted.borrow_mut();
        let same = std::mem::take(&mut noted.same).into_iter();
        let mut changes: Vec<Change> = same.map(|(one, other)| Change::Merge(one, other)).collect();
        if !changes.is_empty() {
            return changes;
        }
        let mut lost: BTreeSet<usize> = BTreeSet::new();
        for (kind, name) in std::mem::take(&mut noted.conflicts) {
            let kind = self.kind(kind);
            if self.literals.parts.contains_key(&name) {
                continue;
            }
            let was_open = opened.iter().any(|it| self.kind(*it) == kind);
            match self.split(kind, name).filter(|_| !was_open) {
                Some(change) => changes.push(change),
                // Only some of the literals are.
                None if self.is_split(kind) => {
                    lost.insert(kind);
                }
                None => {}
            }
        }
        if !changes.is_empty() {
            // What else happened may be because of the types that the properties had.
            return changes;
        }
        let opened = self.opened.iter().map(|it| self.kind(*it));
        let opened = opened.filter(|it| *it >= self.context.candidates.len());
        let searched = self.searched.iter().map(|(_, _, kind, _)| self.kind(*kind));
        let named = noted.named.iter().map(|it| self.kind(*it));
        let named = named.chain(opened).chain(searched);
        lost.extend(named.filter(|it| self.is_split(*it)));
        for kind in lost {
            let literals = self.all_of(kind);
            let literals: Vec<usize> = literals
                .filter(|it| !self.literals.unsplit.contains(it))
                .collect();
            if !literals.is_empty() {
                changes.push(Change::Unsplit(literals));
            }
        }
        changes
    }

    /// The literals of a kind, also those that are dropped.
    fn all_of(&self, kind: usize) -> impl Iterator<Item = usize> {
        let count = self.context.candidates.len();
        let all = 0..self.literals.forms.len();
        all.filter(move |literal| self.kind(count + literal) == kind)
    }

    /// How to have several fields for a property of a kind of object, if literals make all of them
    /// and each says which variant it is of.
    fn split(&self, kind: usize, name: usize) -> Option<Change> {
        if kind < self.context.candidates.len()
            || self.form(kind) != Form::Object
            || matches!(self.literals.names[name], TO_JSON | "then")
        {
            return None;
        }
        let literals: Vec<usize> = self.all_of(kind).collect();
        let all = &self.literals;
        let is_plain = |it: &usize| {
            all.records[*it].is_some() && !all.spreads.contains(it) && !all.unsplit.contains(it)
        };
        if !literals.iter().all(is_plain) {
            return None;
        }
        let first = *literals.first()?;
        let own: Vec<usize> = literals
            .iter()
            .copied()
            .filter(|it| all.has(*it, all.field_of(*it, name)))
            .collect();
        let count = |tag: usize| {
            let texts = literals.iter().map(|it| all.text(*it, tag));
            texts.collect::<Option<Vec<_>>>()?;
            let texts: BTreeSet<&str> = own.iter().filter_map(|it| all.text(*it, tag)).collect();
            Some(texts.len()).filter(|it| *it > 1)
        };
        let (_, tag) = all.texts[first]
            .iter()
            .filter(|(tag, _)| *tag != name && !all.assigned.contains(all.names[*tag]))
            .filter_map(|(tag, _)| Some((count(*tag)?, *tag)))
            // The first of those that tell most apart.
            .rev()
            .max_by_key(|(count, _)| *count)?;
        own.iter()
            .any(|it| all.has(*it, name))
            .then_some(Change::Split {
                literals: own,
                name,
                tag,
            })
    }

    /// The names of the fields that literals give properties, and that the program reads, with the
    /// module and node of each.
    pub(super) fn split_names(&self) -> Vec<(usize, NodeId, (String, String))> {
        let mut found: Vec<(usize, NodeId, usize)> = Vec::new();
        for made in &self.objects {
            let own = made.names.iter();
            let own = own.filter(|field| self.literals.parts.contains_key(field));
            found.extend(own.map(|field| (made.module, made.node, *field)));
        }
        for ((module, object), reads) in &self.noted.borrow().reads {
            found.extend(reads.iter().map(|(_, field)| (*module, *object, *field)));
        }
        let names = |field: usize| {
            let name = self.literals.names[field].to_owned();
            (name, self.literals.field_name(field))
        };
        let found = found.into_iter();
        found
            .map(|(module, node, field)| (module, node, names(field)))
            .collect()
    }
}

impl Literals<'_> {
    fn has(&self, literal: usize, name: usize) -> bool {
        self.records[literal]
            .as_ref()
            .is_some_and(|record| record.contains(&name))
    }
}

/// The fields that properties of what an expression evaluates to are in, by the name of the
/// property, if there are several for it. The same for what a literal makes.
pub type Splits = FxHashMap<NodeId, Vec<(String, String)>>;

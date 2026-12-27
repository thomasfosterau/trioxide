//! Which objects code can assign or delete properties of whose names it calculates.
//!
//! `errors[field] = message` could be an assignment to any property of any object. But a program's
//! types say more: if `errors` is a `Record<string, string>`, TypeScript lets no object go there that
//! has a property with something else than a String. So it isn't one that has a Number, even though
//! the translation doesn't know what `errors` is.

use trioxide_types::Sorts;

use super::{Key, Kinds, Slot, Ty, Walker};

/// The kinds of dictionaries that code assigns or deletes properties of: a bit for each number of
/// [`Sorts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Dictionaries(u32);

impl Dictionaries {
    /// Those that hold only these sorts of values. All sorts stand for any object.
    pub fn of(sorts: Sorts) -> Self {
        Self(1 << sorts.number())
    }

    /// Any object.
    pub fn any() -> Self {
        Self::of(Sorts::ALL)
    }

    /// Whether code does this at all.
    pub fn has_any(self) -> bool {
        self != Self::default()
    }

    /// Adds others. Returns whether they are new.
    pub fn add(&mut self, others: Self) -> bool {
        let before = *self;
        self.0 |= others.0;
        *self != before
    }

    fn sorts(self) -> impl Iterator<Item = Sorts> {
        let all = (0..32).filter(move |it| self.0 >> it & 1 == 1);
        all.filter_map(Sorts::of_number)
    }
}

/// The sorts of values that something of this type can be.
fn sorts_of(ty: Ty) -> Sorts {
    if ty.others.has(Kinds::UNKNOWN) {
        return Sorts::ALL;
    }
    let is_object = ty.class.is_some() || ty.is_mixed || ty.others.has(Kinds::FACE);
    [
        (ty.others.has(Kinds::NUMBER), Sorts::NUMBERS),
        (ty.others.has(Kinds::BOOLEAN), Sorts::BOOLEANS),
        (ty.others.has(Kinds::STRING), Sorts::STRINGS),
        (ty.others.has(Kinds::BIGINT), Sorts::BIGINTS),
        (is_object, Sorts::OBJECTS),
    ]
    .into_iter()
    .filter(|(is_one, _)| *is_one)
    .fold(Sorts::NONE, |all, (_, it)| all.join(it))
}

impl Walker<'_, '_, '_> {
    /// Whether objects of a kind, or instances of a family of classes, can be one of these.
    pub(super) fn may_be_one(&self, kind: usize, dictionaries: Dictionaries) -> bool {
        if !dictionaries.has_any() {
            return false;
        }
        if dictionaries.sorts().any(|it| it == Sorts::ALL) {
            return true;
        }
        let first = self.context.candidates.len();
        if kind < first {
            let fields = self.context.families.fields(kind).iter().enumerate();
            let slots = fields
                .filter(|(_, (key, _))| matches!(key, Key::Public(_)))
                .map(|(field, _)| Slot::Field(kind, field));
            return self.may_hold(slots.collect(), dictionaries);
        }
        // Each literal counts by itself: `{}` may be a dictionary that has become of one kind with
        // objects that can't be, because a variable holds either.
        let records = self.literals.records.iter().enumerate();
        records
            .filter(|(it, _)| !self.dropped[first + it] && self.kind(first + it) == kind)
            .any(|(_, names)| {
                let Some(names) = names else {
                    return true;
                };
                let slots = names.iter().map(|it| Slot::Field(kind, *it));
                self.may_hold(slots.collect(), dictionaries)
            })
    }

    /// Whether one of these dictionaries can have what all these properties hold.
    fn may_hold(&self, slots: Vec<Slot>, dictionaries: Dictionaries) -> bool {
        let held: Vec<Ty> = slots.into_iter().map(|it| self.slot(it)).collect();
        dictionaries.sorts().any(|sorts| {
            held.iter().all(|ty| {
                let is_nullish = *ty != Ty::default() && sorts_of(*ty) == Sorts::NONE;
                is_nullish || !sorts_of(*ty).is_disjoint(sorts)
            })
        })
    }
}

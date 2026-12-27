//! Object literals in compiled code, which remember the shape of the objects they make.

use std::cell::{Cell, OnceCell};

use crate::{
    Object, PropertyKey, Value,
    properties::{Extended, Shape},
};

/// How many shapes of objects before a literal's properties are added it remembers.
const SHAPES: usize = 4;
/// How many it can find in all. One that sees more doesn't gain from remembering them.
const MOST_FOUND: usize = 16;

/// One object literal in the program, whose keys are all fixed.
#[derive(Debug)]
pub struct Literal {
    keys: Vec<PropertyKey>,
    /// The shape its objects have, once it made one. Stays empty if a key is an array index, or
    /// there twice.
    shape: Cell<Option<&'static Shape>>,
    /// If these are the properties after a spread, where they went.
    after: OnceCell<Box<After>>,
}

/// Where properties go that a literal has after a spread, by what was there before.
#[derive(Debug, Default)]
struct After {
    known: [Cell<Option<&'static Extended>>; SHAPES],
    /// How many it has found.
    found: Cell<usize>,
}

impl After {
    #[inline]
    fn find(&self, before: &'static Shape) -> Option<&'static Extended> {
        let mut known = self.known.iter().filter_map(Cell::get);
        known.find(|it| it.is_of(before))
    }
}

impl Literal {
    /// The literal with these keys, which lives as long as the program. For
    /// [`literal!`](crate::literal!).
    pub fn new(keys: Vec<PropertyKey>) -> &'static Self {
        crate::lasting::keep(Self {
            keys,
            shape: Cell::new(None),
            after: OnceCell::new(),
        })
    }

    pub(crate) fn keys(&self) -> &[PropertyKey] {
        &self.keys
    }

    /// The shape of the literal's objects, unless they have their keys for themselves.
    #[inline]
    pub(crate) fn shape(&self) -> Option<&'static Shape> {
        self.shape.get().or_else(|| self.find_shape())
    }

    #[cold]
    fn find_shape(&self) -> Option<&'static Shape> {
        self.shape.set(Shape::of_literal(&self.keys));
        self.shape.get()
    }
}

/// The [`Literal`] with the given keys.
#[macro_export]
macro_rules! literal {
    ($($key:expr),* $(,)?) => {{
        ::std::thread_local!(
            static LITERAL: $crate::Made<$crate::Literal> = const { $crate::Made::new() }
        );
        LITERAL.with(|literal| {
            literal.get_or(|literal| literal.set($crate::Literal::new(::std::vec![$($key),*])))
        })
    }};
}

/// An object literal whose properties are all plain values, given in the order of its keys.
#[inline]
pub fn object_literal<const N: usize>(literal: &'static Literal, values: [Value; N]) -> Object {
    // The object is newer than its values, so it can't be what closes a cycle.
    if let Some(shape) = literal.shape() {
        return Object::with_shape(shape, values);
    }
    let object = Object::new();
    for (key, value) in literal.keys.iter().zip(values) {
        object.literal_property(key.clone(), value);
    }
    object
}

/// Adds properties of a literal that come after a spread. Nothing else has seen the object.
#[inline]
pub fn extend_literal<const N: usize>(
    object: &Object,
    literal: &'static Literal,
    values: [Value; N],
) {
    let after = literal.after.get_or_init(Box::default);
    let before = object.literal_shape();
    if let Some(before) = before
        && let Some(known) = after.find(before)
    {
        object.extend_literal(known, values);
        return;
    }
    for (key, value) in literal.keys.iter().zip(values) {
        object.literal_property(key.clone(), value);
    }
    let found = after.found.get();
    if let (Some(before), Some(shape)) = (before, object.literal_shape())
        && found < MOST_FOUND
        && let Some(extended) = Extended::find(before, shape, &literal.keys)
    {
        after.known[found % SHAPES].set(Some(crate::lasting::keep(extended)));
        after.found.set(found + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::{extend_literal, object_literal};
    use crate::{Object, Value, inspect};

    fn make(first: f64, second: f64) -> [Object; 3] {
        let values = || [Value::number(first), Value::number(second)];
        [
            object_literal(literal!["b".into(), "a".into()], values()),
            object_literal(literal!["b".into(), "b".into()], values()),
            object_literal(literal!["b".into(), "1".into()], values()),
        ]
    }

    #[test]
    fn later_objects_are_like_the_first() {
        let first = make(1.0, 2.0);
        let second = make(3.0, 4.0);
        let show = |objects: [Object; 3]| objects.map(|object| inspect(&object.into()));
        assert_eq!(
            show(first),
            ["{ b: 1, a: 2 }", "{ b: 2 }", "{ '1': 2, b: 1 }"]
        );
        assert_eq!(
            show(second),
            ["{ b: 3, a: 4 }", "{ b: 4 }", "{ '1': 4, b: 3 }"]
        );
    }

    #[test]
    fn properties_after_a_spread_replace_and_follow_those_before() {
        let extend = |names: &[&str], value: f64| {
            let object = Object::new();
            for name in names {
                object.literal_property((*name).into(), Value::Null);
            }
            let keys = literal!["b".into(), "c".into(), "b".into(), "d".into()];
            let values = [value, value + 1.0, value + 2.0, value + 3.0];
            extend_literal(&object, keys, values.map(Value::number));
            inspect(&object.into())
        };
        for value in [1.0, 5.0] {
            let [b, c, d] = [value + 2.0, value + 1.0, value + 3.0];
            assert_eq!(extend(&[], value), format!("{{ b: {b}, c: {c}, d: {d} }}"));
            assert_eq!(
                extend(&["d", "a", "b"], value),
                format!("{{ d: {d}, a: null, b: {b}, c: {c} }}")
            );
            assert_eq!(
                extend(&["1", "c"], value),
                format!("{{ '1': null, c: {c}, b: {b}, d: {d} }}")
            );
        }
    }
}

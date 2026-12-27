//! Object literals in compiled code, which remember the shape of the objects they make.

use std::cell::Cell;

use crate::{Object, PropertyKey, Value, properties::Shape};

/// One object literal in the program, whose keys are all fixed.
#[derive(Debug)]
pub struct Literal {
    keys: Vec<PropertyKey>,
    /// The shape its objects have, once it made one. Stays empty if a key is an array index, or
    /// there twice.
    shape: Cell<Option<&'static Shape>>,
}

impl Literal {
    /// The literal with these keys, which lives as long as the program. For
    /// [`literal!`](crate::literal!).
    pub fn new(keys: Vec<PropertyKey>) -> &'static Self {
        crate::lasting::keep(Self {
            keys,
            shape: Cell::new(None),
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

#[cfg(test)]
mod tests {
    use super::object_literal;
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
}

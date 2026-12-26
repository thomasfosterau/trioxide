//! What a program declares its variables and the results of `JSON.parse` to be.
//!
//! The passes before this print no types. So for `JSON.parse`, `trioxide` writes a description of the
//! type as the second argument of the call: `n`, `s` and `b` for a Number, String and Boolean, `[…]`
//! for arrays, `{name:…,…}` for objects, `^2.` for the third array or object in the description,
//! `(ns{…})` for a Number, String or this object, `(f{…})` for `false` or this object, `(t{…})` for
//! `true`, `*` for anything, then `~` if it can be `null` and
//! `?` if a property can be left out. The names of variables end in one of the first three after [`TYPE`].

use oxc_ast::ast::{Argument, CallExpression, Expression};

use crate::structs::{Primitive, is_inherited, is_json_call};

/// What separates a variable's name from its type.
const TYPE: &str = "$trioxide_";

/// The name of a variable that is declared to be of the type that `letter` stands for.
pub fn typed_name(name: &str, letter: char) -> String {
    format!("{name}{TYPE}{letter}")
}

/// A variable's name without its type.
pub fn untyped_name(name: &str) -> &str {
    name.split_once(TYPE).map_or(name, |(name, _)| name)
}

/// What a variable is declared to be, if it isn't `undefined`. Passes number the names of
/// variables that they copy, and derive names for others from them in different ways.
pub fn declared_primitive(name: &str) -> Option<Primitive> {
    let (_, rest) = name.split_once(TYPE)?;
    let ty = match rest.chars().next()? {
        'n' => Primitive::Number,
        's' => Primitive::String,
        'b' => Primitive::Boolean,
        _ => return None,
    };
    let is_copy = |number: &str| !number.is_empty() && number.bytes().all(|it| it.is_ascii_digit());
    (rest.len() == 1 || rest[1..].strip_prefix('_').is_some_and(is_copy)).then_some(ty)
}

/// The type of a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared<'t> {
    pub shape: DeclaredShape<'t>,
    pub is_nullable: bool,
    pub is_optional: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclaredShape<'t> {
    Any,
    Primitive(Primitive),
    /// With what is a number for the array itself: its place among all arrays and objects of the
    /// type.
    Array(usize, Box<Declared<'t>>),
    Object(usize, Vec<(&'t str, Declared<'t>)>),
    /// The array or object with this number, which is somewhere else in the type.
    Same(usize),
    /// Any of these, or an array or object.
    Union(Vec<DeclaredPrimitive>, Box<Declared<'t>>),
}

/// A primitive value in a union.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclaredPrimitive {
    Any(Primitive),
    /// Only this Boolean.
    Only(bool),
}

/// The text that `JSON.parse` is given, and the type that the program declares for the result.
pub fn json_parse<'e, 'a>(
    it: &'e CallExpression<'a>,
) -> Option<(&'e Expression<'a>, Declared<'a>)> {
    let [text, Argument::StringLiteral(description)] = &it.arguments[..] else {
        return None;
    };
    if !is_json_call(it, "parse") {
        return None;
    }
    let description = description.value.as_str()?.strip_prefix("trioxide:")?;
    let mut reader = Reader {
        rest: description,
        count: 0,
    };
    let declared = reader.declared()?;
    let is_known = |part: &Declared<'_>| part.place().is_none_or(|it| it < reader.count);
    let is_whole =
        reader.rest.is_empty() && reader.count > 0 && declared.parts().into_iter().all(is_known);
    Some((text.as_expression()?, is_whole.then_some(declared)?))
}

struct Reader<'t> {
    rest: &'t str,
    /// How many arrays and objects there are so far.
    count: usize,
}

impl<'t> Reader<'t> {
    fn goes_past(&mut self, text: char) -> bool {
        let rest = self.rest.strip_prefix(text);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    fn declared(&mut self) -> Option<Declared<'t>> {
        let first = self.rest.chars().next()?;
        self.goes_past(first);
        let number = self.count;
        let shape = match first {
            '*' => DeclaredShape::Any,
            'n' => DeclaredShape::Primitive(Primitive::Number),
            's' => DeclaredShape::Primitive(Primitive::String),
            'b' => DeclaredShape::Primitive(Primitive::Boolean),
            '[' => {
                self.count += 1;
                let element = Box::new(self.declared()?);
                self.goes_past(']').then_some(())?;
                DeclaredShape::Array(number, element)
            }
            '{' => {
                self.count += 1;
                let mut properties = Vec::new();
                loop {
                    let (name, rest) = self.rest.split_once(':')?;
                    self.rest = rest;
                    properties.push((name, self.declared()?));
                    if !self.goes_past(',') {
                        break;
                    }
                }
                self.goes_past('}').then_some(())?;
                if properties.iter().any(|(name, _)| is_inherited(name)) {
                    return None;
                }
                DeclaredShape::Object(number, properties)
            }
            '^' => {
                let (number, rest) = self.rest.split_once('.')?;
                self.rest = rest;
                DeclaredShape::Same(number.parse().ok()?)
            }
            '(' => {
                let mut primitives = Vec::new();
                let part = loop {
                    let only = [('f', false), ('t', true)];
                    if let Some((_, it)) = only.into_iter().find(|(it, _)| self.goes_past(*it)) {
                        primitives.push(DeclaredPrimitive::Only(it));
                        continue;
                    }
                    let member = self.declared()?;
                    match member.shape {
                        DeclaredShape::Primitive(it) => {
                            primitives.push(DeclaredPrimitive::Any(it));
                        }
                        _ => break member,
                    }
                };
                self.goes_past(')').then_some(())?;
                part.place()?;
                DeclaredShape::Union(primitives, Box::new(part))
            }
            _ => return None,
        };
        Some(Declared {
            shape,
            is_nullable: self.goes_past('~'),
            is_optional: self.goes_past('?'),
        })
    }
}

impl Declared<'_> {
    /// This and what is in it, with every array and object in the order of their numbers.
    pub fn parts(&self) -> Vec<&Self> {
        let mut parts = vec![self];
        match &self.shape {
            DeclaredShape::Array(_, it) | DeclaredShape::Union(_, it) => parts.extend(it.parts()),
            DeclaredShape::Object(_, properties) => {
                parts.extend(properties.iter().flat_map(|(_, it)| it.parts()));
            }
            DeclaredShape::Any | DeclaredShape::Primitive(_) | DeclaredShape::Same(_) => {}
        }
        parts
    }

    /// The number of this array or object, if it is described here.
    pub fn number(&self) -> Option<usize> {
        match self.shape {
            DeclaredShape::Array(number, _) | DeclaredShape::Object(number, _) => Some(number),
            _ => None,
        }
    }

    /// The number of the array or object that this can be.
    pub fn place(&self) -> Option<usize> {
        match &self.shape {
            DeclaredShape::Array(number, _)
            | DeclaredShape::Object(number, _)
            | DeclaredShape::Same(number) => Some(*number),
            DeclaredShape::Union(_, part) => part.place(),
            DeclaredShape::Any | DeclaredShape::Primitive(_) => None,
        }
    }
}

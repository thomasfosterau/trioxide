//! What a program declares the results of `JSON.parse` to be.
//!
//! `trioxide` writes a description of the type as the second argument of the call, as the passes
//! before this print no types: `n`, `s` and `b` for a Number, String and Boolean, `[…]` for arrays,
//! `{name:…,…}` for objects, `*` for anything, then `~` if it can be `null` and `?` if a property
//! can be left out.

use oxc_ast::ast::{Argument, CallExpression, Expression};

use crate::structs::{Primitive, is_inherited, is_json_call};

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
    let is_whole = reader.rest.is_empty() && reader.count > 0;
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
            DeclaredShape::Array(_, element) => parts.extend(element.parts()),
            DeclaredShape::Object(_, properties) => {
                parts.extend(properties.iter().flat_map(|(_, it)| it.parts()));
            }
            DeclaredShape::Any | DeclaredShape::Primitive(_) => {}
        }
        parts
    }

    /// The number of this array or object.
    pub fn number(&self) -> Option<usize> {
        match self.shape {
            DeclaredShape::Array(number, _) | DeclaredShape::Object(number, _) => Some(number),
            DeclaredShape::Any | DeclaredShape::Primitive(_) => None,
        }
    }
}

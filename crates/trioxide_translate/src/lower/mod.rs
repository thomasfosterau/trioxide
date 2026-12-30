//! Lowering: Rust source text for each module.

mod array_views;
mod assign;
mod awaits;
mod bigints;
mod callbacks;
mod caught;
mod class;
mod closures;
mod collections;
pub mod constants;
mod dates;
mod deriving;
mod expression;
mod faces;
mod function;
mod generators;
mod globals;
mod integers;
mod iterables;
mod json;
mod list_views;
mod moves;
mod records;
mod renewed;
mod runs;
mod scripts;
mod shared_rounds;
mod stack_texts;
mod statement;
mod strings;
mod structs;
mod views;
mod with_names;
mod workers;
mod writers;

use std::{cell::RefCell, fmt::Write as _};

use oxc_ast::ast::{
    Argument, Expression, IdentifierReference, PropertyKey as AstPropertyKey, Statement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan as _, Span};
use oxc_str::JSStr;
use oxc_syntax::{
    node::NodeId,
    number::ToJsString as _,
    symbol::{SymbolFlags, SymbolId},
};
use rustc_hash::{FxHashMap, FxHashSet};
use trioxide_common::{Diagnostic, ModuleId};
use trioxide_types::BuiltInClass;

use array_views::Items;
use writers::{TextPart, Writer};

use crate::{
    CODE, Program, Target,
    analysis::{
        Capture, Elements, FrameId, FrameKind, FunctionPlace, PROGRAM, Storage, Type, Variable,
    },
    declared::untyped_name,
    infallible,
    module::{ExportEntry, Graph, ImportName, Module, Resolved},
    namespaces::Namespaces,
    no_results, patterns,
    statics::{function_name, is_member},
    with_statements::ScopedName,
};

const HEADER: &str = "//! Compiled from TypeScript by trioxide. Do not edit.\n";

/// Generated code is written to be close to its source, not to please lints.
const ALLOW: &str = "#![allow(warnings, clippy::all)]\n";

/// A Rust expression for a JavaScript one.
#[derive(Debug, Clone)]
struct Ex {
    code: String,
    ty: Type,
    kind: Kind,
    /// Whether it needs no parentheses as an operand.
    is_simple: bool,
    /// Whether when it is evaluated makes no difference.
    is_pure: bool,
    /// The `js::Value` that a proven Number or Boolean is taken out of.
    boxed: Option<Box<Ex>>,
    /// The Rust literal of a String literal of only ASCII characters.
    text: Option<String>,
    /// The integer that a Number is made of, which needs no parentheses.
    integer: Option<Integer>,
    /// `ToInt32` of a Number or `undefined`, if that takes less than making the Number.
    word: Option<String>,
    /// The code for the `js::Part`s that a String is the concatenation of.
    parts: Option<Vec<TextPart>>,
    /// See [`TextPart::written`].
    written: Option<Box<str>>,
    /// The String that this is a part of, and the call that makes that part of it.
    cut: Option<Box<Cut>>,
    /// How to look at the value where it is stored.
    stored: Option<Stored>,
    /// How to only get the code unit of a String that has at most one.
    unit: Option<Unit>,
    /// The code for the `js::Tag` that a String, or what may be `undefined`, is.
    tag: Option<String>,
    /// What a reference points into.
    borrows: Option<Lender>,
    /// Code for the value as a `js::Path`, which is where it is stored if it can be. It has to be
    /// used before any other code of the program runs.
    path: Option<String>,
    /// Whether it is the array of what an argument like `...values` passes.
    is_spread: bool,
    /// Whether it is a reference to such values instead, see `slices`.
    is_slice: bool,
    /// Whether it points into something that is freed at the end of the Rust statement.
    is_fleeting: bool,
    /// Whether it is a Rust closure on the stack, or a reference to one, see `analysis::passed`.
    is_closure: bool,
}

/// What holds something that a reference points into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lender {
    /// The instance in a variable.
    Variable(SymbolId),
    /// `this`, or the list that a loop goes through: what lasts longer than all that is declared
    /// in its scope.
    Scope,
}

/// Code for a part of a String.
#[derive(Debug, Clone)]
struct Cut {
    /// The String as a `&js::JsString`, if that is there as long as what is in scope now, or as an
    /// owned `js::JsString`.
    text: String,
    /// The same as a `&js::JsString` that is there until the end of the Rust statement.
    looked_at: String,
    is_lasting: bool,
    /// The method of `js::StackText`, and its other arguments.
    method: &'static str,
    arguments: String,
}

/// Code for an `Option<u16>`, the code unit of `text[index]`.
#[derive(Debug, Clone)]
struct Unit {
    code: String,
    /// Whether without one it is the empty String, and not `undefined`.
    or_empty: bool,
}

/// A reference to the variable or field that holds a value, if `value`, a reference to it, is one
/// to a copy of what is there.
fn holder_of(value: &str) -> String {
    let is_name = |it: &str| it.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let holder = value.strip_prefix('&').and_then(|copy| {
        if let Some(variable) = copy.strip_suffix(".value()") {
            return is_name(variable).then_some(variable);
        }
        let field = copy.strip_suffix(".get()")?;
        let (_, name) = field.rsplit_once('.')?;
        is_name(name).then_some(field)
    });
    holder.map_or_else(|| value.to_owned(), |holder| format!("&{holder}"))
}

/// Code around something that looks at a value where it is stored, which saves a copy and with
/// it counting another reference. Nothing in it may run code of the program, which could change
/// what is stored.
#[derive(Debug, Clone, Default)]
struct Stored {
    open: String,
    /// What the value is called in there: a reference to it, or the value of a variable.
    place: String,
    close: String,
}

impl Stored {
    /// `code`, which uses the place, with what has to be around it.
    fn wrap(&self, code: &str) -> String {
        format!("{}{code}{}", self.open, self.close)
    }

    /// The same for what `looking`, the start of a call in this place, passes on as `it`.
    fn within(&self, looking: &str, place: &str) -> Self {
        Self {
            open: format!("{}{looking}|it| Ok(", self.open),
            place: place.to_owned(),
            close: format!("))?{}", self.close),
        }
    }
}

/// A Rust expression for an integer.
#[derive(Debug, Clone)]
enum Integer {
    /// An `i32`.
    Signed(String),
    /// A `u32`.
    Unsigned(String),
    /// An `i64` that is a Number too.
    Wide(String),
    /// An `f64` that is proven to be an integer.
    Proven(String),
    /// A literal.
    Literal(f64),
    /// A `js::OptionalInteger`, whose integer or `undefined` the value is, or for a Number NaN.
    Optional(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// An owned value.
    Owned,
    /// A Rust variable.
    Variable(Option<SymbolId>),
    /// A `&js::Value`.
    Reference,
}

/// Whether a variable in a binding keeps the instance that it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lasts {
    /// It could get another one.
    Changes,
    /// It does, but code could read it before it has one.
    OnceInitialized,
    /// It does, and has it whenever something reads it.
    Initialized,
}

impl Ex {
    /// An owned `js::Value`.
    fn value(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            ty: Type::Any,
            kind: Kind::Owned,
            is_simple: true,
            is_pure: false,
            boxed: None,
            text: None,
            integer: None,
            word: None,
            parts: None,
            written: None,
            cut: None,
            stored: None,
            unit: None,
            tag: None,
            borrows: None,
            path: None,
            is_spread: false,
            is_slice: false,
            is_fleeting: false,
            is_closure: false,
        }
    }

    /// What a reference into this value points into.
    fn lender(&self) -> Option<Lender> {
        match self.kind {
            Kind::Variable(symbol) => symbol.map(Lender::Variable),
            _ => self.borrows,
        }
    }

    /// Where the value is stored, or otherwise the value itself.
    fn place(&self) -> Stored {
        self.stored.clone().unwrap_or_else(|| Stored {
            place: self.looked_at().unwrap_or_else(|| self.operand()),
            ..Stored::default()
        })
    }

    fn undefined() -> Self {
        Self::value("js::Value::Undefined").pure()
    }

    fn reference(code: impl Into<String>) -> Self {
        Self {
            kind: Kind::Reference,
            ..Self::value(code).pure()
        }
    }

    /// An `f64` expression that may need parentheses.
    fn number(code: impl Into<String>) -> Self {
        Self {
            ty: Type::Number,
            is_simple: false,
            ..Self::value(code)
        }
    }

    /// The Number that an integer is.
    fn integer(integer: Integer) -> Self {
        let code = match &integer {
            Integer::Signed(code) | Integer::Unsigned(code) => format!("f64::from({code})"),
            Integer::Wide(code) => format!("({code} as f64)"),
            Integer::Proven(code) => code.clone(),
            Integer::Literal(value) => number_literal(*value),
            Integer::Optional(code) => format!("{code}.number()"),
        };
        Self {
            integer: Some(integer),
            ..Self::number(code).simple()
        }
    }

    /// `ToInt32` of a Number, as an `i32`.
    fn to_int32(&self) -> String {
        match &self.integer {
            Some(Integer::Signed(code)) => format!("({code})"),
            Some(Integer::Unsigned(code)) => format!("({code}).cast_signed()"),
            Some(Integer::Wide(code)) => format!("({code} as i32)"),
            Some(Integer::Proven(code)) => format!("(js::known_integer({code}) as i32)"),
            Some(Integer::Literal(value)) => {
                format!("({}_i32)", literal_to_uint32(*value).cast_signed())
            }
            Some(Integer::Optional(code)) => format!("{code}.to_int32()"),
            None if let Some(code) = &self.word => code.clone(),
            None => format!("js::number_to_int32({})", self.code),
        }
    }

    /// `ToUint32` of a Number, as a `u32`.
    fn to_uint32(&self) -> String {
        match &self.integer {
            Some(Integer::Signed(code)) => format!("({code}).cast_unsigned()"),
            Some(Integer::Unsigned(code)) => format!("({code})"),
            Some(Integer::Wide(code)) => format!("({code} as u32)"),
            Some(Integer::Proven(code)) => format!("(js::known_integer({code}) as u32)"),
            Some(Integer::Literal(value)) => {
                format!("{}_u32", literal_to_uint32(*value))
            }
            Some(Integer::Optional(code)) => format!("{code}.to_int32().cast_unsigned()"),
            None if let Some(code) = &self.word => format!("{code}.cast_unsigned()"),
            None => format!("js::number_to_uint32({})", self.code),
        }
    }

    /// A `bool` expression that may need parentheses.
    fn boolean(code: impl Into<String>) -> Self {
        Self {
            ty: Type::Boolean,
            is_simple: false,
            ..Self::value(code)
        }
    }

    /// A `js::OptionalNumber`, `js::OptionalBoolean` or `js::OptionalString`, as `ty` says.
    fn optional(ty: Type, code: impl Into<String>) -> Self {
        Self {
            ty,
            ..Self::value(code)
        }
    }

    /// `ToNumber` of one that is `undefined` or a Number, and others as they are.
    fn defined(&self) -> Self {
        if self.ty != Type::OptionalNumber {
            return self.clone();
        }
        let number = match &self.integer {
            Some(Integer::Optional(code)) => Self::integer(Integer::Optional(code.clone())),
            _ => Self {
                word: self.word.clone(),
                ..Self::number(self.to_number()).simple()
            },
        };
        if self.is_pure { number.pure() } else { number }
    }

    fn simple(mut self) -> Self {
        self.is_simple = true;
        self
    }

    fn pure(mut self) -> Self {
        self.is_pure = true;
        self
    }

    /// The same value, which is proven to always be of type `ty`.
    fn known(self, ty: Type) -> Self {
        if ty.is_optional() && self.ty == Type::Any {
            let code = self.represented_as(ty);
            return Self {
                is_pure: self.is_pure,
                ..Self::optional(ty, code)
            }
            .boxed(self);
        }
        if self.ty.is_optional() && self.ty.defined() == ty {
            return self.known_defined();
        }
        if let (Type::Any, Type::BigInt(width)) = (self.ty, ty) {
            let known = Self::bigint(width, self.in_width(width));
            return if self.is_pure { known.pure() } else { known }.boxed(self);
        }
        if (self.ty, ty) == (Type::Any, Type::String) {
            return Self {
                ty,
                is_pure: self.is_pure,
                ..Self::reference(format!("js::known_string({})", self.by_ref()))
            }
            .boxed(self);
        }
        let function = match (self.ty, ty) {
            (Type::Any, Type::Number) => "known_number",
            (Type::Any, Type::Boolean) => "known_boolean",
            _ => return self,
        };
        Self {
            ty,
            is_pure: self.is_pure,
            ..Self::value(format!("js::{function}({})", self.by_ref()))
        }
        .boxed(self)
    }

    /// The value of one that the program found not to be `undefined`.
    fn known_defined(self) -> Self {
        let operand = self.operand();
        match self.ty {
            Type::OptionalBoolean => Self::boolean(format!("{operand}.is_true()")).simple(),
            Type::OptionalString => Self {
                ty: Type::String,
                is_pure: self.is_pure,
                tag: self.tag.clone(),
                ..Self::reference(format!("{operand}.known_text()"))
            }
            .boxed(self),
            Type::OptionalNumber if let Some(Integer::Optional(code)) = &self.integer => Self {
                is_pure: self.is_pure,
                ..Self::wide(format!("{code}.integer()"))
            },
            Type::OptionalBigInt(width) => Self {
                is_pure: self.is_pure,
                ..Self::bigint(width, format!("{operand}.integer()"))
            },
            _ => self.defined(),
        }
    }

    /// The property of `object` that `site` names, which is proven to be of type `ty`.
    fn property(object: &Self, site: &str, ty: Type) -> Self {
        let value = Self::member(object, site);
        if ty != Type::Number {
            return value.known(ty);
        }
        let code = match object.stored_path() {
            Some(path) => format!("{path}.number({site})?"),
            None => format!("js::get_number_at({}, {site})?", object.by_ref()),
        };
        Self::number(code).simple().boxed(value)
    }

    /// The property of `object` that `site` names.
    fn member(object: &Self, site: &str) -> Self {
        if site == self::site("length") {
            return Self::value(match object.stored_path() {
                Some(path) => format!("{path}.length()?"),
                None => format!("js::get_length({})?", object.by_ref()),
            });
        }
        let code = match object.stored_path() {
            Some(path) => format!("{path}.get({site})?"),
            None => format!("js::get_v_at({}, {site})?", object.by_ref()),
        };
        let path = object.as_path().map(|path| format!("{path}.at({site})?"));
        Self::value(code).with_path(path)
    }

    /// The private element of `object` with this name.
    fn private_member(object: &Self, name: &str) -> Self {
        let code = match object.stored_path() {
            Some(path) => format!("{path}.get_private({name})?"),
            None => format!("js::private_get({}, {name})?", object.by_ref()),
        };
        let path = object.as_path();
        Self::value(code).with_path(path.map(|path| format!("{path}.private({name})?")))
    }

    /// The property of `object` under the key that `property` is, a reference to which can be
    /// evaluated without changing any value but Numbers if `is_quiet`.
    fn plain_element(object: &Self, property: &Self, is_quiet: bool) -> Self {
        let is_index = property.is_whole() || matches!(property.integer, Some(Integer::Literal(_)));
        let (at, property) = match property.whole().filter(|_| is_index) {
            Some(index) => ("_at", index),
            None => ("", property.as_operand()),
        };
        let code = match object.stored_path().filter(|_| is_quiet) {
            Some(path) => format!("{path}.get_element{at}({property})?"),
            None => format!("js::get_element{at}({}, {property})?", object.by_ref()),
        };
        let path = object.as_path().filter(|_| is_quiet);
        let path = path.map(|path| format!("{path}.element{at}({property})?"));
        Self::value(code).with_path(path)
    }

    fn with_path(self, path: Option<String>) -> Self {
        Self { path, ..self }
    }

    /// Code for the value as a `js::Path`, if evaluating it otherwise makes a copy.
    fn stored_path(&self) -> Option<&str> {
        match &self.boxed {
            Some(value) => value.stored_path(),
            None => self.path.as_deref(),
        }
    }

    /// Code for the value as a `js::Path`, if it is stored somewhere and stays there.
    fn as_path(&self) -> Option<String> {
        if let Some(value) = &self.boxed {
            return value.as_path();
        }
        let is_place = matches!(self.kind, Kind::Variable(_) | Kind::Reference);
        let path = self.path.clone();
        path.or_else(|| {
            (is_place && !self.is_fleeting && self.ty == Type::Any)
                .then(|| format!("js::Path::of({})", self.by_ref()))
        })
    }

    /// The element of `object` at an index, which is proven to be of type `ty`. `items` are
    /// those of `object`, if it is a typed array, and `is_quiet` is as for
    /// [`plain_element`](Self::plain_element).
    fn element(
        object: &Self,
        index: &Self,
        items: Option<&Items>,
        ty: Type,
        is_quiet: bool,
    ) -> Self {
        let value = Self::plain_element(object, index, is_quiet);
        let are_bigints = items.is_some_and(|it| it.elements.are_bigints());
        if are_bigints && index.ty != Type::Number {
            return value.known(ty);
        }
        let is_index =
            index.ty == Type::Number || items.is_some() && index.ty == Type::OptionalNumber;
        if !are_bigints && (!is_index || ty.defined() != Type::Number) {
            return value.known(ty);
        }
        let elements = items.map(|it| it.elements);
        let element = if let Some(element) = elements.and_then(Elements::representation) {
            let (holder, index) = (holder_of(&object.by_ref()), index.any_index());
            let code = match items.and_then(|it| it.view.as_ref()) {
                Some(view) => format!("{view}.get({holder}, {index})?"),
                None => format!("js::get_typed_element::<{element}>({holder}, {index})?"),
            };
            if are_bigints {
                Self::optional(Type::OptionalBigInt(crate::bigints::Width::Wide), code)
            } else if elements.and_then(Elements::small_range).is_some() {
                Self::optional_integer(code)
            } else {
                let word = || match items.and_then(|it| it.view.as_ref()) {
                    Some(view) => format!("{view}.word({holder}, {index})?"),
                    None => format!("js::get_typed_word::<{element}>({holder}, {index})?"),
                };
                Self {
                    word: matches!(element, "i32" | "u32").then(word),
                    ..Self::optional(Type::OptionalNumber, code)
                }
            }
        } else if is_quiet && object.stored_path().is_some() {
            // The object stays where it is.
            let code = format!("js::OptionalNumber::declared(&{})?", value.code);
            Self::optional(Type::OptionalNumber, code)
        } else {
            let code = format!(
                "js::get_number_element({}, {})?",
                object.by_ref(),
                index.to_number()
            );
            Self::optional(Type::OptionalNumber, code)
        };
        element.known(ty).boxed(value)
    }

    fn boxed(self, value: Self) -> Self {
        Self {
            boxed: Some(Box::new(value)),
            ..self
        }
    }

    /// As an owned `js::Value`.
    fn owned(&self) -> String {
        if let Some(value) = &self.boxed {
            return value.owned();
        }
        match (self.ty, self.kind) {
            (Type::Number, _) => format!("js::Value::number({})", self.code),
            (Type::Boolean, _) => format!("js::Value::boolean({})", self.code),
            (Type::BigInt(_), _) => {
                format!("js::Value::from(js::BigInt::from({}))", self.code)
            }
            (Type::OptionalNumber | Type::OptionalBoolean | Type::OptionalBigInt(_), _) => {
                format!("{}.value()", self.operand())
            }
            (Type::String, _) => format!("js::Value::String({})", self.string_owned()),
            (Type::OptionalString, _) => format!("{}.value()", self.string_owned()),
            (Type::BuiltIn(_), _) => format!("js::JsValue::to_value({})", self.own_ref()),
            (_, Kind::Owned) => self.code.clone(),
            (_, Kind::Variable(_) | Kind::Reference) => format!("{}.clone()", self.code),
        }
    }

    /// As a reference to what is in the type of its own that a class has.
    fn own_ref(&self) -> String {
        match self.kind {
            Kind::Reference => self.code.clone(),
            _ => format!("&{}", self.operand()),
        }
    }

    /// As a `&js::Value`.
    fn by_ref(&self) -> String {
        if let Some(value) = &self.boxed {
            return value.by_ref();
        }
        match (self.ty, self.kind) {
            (Type::Any | Type::Unknown | Type::Instance(_) | Type::Mixed(_), Kind::Reference) => {
                self.code.clone()
            }
            (Type::Any | Type::Unknown | Type::Instance(_) | Type::Mixed(_), _) => {
                format!("&{}", self.code)
            }
            (Type::String, Kind::Variable(_)) => format!("&*js::lent(&{})", self.operand()),
            (Type::OptionalString, Kind::Variable(_)) => format!("&*{}.lent()", self.operand()),
            (Type::String, Kind::Reference) if !self.is_fleeting => {
                format!("&*js::lent({})", self.code)
            }
            (Type::OptionalString, Kind::Reference) if !self.is_fleeting => {
                format!("&*{}.lent()", self.operand())
            }
            _ => format!("&{}", self.owned()),
        }
    }

    /// [`by_ref`](Self::by_ref) for an operation that only looks at the value, which often is a
    /// Number: nothing has to be called to drop that then.
    fn passing(&self) -> String {
        if let Some(value) = &self.boxed {
            return value.passing();
        }
        if self.is_made() {
            format!("&*js::passing({})", self.code)
        } else {
            self.by_ref()
        }
    }

    /// Whether it is a value of any type that this code makes, and so has to drop.
    fn is_made(&self) -> bool {
        self.boxed.is_none()
            && self.kind == Kind::Owned
            && matches!(self.ty, Type::Any | Type::Unknown)
            && self.code.ends_with([')', '?', '}'])
            && !["js::Value::", "js::passed("]
                .iter()
                .any(|it| self.code.starts_with(it))
    }

    /// As a `js::Operand`: a Number, Boolean or String as it is, for a function that is generic
    /// over them.
    fn as_operand(&self) -> String {
        match self.ty {
            Type::Number | Type::Boolean => self.code.clone(),
            Type::String if self.boxed.is_none() => match self.kind {
                Kind::Reference => self.code.clone(),
                _ => format!("&{}", self.operand()),
            },
            Type::BuiltIn(_) => self.own_ref(),
            _ => self.passing(),
        }
    }

    /// The code as an operand of an operator or the receiver of a method.
    fn operand(&self) -> String {
        if self.is_simple && !is_block(&self.code) {
            self.code.clone()
        } else {
            format!("({})", self.code)
        }
    }

    /// As a `bool`: `ToBoolean`.
    fn condition(&self) -> String {
        match self.ty {
            Type::Boolean if is_block(&self.code) => format!("({})", self.code),
            Type::Boolean => self.code.clone(),
            Type::Number if let Some(Integer::Wide(code)) = &self.integer => {
                format!("({code} != 0)")
            }
            Type::Number => format!("js::number_to_boolean({})", self.code),
            Type::OptionalNumber if let Some(Integer::Optional(code)) = &self.integer => {
                format!("{code}.is_true()")
            }
            Type::BigInt(_) => format!("({} != 0)", self.operand()),
            ty if ty.is_optional() || matches!(ty, Type::Mixed(_)) => {
                format!("{}.is_true()", self.operand())
            }
            Type::String => format!("!{}.is_empty()", self.operand()),
            Type::Instance(ty) if ty.is_nullable => format!("{}.is_object()", self.operand()),
            Type::Instance(_) if self.is_pure => "true".to_owned(),
            Type::Instance(_) => format!("({{ let _ = {}; true }})", self.code),
            _ if let Some(rest) = self.code.strip_prefix("js::regexp_test_in(") => {
                format!("js::regexp_is_match_in({rest}")
            }
            _ => match self.stored_path() {
                Some(path) => format!("{path}.is_true()"),
                None => format!("js::to_boolean({})", self.passing()),
            },
        }
    }

    /// As an `f64`: `ToNumber`.
    fn to_number(&self) -> String {
        match self.ty {
            Type::Number => self.code.clone(),
            Type::Boolean => format!("f64::from({})", self.code),
            Type::OptionalNumber => match &self.integer {
                Some(Integer::Optional(code)) => format!("{code}.number()"),
                _ => format!("{}.number()", self.operand()),
            },
            Type::OptionalString => format!("{}.number()", self.operand()),
            _ => format!("js::to_number({})?", self.by_ref()),
        }
    }

    /// In the representation of a variable of type `ty`.
    /// Code for the `js::Tag` that this is, if that needs no search.
    fn as_tag(&self) -> Option<String> {
        if self.tag.is_some() {
            return self.tag.clone();
        }
        if let Some(text) = &self.text {
            return Some(tag_of(text));
        }
        (self.code == "js::Value::Undefined").then(|| undefined(Type::Tag).to_owned())
    }

    /// The same for something to look for among values of that type, which it needn't be one of.
    fn sought_as(&self, ty: Type) -> String {
        let looked = self.looked_at().or_else(|| {
            (self.ty == Type::String && self.kind != Kind::Owned && self.text.is_none())
                .then(|| self.string_ref())
        });
        let is_text = looked.is_some();
        let text = match looked {
            Some(text) => format!("js::OptionalString::of_text({text})"),
            None => format!("&{}", self.represented_as(Type::OptionalString)),
        };
        match ty {
            Type::Tag | Type::OptionalTag if self.as_tag().is_none() => {
                format!("&js::Tag::sought(&crate::TAGS, {text})")
            }
            Type::OptionalString if is_text => text,
            Type::OptionalString if self.ty == ty && self.kind != Kind::Owned => self.string_ref(),
            Type::Any | Type::Unknown => self.by_ref(),
            _ => format!("&{}", self.represented_as(ty)),
        }
    }

    fn represented_as(&self, ty: Type) -> String {
        match (ty, self.ty) {
            (Type::Tag | Type::OptionalTag, _) => self.as_tag().unwrap_or_else(|| {
                let text = self.represented_as(Type::OptionalString);
                format!("js::Tag::of_string(&crate::TAGS, &{text})")
            }),
            (Type::Integer, _) => self.to_whole(),
            (Type::OptionalInteger, _) => self.as_optional_integer(),
            (Type::BigInt(width), _) => self.in_width(width),
            (Type::Number, _) => self.to_number(),
            (Type::Boolean, _) => self.condition(),
            (Type::String, Type::OptionalString) => match self.kind {
                Kind::Owned => format!("{}.known_string()", self.operand()),
                _ => format!("{}.known_text().clone()", self.operand()),
            },
            (Type::Instance(ty), _) => self.as_instance(ty),
            // One of them has no instances.
            (Type::Mixed(to), Type::Mixed(from)) if to != from => {
                format!("{}.recast()", self.as_mixed())
            }
            (Type::Mixed(_), _) => self.as_mixed(),
            (Type::BuiltIn(from), Type::BuiltIn(to)) if from == to => match self.kind {
                Kind::Owned => self.code.clone(),
                _ => format!("{}.clone()", self.operand()),
            },
            (Type::BuiltIn(BuiltInClass::Date), _) => {
                format!("js::OwnDate::from({})", self.owned())
            }
            (Type::OptionalNumber, Type::OptionalNumber)
            | (Type::OptionalBoolean, Type::OptionalBoolean) => self.code.clone(),
            (ty, _) if ty.is_optional() && self.code == "js::Value::Undefined" => {
                undefined(ty).to_owned()
            }
            (Type::OptionalBigInt(width), _) => self.as_optional_bigint(width),
            (Type::OptionalNumber, Type::Number) => {
                format!("js::OptionalNumber::from({})", self.code)
            }
            (Type::OptionalNumber, Type::Mixed(_)) => {
                format!("{}.declared_number()?", self.operand())
            }
            (Type::OptionalNumber, _) => {
                format!("js::OptionalNumber::declared({})?", self.passing())
            }
            (Type::OptionalBoolean, Type::Boolean) => {
                format!("js::OptionalBoolean::from({})", self.code)
            }
            (Type::OptionalBoolean, Type::Mixed(_)) => {
                format!("{}.declared_boolean()?", self.operand())
            }
            (Type::OptionalBoolean, _) => {
                format!("js::OptionalBoolean::declared({})?", self.passing())
            }
            (Type::OptionalString, Type::String) => {
                format!("js::OptionalString::from({})", self.string_owned())
            }
            (Type::String, Type::String) | (Type::OptionalString, Type::OptionalString) => {
                self.string_owned()
            }
            (Type::String, Type::Mixed(_)) => format!("{}.known_text().clone()", self.operand()),
            (Type::String, _) => format!("js::into_string({})", self.owned()),
            (Type::OptionalString, Type::Mixed(_)) => {
                format!("{}.declared_text()?", self.operand())
            }
            (Type::OptionalString, _) => {
                format!("js::OptionalString::declared({})?", self.owned())
            }
            (Type::Any, Type::Instance(_) | Type::Mixed(_)) => self.clone().handed().code,
            _ => self.owned(),
        }
    }
}

/// The `js::Tag` of a text, given as a Rust literal.
fn tag_of(text: &str) -> String {
    format!("const {{ js::Tag::of(&crate::TAGS, {text}) }}")
}

/// What a Rust variable of this type holds before it gets its first value, which nothing reads.
fn blank(ty: Type) -> &'static str {
    match ty {
        Type::Number => "f64::NAN",
        Type::Integer | Type::BigInt(_) => "0",
        Type::Boolean => "false",
        ty => undefined(ty),
    }
}

/// `undefined` in the representation of an optional type.
fn undefined(ty: Type) -> &'static str {
    match ty {
        Type::BuiltIn(BuiltInClass::Date) => "js::OwnDate::UNDEFINED",
        Type::OptionalNumber => "js::OptionalNumber::UNDEFINED",
        Type::OptionalInteger => "js::OptionalInteger::UNDEFINED",
        Type::OptionalBoolean => "js::OptionalBoolean::Undefined",
        Type::OptionalString => "js::OptionalString::UNDEFINED",
        Type::OptionalBigInt(_) => "js::OptionalBigInt::UNDEFINED",
        Type::Tag | Type::OptionalTag => "js::Tag::UNDEFINED",
        _ => "js::Value::Undefined",
    }
}

/// Whether Rust would read `code` as a statement where a statement can start.
fn is_block(code: &str) -> bool {
    code.starts_with(['{', '\'']) || code.starts_with("if ") || code.starts_with("match ")
}

/// Somewhere `break` and `continue` can go, or that they have to pass.
#[derive(Debug)]
enum Jump {
    Target {
        id: u32,
        labels: Vec<String>,
        is_loop: bool,
        /// Whether `break` without a label stops here.
        is_breakable: bool,
        /// The iterator to close when the statement is left early.
        iterator: Option<String>,
        /// Whether the loop's body is in a block that `continue` breaks out of.
        continue_block: bool,
        is_broken: bool,
        is_continued: bool,
    },
    /// The closure or block a `try` statement runs its body in.
    Boundary {
        exits: Exits,
        /// The loop whose iteration this is: continuing it just returns.
        iteration_of: Option<u32>,
    },
}

/// How control leaves a boundary, other than by completing or throwing.
#[derive(Debug, Default)]
struct Exits {
    returns: bool,
    breaks: Vec<u32>,
    continues: Vec<u32>,
}

impl Exits {
    fn is_empty(&self) -> bool {
        !self.returns && self.breaks.is_empty() && self.continues.is_empty()
    }
}

/// How the code being generated suspends and returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Body {
    is_async: bool,
    is_generator: bool,
    is_derived_constructor: bool,
    /// How it represents what it returns. `Any` unless it is called directly.
    returns: Type,
    /// What it yields as it is, for loops that get that. Other generators yield any value.
    yields: Option<Type>,
    /// Whether it is a generator that gives what it yields to the body of a loop, `loop_body`,
    /// instead of suspending.
    runs_loop: bool,
    /// Whether that body is behind a pointer, because the generator can go through its own.
    is_recursive: bool,
    /// Whether this is in a closure for the body of a loop, which never suspends.
    is_in_loop: bool,
    /// Whether it is called directly, with what it captures as parameters.
    is_direct: bool,
    /// Whether it is on the stack of the code around it, whose variables it refers to.
    is_passed: bool,
    /// Whether it is async, and something else starts it.
    is_started: bool,
    /// Whether it returns what a call gives that its own caller can [await](awaits::async_kinds).
    passes_on: bool,
    /// The kind that it is of, if all of those return promises and it isn't async.
    settles: Option<crate::structs::StructId>,
    /// What the caller does with it.
    results: crate::structs::Results,
    /// Whether it returns a promise as a `js::Task`.
    gives_task: bool,
    /// Whether it adds what it returns to `joined_text`, a `js::TextWriter`.
    is_joined: bool,
    /// Whether that is the text of what [calls](writers) it, and all that it returns.
    is_writer: bool,
    /// The type of `this`, for a method that is called directly, with `this` as a parameter.
    receiver: Option<Type>,
    /// Whether `argument_count` is a parameter.
    is_counted: bool,
    /// Whether it is a constructor that [makes](Lowerer::makes) the object.
    /// `None` once the code for that is there.
    makes: Option<Maker>,
    /// Whether that isn't all of its code, so that it has to return the object at the end.
    has_made: bool,
}

/// A constructor that makes the object itself, all at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Maker {
    /// A `function`, which can be called without `new` too.
    Function,
    Class,
}

impl Body {
    const PLAIN: Self = Self {
        is_async: false,
        is_generator: false,
        is_derived_constructor: false,
        returns: Type::Any,
        yields: None,
        runs_loop: false,
        is_recursive: false,
        is_in_loop: false,
        is_direct: false,
        is_passed: false,
        is_started: false,
        passes_on: false,
        settles: None,
        results: crate::structs::Results::Value,
        gives_task: false,
        is_joined: false,
        is_writer: false,
        receiver: None,
        is_counted: false,
        makes: None,
        has_made: false,
    };

    fn suspends(self) -> bool {
        !self.runs_loop && !self.is_in_loop && self.can_wait()
    }

    /// Whether code that isn't part of it can run in the middle of it.
    fn can_wait(self) -> bool {
        self.is_async || self.is_generator
    }
}

/// An optional chain being lowered.
#[derive(Debug)]
struct Chain {
    label: String,
    /// What it evaluates to when it stops early.
    otherwise: &'static str,
}

/// The Rust names of what modules use of each other.
struct ProgramNames {
    /// The Rust functions of each module that direct calls call.
    direct: Vec<FxHashMap<NodeId, String>>,
    /// Those of them that also have a copy that adds what they return to a text.
    writers: Vec<FxHashMap<NodeId, Writer>>,
    /// Those that other modules call.
    shared: FxHashSet<FunctionPlace>,
    /// The functions that can await a call of themselves, or go through what their own code
    /// yields.
    recursive: FxHashSet<FunctionPlace>,
    /// The generators that loops go through without an object.
    looped: FxHashSet<FunctionPlace>,
    /// How the generators that are called directly run.
    generators: generators::Generators,
    /// The async functions that start without a promise's object somewhere.
    joined: FxHashSet<FunctionPlace>,
    /// Those whose promises a function without an object returns, whose caller can await them.
    passed_on: FxHashSet<FunctionPlace>,
    /// The kinds of functions without objects that can be async.
    async_kinds: FxHashSet<crate::structs::StructId>,
    structs: Vec<structs::StructNames>,
}

/// Lowers one module.
struct Lowerer<'g, 'a> {
    graph: &'g Graph<'a>,
    module: &'g Module<'a>,
    /// Where the module is in the graph.
    place: usize,
    cyclic: &'g FxHashSet<ModuleId>,
    /// The namespace objects that the program uses.
    namespaces: &'g Namespaces,
    /// Whether the program uses `import()`.
    is_dynamic: bool,
    /// Whether there are globals only the library can use.
    has_hidden_globals: bool,
    frame: FrameId,
    /// Concatenations that the function returns, and the variable that each starts with; and
    /// uses of variables as what it returns.
    consumed: Vec<(NodeId, SymbolId)>,
    /// The variables that others have references into, which can't give away what they hold.
    lenders: FxHashSet<SymbolId>,
    /// The variables that gave away what they held.
    empty: FxHashSet<SymbolId>,
    /// The array and object literals that may take over what they copy first.
    renewed: Vec<NodeId>,
    /// See [`Writer::variables`], for the function that is lowered.
    text_variables: Vec<SymbolId>,
    /// Whether it lowers a function again, whose own functions are there already.
    is_copying: bool,
    body: Body,
    jumps: Vec<Jump>,
    chains: Vec<Chain>,
    /// The lists of resources `using` declarations add to.
    disposables: Vec<String>,
    /// The calls that an `await` is of, which are lowered as a part of that.
    awaited: FxHashSet<NodeId>,
    /// The calls of generators that need no object, until they are lowered, with the coroutine
    /// that each gets, and where it puts instances that it yields, unless its code runs as part of
    /// the caller's.
    generating: RefCell<FxHashMap<NodeId, generators::Runs>>,
    /// The expression being lowered whose value goes where any can be, though it is an instance.
    own: Option<NodeId>,
    /// What objects of literals hold for their functions that are Rust functions.
    held: FxHashMap<crate::structs::StructId, Vec<closures::Held>>,
    /// The objects that hold it, by the frames of those functions.
    holders: FxHashMap<FrameId, crate::structs::StructId>,
    next_id: u32,
    /// Functions and constants at the top level of the module.
    items: String,
    /// The code for each regular expression among them, and its flags: what the macros take.
    regexps: FxHashMap<(String, String), String>,
    /// The functions among them that read properties of structs by names that the program
    /// calculates, or compare them, by whether they get tags.
    by_name: FxHashMap<
        (
            crate::structs::StructId,
            bool,
            Option<oxc_syntax::operator::BinaryOperator>,
        ),
        String,
    >,
    /// The functions among them that give what constants hold: regular expressions without objects.
    held_patterns: FxHashMap<SymbolId, String>,
    /// The variables that are constants among them.
    constants: FxHashSet<SymbolId>,
    /// What the promises are for that constants [hold](crate::analysis::Analysis::held).
    tasks: FxHashMap<SymbolId, Type>,
    /// The names of items.
    item_names: crate::names::Names,
    /// Names that other modules can use.
    names: &'g ProgramNames,
    /// Those that make an instance and call its constructor, by the constructor.
    new_names: FxHashMap<NodeId, String>,
    /// The constructors that make the object.
    makers: FxHashMap<NodeId, Maker>,
    /// The frames whose `this` is an instance of a struct.
    struct_frames: FxHashMap<FrameId, crate::structs::StructId>,
    /// The private names of the classes without objects, with their values.
    unused_private_names: Vec<(usize, String)>,
    /// The private names that code uses.
    used_private_names: RefCell<FxHashSet<usize>>,
    /// Names of generated variables that are in scope, by frame.
    generated: crate::names::Names,
    errors: Vec<Diagnostic>,
    uses_import_meta: bool,
    /// Where the value of the next pattern comes from.
    destructured: Destructured,
    /// The iterators of the array patterns around what is lowered, in this function.
    patterns: Vec<String>,
    /// The call of `map` whose list is only joined, and the separator.
    joined: Option<(NodeId, String)>,
    /// The call whose promise the function around it returns, if its own caller can await that.
    passed_on: Option<NodeId>,
    /// Whether this is a part of a class, which is strict in any code.
    is_in_class: bool,
    /// The strings whose code units the loops around here have at hand.
    views: Vec<views::View>,
    /// The typed arrays whose elements the loops around here have at hand.
    array_views: Vec<array_views::ArrayView>,
    /// The same for lists.
    list_views: Vec<list_views::ListView>,
    /// What is known of the lists in the loops around here.
    rounds: Vec<list_views::Rounds>,
    /// Whether several threads could run what is lowered.
    is_shared: bool,
    /// The variables that hold a code unit for a String of at most one, and whether they are the
    /// empty String without one, and not `undefined`.
    units: FxHashMap<SymbolId, bool>,
    /// The variables that hold a reference to a field that nothing changes.
    borrowed: FxHashSet<SymbolId>,
    kept: Kept,
}

/// What a function keeps while it waits.
#[derive(Default)]
struct Kept {
    /// Its variables that are declared so far.
    symbols: Vec<SymbolId>,
    /// Other Rust variables.
    names: Vec<String>,
}

/// How errors refer to a value a pattern takes apart, which follows V8.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Destructured {
    /// A value inside another pattern: its first property is read without a check.
    #[default]
    Nested,
    /// A parameter.
    Parameter,
    /// This source text.
    Named(String),
}

/// What the threads of a program run.
pub struct Threads<'w> {
    /// The module of the library that sets up a worker.
    pub prelude: ModuleId,
    pub workers: &'w [ModuleId],
}

/// How a program runs more than once.
pub struct Copies<'p> {
    /// The modules that processes of it can start with.
    pub processes: &'p [ModuleId],
    /// `node:cluster`, if it uses that.
    pub cluster: Option<ModuleId>,
    /// How many threads run it as a server, with 0 for one on each core.
    pub server_threads: Option<usize>,
}

/// Declares what workers can run, and returns the function that runs a program with it.
fn declare_workers(
    graph: &Graph<'_>,
    threads: Option<&Threads<'_>>,
    missing: &[&str],
    main: &mut String,
) -> &'static str {
    let Some(threads) = threads else {
        return "js::run(";
    };
    let modules = module_table(graph, threads.workers);
    let _ = writeln!(
        main,
        "\nstatic WORKERS: js::Workers = js::Workers {{ hidden: &{missing:?}, prelude: \
         &{}::MODULE, modules: &[{}] }};",
        graph.module(threads.prelude).name,
        modules
    );
    "js::run_with_workers(&WORKERS, "
}

/// Declares the texts that tags stand for, if there are any.
fn tag_texts(graph: &Graph<'_>) -> String {
    let module = graph.0.first();
    let Some(tags) = module.map(|it| &it.analysis.structs.tags) else {
        return String::new();
    };
    if tags.is_empty() {
        return String::new();
    }
    let texts = tags
        .iter()
        .map(|text| format!("js::StaticText::new({}),", quote(text)));
    format!(
        "\nstatic TAGS: [js::StaticText; {}] = [{}];\n",
        tags.len(),
        texts.collect::<String>()
    )
}

/// Modules by their paths relative to the program's.
fn module_table(graph: &Graph<'_>, ids: &[ModuleId]) -> String {
    let modules = ids.iter().map(|id| {
        let path = quote(&graph.relative_path(*id));
        format!("({path}, &{}::MODULE)", graph.module(*id).name)
    });
    modules.collect::<Vec<_>>().join(", ")
}

/// Lowers every module.
pub fn program(
    graph: &mut Graph<'_>,
    entry: ModuleId,
    threads: Option<&Threads<'_>>,
    copies: &Copies<'_>,
    cyclic: &FxHashSet<ModuleId>,
    missing: &[&str],
    target: Target,
) -> Result<Program, Vec<Diagnostic>> {
    let Copies {
        processes,
        cluster,
        server_threads,
    } = *copies;
    let mut files = Vec::new();
    let mut errors = Vec::new();
    let mut main = format!("{HEADER}{ALLOW}\nuse trioxide_ecma as js;\n\n");
    for module in &graph.0 {
        let _ = writeln!(main, "mod {};", module.name);
    }
    let texts = tag_texts(graph);
    let run = declare_workers(graph, threads, missing, &mut main);
    // Each copy of a server runs it.
    let start = if server_threads.is_some() {
        "let program = |coroutine: js::Coroutine|"
    } else {
        &format!("{run}|coroutine|")
    };
    let _ = match target {
        Target::Native => write!(
            main,
            "\nfn main() -> ::std::process::ExitCode {{\n {start} async move {{\n"
        ),
        Target::Workers => write!(main, "{}", workers::start()),
    };
    if !texts.is_empty() {
        main.push_str("js::name_tags(&TAGS);\n");
    }
    if !missing.is_empty() {
        let _ = writeln!(main, "js::hide_globals(&{missing:?});");
    }
    let namespaces = graph.namespaces();
    let is_dynamic = threads.is_some()
        || !processes.is_empty()
        || graph.0.iter().any(Module::has_dynamic_import)
        || graph.has_other_orders();
    let entry = graph.0.iter().find(|module| module.id == entry);
    if !processes.is_empty() {
        if let Some(cluster) = cluster {
            let name = &graph.module(cluster).name;
            let _ = writeln!(
                main,
                "js::evaluate_module(&coroutine, &{name}::MODULE).await?;"
            );
        }
        let _ = writeln!(
            main,
            "js::evaluate_module(&coroutine, js::process_module(&[{}])?).await?;",
            module_table(graph, processes)
        );
    } else if let Some(entry) = entry.filter(|_| is_dynamic) {
        let _ = writeln!(
            main,
            "js::evaluate_module(&coroutine, &{}::MODULE).await?;",
            entry.name
        );
    }
    let statically_run = if is_dynamic { &[] } else { &graph.0[..] };
    for module in statically_run {
        let _ = writeln!(main, "{}::instantiate();", module.name);
    }
    for module in statically_run {
        let _ = if module.is_async {
            writeln!(main, "{}::evaluate(&coroutine).await?;", module.name)
        } else {
            writeln!(main, "{}::evaluate()?;", module.name)
        };
    }
    main.push_str("Ok(js::Value::Undefined)\n }");
    if let Some(threads) = server_threads {
        let _ = write!(
            main,
            ";\n js::allow_replicas({threads}, program);\n {run}program"
        );
    }
    main.push_str(")\n}\n");
    main.push_str(&tag_texts(graph));
    let calls = graph.0.iter();
    let calls = calls.flat_map(|module| {
        let dispatches = module.analysis.dispatches.values().flatten();
        let imported = module.analysis.imported_calls.values();
        imported.chain(dispatches.map(|(_, it)| it))
    });
    let mut names = ProgramNames {
        direct: Vec::new(),
        writers: Vec::new(),
        shared: calls.map(|it| (it.module, it.function)).collect(),
        recursive: awaits::recursive(graph),
        looped: awaits::looped(graph),
        generators: generators::Generators::of(graph),
        joined: awaits::joined(graph),
        passed_on: awaits::called_last(graph),
        async_kinds: awaits::async_kinds(graph),
        structs: Vec::new(),
    };
    // Each module's items, and its functions that make instances for objects.
    let mut own_names = Vec::new();
    for module in &graph.0 {
        let mut items = crate::names::Names::default();
        for own in ["instantiate", "evaluate", "namespace"] {
            items.unique(own.to_owned());
        }
        let (direct, new) = function::direct_names(&module.analysis, &mut items);
        names.direct.push(direct);
        own_names.push((items, new));
    }
    for (place, found) in writers::find(graph).into_iter().enumerate() {
        let mut found: Vec<_> = found.into_iter().collect();
        found.sort_unstable_by_key(|(id, _)| *id);
        let named = found.into_iter().map(|(id, variables)| {
            let name = format!("{}_into", names.direct[place][&id]);
            let name = own_names[place].0.variable(&name);
            (id, Writer { name, variables })
        });
        names.writers.push(named.collect());
    }
    if let Some(module) = graph.0.first() {
        for it in module.analysis.structs.all.iter() {
            // What the runtime declares needs no names here.
            let mut none = crate::names::Names::default();
            let items = own_names.get_mut(it.module);
            let items = items.map_or(&mut none, |(items, _)| items);
            let mut found = structs::StructNames::new(it, items);
            if it.is_family() {
                for class in &it.classes {
                    let items = &mut own_names[class.module].0;
                    found.classes.push(structs::ClassNames::new(class, items));
                }
            }
            names.structs.push(found);
        }
    }
    for ((place, module), (item_names, new_names)) in graph.0.iter().enumerate().zip(own_names) {
        let mut lowerer = Lowerer {
            graph,
            module,
            place,
            cyclic,
            namespaces: &namespaces,
            is_dynamic,
            has_hidden_globals: !missing.is_empty(),
            frame: PROGRAM,
            consumed: Vec::new(),
            lenders: FxHashSet::default(),
            empty: FxHashSet::default(),
            renewed: Vec::new(),
            text_variables: Vec::new(),
            is_copying: false,
            body: Body {
                is_async: module.is_async,
                ..Body::PLAIN
            },
            jumps: Vec::new(),
            chains: Vec::new(),
            disposables: Vec::new(),
            awaited: FxHashSet::default(),
            kept: Kept::default(),
            generating: RefCell::default(),
            own: None,
            held: FxHashMap::default(),
            holders: FxHashMap::default(),
            next_id: 0,
            items: String::new(),
            regexps: FxHashMap::default(),
            by_name: FxHashMap::default(),
            held_patterns: FxHashMap::default(),
            constants: FxHashSet::default(),
            tasks: FxHashMap::default(),
            item_names,
            names: &names,
            new_names,
            makers: FxHashMap::default(),
            struct_frames: FxHashMap::default(),
            unused_private_names: Vec::new(),
            used_private_names: RefCell::default(),
            generated: crate::names::Names::default(),
            errors: Vec::new(),
            uses_import_meta: false,
            destructured: Destructured::Nested,
            patterns: Vec::new(),
            joined: None,
            passed_on: None,
            is_in_class: false,
            views: Vec::new(),
            array_views: Vec::new(),
            list_views: Vec::new(),
            rounds: Vec::new(),
            is_shared: false,
            units: FxHashMap::default(),
            borrowed: FxHashSet::default(),
        };
        let source = lowerer.module();
        if lowerer.errors.is_empty() {
            files.push((module.name.clone(), source));
        }
        errors.append(&mut lowerer.errors);
    }
    let script = (target == Target::Workers).then(|| {
        // The program's own entry is what the target's imports.
        let mut targets = entry.into_iter().flat_map(|entry| entry.requests.values());
        let entry = targets.find(|id| !graph.module(**id).is_library);
        workers::entry(&entry.map_or_else(Vec::new, |entry| graph.exported_names(*entry)))
    });
    if errors.is_empty() {
        let (main, modules) = finish(main, files);
        Ok(Program {
            main,
            modules,
            script,
            features: Vec::new(),
            host: crate::library::natives(graph),
            has_commonjs: false,
            warnings: Vec::new(),
            shared: Vec::new(),
        })
    } else {
        Err(errors)
    }
}

/// Changes what only the Rust of the whole program shows, and formats it. `modules` are the names
/// and sources of its modules.
fn finish(main: String, modules: Vec<(String, String)>) -> (String, Vec<(String, String)>) {
    let mut files = Vec::new();
    let sources = std::iter::once((String::new(), main)).chain(modules);
    let sources: Vec<_> = sources.collect();
    for (name, source) in &sources {
        match syn::parse_file(source) {
            Ok(file) => files.push((name.clone(), file)),
            Err(error) => {
                debug_assert!(false, "generated Rust doesn't parse: {error}\n{source}");
            }
        }
    }
    let file_name = |name: String| format!("{name}.rs");
    if files.len() < sources.len() {
        // The Rust compiler says what is wrong with it.
        let mut sources = sources.into_iter();
        let main = sources.next().map(|(_, source)| source).unwrap_or_default();
        return (
            main,
            sources.map(|(name, it)| (file_name(name), it)).collect(),
        );
    }
    no_results::lower(&mut files);
    infallible::lower(&mut files);
    let mut files = files
        .iter()
        .map(|(name, it)| (name, prettyplease::unparse(it)));
    let main = files.next().map(|(_, source)| source).unwrap_or_default();
    (
        main,
        files
            .map(|(name, it)| (file_name(name.clone()), it))
            .collect(),
    )
}

impl<'g, 'a> Lowerer<'g, 'a> {
    /// Reports something that can't be compiled.
    fn unsupported(&mut self, span: Span, message: impl Into<String>) -> Ex {
        self.errors.push(
            Diagnostic::error(message)
                .with_code(CODE)
                .with_file(self.module.path)
                .with_label(span, None),
        );
        Ex::undefined()
    }

    fn type_of(&self, expression: &Expression<'a>) -> Type {
        let Module {
            analysis, scoping, ..
        } = &self.module;
        if self.own == Some(expression.node_id())
            && let Some(ty) = analysis.structs.faced.get(&expression.node_id())
        {
            return *ty;
        }
        match analysis.type_of(scoping, expression) {
            // They are kept as any value.
            Type::Numbers(_) | Type::BuiltIn(_) => Type::Any,
            ty => ty,
        }
    }

    /// The elements of a typed array of Numbers that an expression evaluates to.
    fn elements(&self, expression: &Expression<'a>) -> Option<Elements> {
        self.module
            .analysis
            .elements(&self.module.scoping, expression)
    }

    fn variable(&self, symbol: SymbolId) -> Option<Variable> {
        let analysis = &self.module.analysis;
        let variable = analysis.variables.get(&symbol).copied()?;
        if analysis.values.contains(&(self.frame, symbol)) {
            return Some(variable.as_value());
        }
        Some(variable)
    }

    fn symbol(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        self.module
            .scoping
            .get_reference(id.reference_id.get()?)
            .symbol_id()
    }

    /// The Rust name of a variable or private name where the code being generated uses it.
    fn name(&self, capture: Capture) -> String {
        let analysis = &self.module.analysis;
        if let Capture::Symbol(symbol) = capture
            && let Some(slot) = analysis.slots.get(&symbol)
        {
            let scope = self.name(Capture::Scope(analysis.variables[&symbol].frame));
            return format!("{scope}.slot({slot})");
        }
        analysis
            .statics
            .get(&capture)
            .or_else(|| analysis.frames[self.frame.0].names.get(&capture))
            .cloned()
            .unwrap_or_else(|| "unresolved".to_owned())
    }

    /// Whether a variable shares its binding with others.
    fn is_slot(&self, symbol: SymbolId) -> bool {
        self.module.analysis.slots.contains_key(&symbol)
    }

    fn js_name(&self, symbol: SymbolId) -> &'g str {
        untyped_name(self.module.scoping.symbol_name(symbol))
    }

    /// A temporary's name. Later temporaries can shadow it.
    fn temporary(&self, name: &str) -> String {
        self.module.analysis.frames[self.frame.0]
            .used
            .temporary(name)
    }

    /// The name of a generated variable that the program's own statements are nested in.
    fn unique(&mut self, name: &str) -> String {
        loop {
            let candidate = self.generated.unique(name.to_owned());
            if self.temporary(&candidate) == candidate {
                return candidate;
            }
        }
    }

    /// A number for a statement's label.
    fn id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    /// The frame whose `this` and `arguments` code here uses.
    fn own_frame(&self) -> FrameId {
        let frames = &self.module.analysis.frames;
        let mut frame = self.frame;
        while frames[frame.0].kind == FrameKind::Arrow {
            frame = frames[frame.0].parent.unwrap_or(PROGRAM);
        }
        frame
    }

    /// Whether `arguments` is a function's here, if no variable has the name.
    fn has_arguments(&self) -> bool {
        let own = self.own_frame();
        own != PROGRAM && !self.module.analysis.frames[own.0].is_script
    }

    /// Whether a name that no variable has is only known while the program runs.
    fn may_be_missing(&self, name: &str) -> bool {
        match name {
            "undefined" | "NaN" | "Infinity" => false,
            "arguments" => !self.has_arguments(),
            _ => true,
        }
    }

    /// Whether `this`, `arguments` and so on are in a shared binding here.
    fn is_shared(&self, what: Capture) -> bool {
        let own = self.own_frame();
        // Functions that are only called refer to `this`.
        own != self.frame && what != Capture::This
            || self.module.analysis.frames[own.0].shared.contains(&what)
    }

    /// Reads a variable.
    fn read(&mut self, symbol: SymbolId) -> Ex {
        let Some(variable) = self.variable(symbol) else {
            return self.read_import(symbol);
        };
        if let Some(pattern) = self.held_pattern(symbol) {
            return Ex::value(pattern);
        }
        let name = self.name(Capture::Symbol(symbol));
        if self.module.analysis.slices.contains(&symbol) {
            return Ex::value(format!("js::Value::Object({})", slice_array(&name)));
        }
        let is_reference = self.module.analysis.by_reference.contains(&symbol)
            || self.borrowed.contains(&symbol)
            || variable.frame != self.frame && !variable.stored().is_copied();
        if variable.is_held() && is_reference {
            return Ex {
                ty: variable.ty,
                borrows: Some(Lender::Variable(symbol)),
                is_closure: self.module.analysis.on_stack.parameters.contains(&symbol),
                ..Ex::reference(name)
            };
        }
        if let Some(or_empty) = self.units.get(&symbol) {
            return strings::unit_as(variable.ty, name, *or_empty).pure();
        }
        // Its value could change before it is used.
        let is_pure =
            variable.storage == Storage::Constant || !self.module.scoping.symbol_is_mutated(symbol);
        if let Some(range) = variable.range.filter(|_| variable.ty == Type::Number) {
            return match variable.storage {
                Storage::Local => Ex {
                    kind: Kind::Variable(Some(symbol)),
                    is_pure,
                    ..Ex::integer(Integer::Wide(name))
                },
                Storage::Cell | Storage::StaticCell => {
                    Ex::integer(Integer::Wide(format!("{name}.get()")))
                }
                Storage::Constant => Ex {
                    integer: Some(match i32::try_from(range.min) {
                        Ok(value) if range.min == range.max => Integer::Literal(value.into()),
                        _ => Integer::Proven(name.clone()),
                    }),
                    ..Ex::number(name).simple().pure()
                },
                Storage::Fixed => Ex {
                    is_pure,
                    ..Ex::known_whole(name)
                },
                Storage::Shared | Storage::Static => Ex::known_whole(format!("{name}.number()")),
            };
        }
        if variable.stored() == Type::OptionalInteger {
            return if variable.storage.is_cell() {
                Ex::optional_integer(format!("{name}.get()"))
            } else {
                Ex {
                    kind: Kind::Variable(Some(symbol)),
                    is_pure,
                    ..Ex::optional_integer(name)
                }
            };
        }
        if matches!(variable.stored(), Type::Tag | Type::OptionalTag) {
            let code = match variable.storage {
                Storage::Cell | Storage::StaticCell => format!("{name}.get()"),
                _ => name,
            };
            return Ex {
                is_pure: is_pure && !variable.storage.is_cell(),
                ..structs::tag_as(variable.ty, code)
            };
        }
        match variable.storage {
            Storage::Constant | Storage::Local | Storage::Fixed => Ex {
                code: name,
                ty: variable.ty,
                kind: Kind::Variable(Some(symbol)),
                is_simple: true,
                is_pure,
                boxed: None,
                text: None,
                integer: None,
                word: None,
                parts: None,
                written: None,
                cut: None,
                stored: None,
                unit: None,
                tag: None,
                borrows: None,
                path: None,
                is_spread: false,
                is_slice: false,
                is_fleeting: false,
                is_closure: false,
            },
            Storage::Cell | Storage::StaticCell => Ex {
                ty: variable.ty,
                ..Ex::value(format!("{name}.get()"))
            },
            Storage::Shared | Storage::Static if let Type::Instance(ty) = variable.ty => {
                let lasts = self.how_instance_lasts(self.module, symbol);
                self.read_instance(&name, self.js_name(symbol), variable.storage, ty, lasts)
            }
            Storage::Static if let ty @ Type::Mixed(_) = variable.ty => {
                Ex::of(ty, format!("{name}.with(js::MixedVariable::get)"))
            }
            Storage::Shared if let ty @ Type::Mixed(of) = variable.ty => {
                let of = self.type_name(of);
                Ex::of(ty, format!("{name}.mixed::<{of}>()"))
            }
            Storage::Shared | Storage::Static
                if variable.is_checked && !is_member(self.module.scoping.symbol_name(symbol)) =>
            {
                let key = quote(self.js_name(symbol));
                if self.is_lasting_binding(self.module, symbol) {
                    return Ex {
                        is_pure: false,
                        ..Ex::reference(format!("{name}.lasting_of({key})?"))
                    };
                }
                Ex::value(format!("{name}.get({key})?"))
                    .with_path(Some(format!("{name}.path_of({key})?")))
            }
            Storage::Shared | Storage::Static if variable.ty == Type::Number => Ex {
                ty: Type::Number,
                ..Ex::value(format!("{name}.number()"))
            },
            storage @ (Storage::Shared | Storage::Static)
                if variable.ty == Type::String && self.is_lasting_binding(self.module, symbol) =>
            {
                Ex {
                    borrows: (storage == Storage::Static).then_some(Lender::Scope),
                    ..Ex::reference(format!("{name}.lasting()")).known(Type::String)
                }
            }
            Storage::Shared | Storage::Static => {
                let value = Ex::value(format!("{name}.value()"));
                if variable.ty == Type::Any {
                    if self.is_lasting_binding(self.module, symbol) {
                        return Ex::reference(format!("{name}.lasting()"));
                    }
                    return value.with_path(Some(format!("{name}.path()")));
                }
                Ex {
                    ty: variable.ty,
                    ..Ex::value(value.represented_as(variable.ty))
                }
            }
        }
    }

    fn read_import(&mut self, symbol: SymbolId) -> Ex {
        let module = self.module;
        if let Some(helper) = module.helpers.get(&symbol) {
            return Ex::value(format!("js::{helper}()"));
        }
        let Some((specifier, import)) = module.imports.get(&symbol) else {
            return self.unsupported(Span::default(), "this name can't be compiled to Rust");
        };
        let Some(&target) = module.requests.get(specifier) else {
            return match (crate::library::native(specifier), import) {
                (Some(native), ImportName::Named(name)) => Ex::value(format!(
                    "js::native!({}, trioxide_host::{native}::{name})",
                    quote(name)
                )),
                _ => Ex::undefined(),
            };
        };
        let resolved = match import {
            ImportName::Namespace | ImportName::Required => Some(Resolved::Namespace(target)),
            ImportName::DeferredNamespace => Some(Resolved::DeferredNamespace(target)),
            ImportName::Named(name) => {
                let resolved = self.graph.resolve_export(target, name);
                if resolved.is_none() && self.graph.module(target).has_export_assignment {
                    // A property of the value that the module exports.
                    let exports = self
                        .graph
                        .resolve_export(target, "default")
                        .map_or_else(Ex::undefined, |it| self.read_export(it, "default"));
                    return Ex::value(format!(
                        "js::get_v({}, &js::key!({}))?",
                        exports.by_ref(),
                        quote(name)
                    ));
                }
                resolved
            }
        };
        if let Some(resolved) = resolved {
            self.read_export(resolved, self.js_name(symbol))
        } else {
            let span = module.scoping.symbol_span(symbol);
            self.unsupported(
                span,
                format!("\"{specifier}\" does not provide an export for this name"),
            )
        }
    }

    /// Reads another module's export.
    fn read_export(&self, resolved: Resolved, name: &str) -> Ex {
        if let Resolved::Variable(id, symbol) = resolved
            && let module = self.graph.module(id)
            && let Some(variable) = module.analysis.variables.get(&symbol)
            && let Type::Instance(ty) = variable.ty
        {
            let binding = &module.analysis.statics[&Capture::Symbol(symbol)];
            let path = format!("crate::{}::{binding}", module.name);
            let lasts = self.how_instance_lasts(module, symbol);
            return self.read_instance(&path, name, variable.storage, ty, lasts);
        }
        let (id, binding) = match resolved {
            Resolved::Namespace(id) => {
                let module = &self.graph.module(id).name;
                return Ex::value(format!("crate::{module}::namespace()"));
            }
            Resolved::DeferredNamespace(id) => {
                let module = &self.graph.module(id).name;
                return Ex::value(format!("crate::{module}::deferred_namespace()"));
            }
            Resolved::Default(id) => (id, "DEFAULT".to_owned()),
            Resolved::Variable(id, symbol) => (
                id,
                self.graph.module(id).analysis.statics[&Capture::Symbol(symbol)].clone(),
            ),
        };
        let module = self.graph.module(id);
        let binding = format!("crate::{}::{binding}", module.name);
        let is_lasting = matches!(resolved, Resolved::Variable(_, symbol) if self.is_lasting_binding(module, symbol));
        let key = quote(name);
        match (self.cyclic.contains(&id), is_lasting) {
            (true, true) => Ex {
                is_pure: false,
                ..Ex::reference(format!("{binding}.lasting_of({key})?"))
            },
            (true, false) => Ex::value(format!("{binding}.get({key})?"))
                .with_path(Some(format!("{binding}.path_of({key})?"))),
            (false, true) => Ex::reference(format!("{binding}.lasting()")),
            (false, false) => {
                Ex::value(format!("{binding}.value()")).with_path(Some(format!("{binding}.path()")))
            }
        }
    }

    /// Whether a variable in a binding gets a value once, before which nothing reads it without an
    /// error, so that code can refer to where that is stored for as long as the binding exists.
    fn is_lasting_binding(&self, module: &Module<'_>, symbol: SymbolId) -> bool {
        let flags = module.scoping.symbol_flags(symbol);
        let Some(variable) = module.analysis.variables.get(&symbol) else {
            return false;
        };
        // A class that was a `var` can be `undefined` first.
        let is_early_class = flags.intersects(SymbolFlags::Class)
            && (variable.is_checked || self.cyclic.contains(&module.id));
        matches!(variable.storage, Storage::Shared | Storage::Static)
            && matches!(variable.ty, Type::Any | Type::String | Type::Instance(_))
            && !is_early_class
            && !module.scoping.symbol_is_mutated(symbol)
            && (!flags.intersects(SymbolFlags::FunctionScopedVariable)
                // Its declaration can run while code here waits.
                || !self.body.can_wait() && module.is_declared_once(symbol))
    }

    /// Whether code can refer to the instance in a variable where the variable has it.
    fn how_instance_lasts(&self, module: &Module<'_>, symbol: SymbolId) -> Lasts {
        let is_checked = |it: &Variable| it.is_checked || self.cyclic.contains(&module.id);
        match module.analysis.variables.get(&symbol) {
            Some(it) if self.is_lasting_binding(module, symbol) => {
                if is_checked(it) {
                    Lasts::OnceInitialized
                } else {
                    Lasts::Initialized
                }
            }
            _ => Lasts::Changes,
        }
    }

    /// Whether functions capture the value of a variable or of `this`, and not its binding.
    fn is_fixed(&self, capture: Capture) -> bool {
        match capture {
            Capture::Symbol(symbol) => self
                .variable(symbol)
                .is_some_and(|it| it.storage == Storage::Fixed),
            Capture::This => {
                let own = self.own_frame();
                let frame = &self.module.analysis.frames[own.0];
                !frame.is_derived_constructor
            }
            _ => false,
        }
    }

    /// The `&js::Value`s that a function made here captures.
    fn captured_values(&self, captures: &[Capture]) -> Vec<String> {
        let captures = captures.iter().filter(|it| self.is_fixed(**it));
        captures
            .filter(|capture| self.captured_instance(**capture).is_none())
            .map(|capture| {
                let name = self.captured_name(*capture);
                let is_reference = match capture {
                    Capture::Symbol(symbol) => {
                        self.module.analysis.by_reference.contains(symbol)
                            || self.borrowed.contains(symbol)
                            || self
                                .variable(*symbol)
                                .is_some_and(|it| it.frame != self.frame)
                    }
                    _ => true,
                };
                if let Capture::Symbol(symbol) = capture
                    && let Some(variable) = self.variable(*symbol)
                    && variable.ty != Type::Any
                {
                    let value = Ex {
                        ty: variable.ty,
                        kind: match variable.ty {
                            Type::BuiltIn(_) if !is_reference => Kind::Variable(Some(*symbol)),
                            _ => Kind::Reference,
                        },
                        ..Ex::reference(name)
                    };
                    return format!("&{}", value.owned());
                }
                if is_reference {
                    name
                } else {
                    format!("&{name}")
                }
            })
            .collect()
    }

    /// The type of what a function captures that is an instance, and no binding.
    fn captured_instance(&self, capture: Capture) -> Option<crate::structs::InstanceType> {
        if !self.is_fixed(capture) {
            return None;
        }
        match capture {
            Capture::Symbol(symbol) => match self.variable(symbol)?.ty {
                Type::Instance(ty) => Some(ty),
                _ => None,
            },
            Capture::This => self.receiver_of(self.own_frame()),
            _ => None,
        }
    }

    /// The `js::Kept`s that a function made here captures.
    fn captured_instances(&self, captures: &[Capture]) -> Vec<String> {
        let captures = captures.iter().filter_map(|capture| {
            let ty = self.captured_instance(*capture)?;
            let of = self.holding(ty.of, "of");
            let name = self.captured_name(*capture);
            Some(format!("js::Kept::{of}({name}.as_nullable())"))
        });
        captures.collect()
    }

    /// What a function made here captures: a `js::Capturing`.
    fn captures(&self, captures: &[Capture]) -> String {
        let bindings = self.captured_bindings(captures);
        let values = self.captured_values(captures);
        let instances = self.captured_instances(captures);
        if values.is_empty() && instances.is_empty() {
            return if bindings == "[]" {
                bindings
            } else {
                format!("js::bindings({bindings})")
            };
        }
        let (values, instances) = (values.join(", "), instances.join(", "));
        format!("js::captured({bindings}, [{values}], [{instances}])")
    }

    /// The `&js::Binding`s of those.
    fn captured_bindings(&self, captures: &[Capture]) -> String {
        let list: Vec<String> = captures
            .iter()
            .filter(|capture| !self.is_fixed(**capture))
            .map(|capture| format!("&{}", self.captured_name(*capture)))
            .collect();
        format!("[{}]", list.join(", "))
    }

    fn captured_name(&self, capture: Capture) -> String {
        match capture {
            Capture::Symbol(_) | Capture::Private(_) | Capture::Scope(_) => self.name(capture),
            Capture::This => "this".to_owned(),
            Capture::Arguments => "arguments".to_owned(),
            Capture::NewTarget => "new_target".to_owned(),
            Capture::HomeObject => "home_object".to_owned(),
            Capture::ActiveFunction => "active_function".to_owned(),
        }
    }

    /// Lowers operands that are evaluated in order before they are used together.
    fn operands(&mut self, expressions: &[&Expression<'a>]) -> Vec<Ex> {
        let operands = expressions.iter();
        let operands = operands.map(|it| self.expression(it)).collect();
        self.kept(operands, expressions)
    }

    /// The same for the arguments of a direct call.
    fn passed_operands(&mut self, arguments: &[Argument<'a>]) -> Vec<Ex> {
        let operands = arguments.iter().map(|it| match it {
            Argument::SpreadElement(it) if let Some(slice) = self.slice(&it.argument) => Ex {
                is_spread: true,
                is_slice: true,
                ..Ex::value(slice)
            },
            Argument::SpreadElement(it) if self.module.analysis.list(&it.argument).is_some() => {
                let is_last = arguments
                    .last()
                    .is_some_and(|last| last.span().end == it.span.end);
                self.spread_operand(&it.argument, is_last)
            }
            Argument::SpreadElement(it) if let Some(values) = self.generated(&it.argument) => Ex {
                is_spread: true,
                is_slice: true,
                ..Ex::value(format!("(&{values}[..])"))
            },
            Argument::SpreadElement(it) => {
                let iterable = self.iterable(&it.argument, false).by_ref();
                let name = quote(&self.describe(&it.argument));
                Ex {
                    is_spread: true,
                    ..Ex::value(format!("js::spread_argument({iterable}, {name})?"))
                }
            }
            it => self.expression(it.to_expression()),
        });
        let operands = operands.collect();
        self.kept(operands, &argument_expressions(arguments))
    }

    /// Copies the values of variables that evaluating later operands could change.
    fn kept(&self, mut operands: Vec<Ex>, expressions: &[&Expression<'a>]) -> Vec<Ex> {
        for index in 0..operands.len() {
            self.keep(&mut operands[index], &expressions[index + 1..]);
        }
        operands
    }

    /// Copies a variable's value if evaluating `later` could change it.
    fn keep(&self, operand: &mut Ex, later: &[&Expression<'a>]) {
        if operand.parts.is_some() && later.iter().any(|it| self.assigns(it, None)) {
            operand.parts = None;
        }
        if let Some(value) = &mut operand.boxed
            && operand.ty == Type::String
        {
            let was_owned = value.kind == Kind::Owned;
            self.keep(value, later);
            if value.kind == Kind::Owned && !was_owned {
                // Not a reference to it, which could end before the value is used.
                let code = value.represented_as(Type::String);
                *operand = Ex::string(code);
            }
            return;
        }
        let symbol = match operand.kind {
            Kind::Variable(symbol) => symbol,
            _ => match operand.borrows {
                Some(Lender::Variable(symbol)) => Some(symbol),
                _ => None,
            },
        };
        if let Some(symbol) = symbol
            && !operand.ty.is_copied()
            && self.module.scoping.symbol_is_mutated(symbol)
            && later
                .iter()
                .any(|expression| self.assigns(expression, Some(symbol)))
        {
            operand.code = format!("{}.clone()", operand.code);
            operand.kind = Kind::Owned;
        }
    }

    /// Whether evaluating an expression can assign a stack variable, or any at all.
    fn assigns(&self, expression: &Expression<'a>, symbol: Option<SymbolId>) -> bool {
        struct Finder<'l, 'g, 'a>(&'l Lowerer<'g, 'a>, Option<SymbolId>, bool);
        impl<'a> Visit<'a> for Finder<'_, '_, 'a> {
            fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
                let scoping = &self.0.module.scoping;
                if let Some(reference) = it.reference_id.get() {
                    let reference = scoping.get_reference(reference);
                    self.2 |= reference.is_write()
                        && (self.1.is_none() || reference.symbol_id() == self.1);
                }
            }
            fn visit_expression(&mut self, it: &Expression<'a>) {
                if !self.2 {
                    walk::walk_expression(self, it);
                }
            }
        }
        let mut finder = Finder(self, symbol, false);
        finder.visit_expression(expression);
        finder.2
    }

    /// The name of a rest parameter that is a reference to the arguments, see `slices`.
    fn slice(&self, expression: &Expression<'a>) -> Option<String> {
        let module = self.module;
        let symbol = module.analysis.slice(&module.scoping, expression)?;
        Some(self.name(Capture::Symbol(symbol)))
    }

    /// What `&` before makes a list of arguments: `[a, b]`, a `Vec` if some are spread, or the
    /// arguments that are passed on.
    fn list(&mut self, arguments: &[Argument<'a>]) -> String {
        if !arguments
            .iter()
            .any(|argument| matches!(argument, Argument::SpreadElement(_)))
        {
            let values: Vec<String> = arguments
                .iter()
                .filter_map(Argument::as_expression)
                .map(|argument| self.iterable(argument, false).owned())
                .collect();
            return format!("[{}]", values.join(", "));
        }
        if let [Argument::SpreadElement(spread)] = arguments
            && let Some(slice) = self.slice(&spread.argument)
        {
            return format!("*{slice}");
        }
        let list = self.temporary("list");
        let mut code = format!("{{ let mut {list} = ::std::vec::Vec::new();");
        for (index, argument) in arguments.iter().enumerate() {
            let _ = match argument {
                Argument::SpreadElement(spread)
                    if let Some(slice) = self.slice(&spread.argument) =>
                {
                    write!(code, "{list}.extend({slice}.iter().cloned());")
                }
                Argument::SpreadElement(spread)
                    if let Some(values) = self.generated(&spread.argument) =>
                {
                    write!(code, "{list}.extend({values});")
                }
                Argument::SpreadElement(spread) => {
                    let iterable = self.iterable(&spread.argument, false).by_ref();
                    let name = quote(&self.describe(&spread.argument));
                    let more = (arguments[index + 1..].iter())
                        .filter(|it| !matches!(it, Argument::SpreadElement(_)))
                        .count();
                    write!(
                        code,
                        "js::add_arguments(&mut {list}, {iterable}, {name}, {more})?;"
                    )
                }
                argument => {
                    let value = self.iterable(argument.to_expression(), false).owned();
                    write!(code, "{list}.push({value});")
                }
            };
        }
        let _ = write!(code, "{list} }}");
        code
    }

    /// The property key of a static name in the source.
    fn static_key(key: &AstPropertyKey<'a>) -> Option<String> {
        Some(match key {
            AstPropertyKey::StaticIdentifier(id) => format!("js::key!({})", quote(&id.name)),
            AstPropertyKey::StaticStringLiteral(text) | AstPropertyKey::StringLiteral(text) => {
                js_key(text.value)
            }
            AstPropertyKey::StaticNumericLiteral(number)
            | AstPropertyKey::NumericLiteral(number) => {
                format!("js::key!({})", quote(&number.value.to_js_string()))
            }
            AstPropertyKey::StaticBigIntLiteral(number) | AstPropertyKey::BigIntLiteral(number) => {
                format!("js::key!({})", quote(&number.value))
            }
            _ => return None,
        })
    }

    /// A property key as an owned `js::PropertyKey`.
    fn key(&mut self, key: &AstPropertyKey<'a>) -> String {
        if let Some(key) = Self::static_key(key) {
            return key;
        }
        match key.as_expression() {
            Some(expression) => {
                let value = self.expression(expression);
                format!("js::to_property_key({})?", value.as_operand())
            }
            None => "js::key!(\"\")".to_owned(),
        }
    }

    /// A private name, as a `&js::PrivateName`.
    fn private_name(&self, node: NodeId) -> String {
        match self.module.analysis.private_references.get(&node) {
            Some(&id) => {
                self.used_private_names.borrow_mut().insert(id);
                format!("{}.private_name()", self.name(Capture::Private(id)))
            }
            None => "unresolved".to_owned(),
        }
    }

    /// The module's file.
    fn module(&mut self) -> String {
        let module = self.module;
        let program = module.program;
        let mut instantiate = String::new();
        let mut evaluate = String::new();
        self.find_struct_frames();
        let start = self.items.len();
        self.hoist(&program.body, &mut evaluate, &mut instantiate);
        self.scoped_statements(&program.body, &mut evaluate);
        let literals = self.literal_structs();
        self.items.insert_str(start, &literals);

        evaluate.insert_str(0, &self.register_modules());

        // Most have no uses, but `undefined.#name` and those on other objects throw.
        let used = self.used_private_names.take();
        self.unused_private_names.retain(|(id, value)| {
            let is_used = used.contains(id);
            if is_used {
                let name = &module.analysis.statics[&Capture::Private(*id)];
                evaluate.insert_str(0, &format!("{name}.initialize({value});\n"));
            }
            !is_used
        });

        let mut bindings: Vec<&String> = module
            .analysis
            .statics
            .iter()
            .filter(|(capture, _)| match capture {
                Capture::Symbol(symbol) => {
                    self.variable(*symbol).is_some_and(|variable| {
                        variable.storage == Storage::Static && variable.ty.structure().is_none()
                    }) && (self.module.analysis.needs_object(*symbol)
                        || self.module.analysis.is_called_early(*symbol))
                        && !self.module.analysis.structs.is_class(*symbol)
                }
                Capture::Private(id) => {
                    let mut unused = self.unused_private_names.iter();
                    !unused.any(|(unused, _)| unused == id)
                }
                _ => true,
            })
            .map(|(_, name)| name)
            .collect();
        bindings.sort_unstable();
        let has_default = module
            .exports
            .iter()
            .any(|(_, entry)| *entry == ExportEntry::Default);
        let mut out = format!(
            "{HEADER}\nuse trioxide_ecma as js;\nuse js::ModuleBinding as _;\n\njs::module_environment! {{"
        );
        for binding in bindings {
            let _ = write!(out, "{binding},");
        }
        if has_default {
            out.push_str("DEFAULT,");
        }
        if self.uses_import_meta {
            out.push_str("IMPORT_META,");
        }
        out.push_str("NAMESPACE }\n");
        out.push_str(&self.instance_variables());
        out.push_str(&self.cell_variables());
        if self.items.contains("&SOURCE[")
            || instantiate.contains("&SOURCE[")
            || evaluate.contains("&SOURCE[")
        {
            let source = quote(module.source);
            let _ = writeln!(
                out,
                "\n/// The module's source, for `Function.prototype.toString`.\nstatic SOURCE: &str = {source};"
            );
        }
        out.push_str(&self.items);
        let _ = write!(
            out,
            "\n/// Creates the module's functions.\npub fn instantiate() {{ {instantiate} }}\n"
        );
        let _ = if module.is_async {
            write!(
                out,
                "\n/// Runs the module.\npub async fn evaluate(coroutine: &js::Coroutine) -> js::StatementCompletion {{ {evaluate} Ok(()) }}\n"
            )
        } else {
            write!(
                out,
                "\n/// Runs the module.\npub fn evaluate() -> js::Completion<()> {{ {evaluate} Ok(()) }}\n"
            )
        };
        if self.is_dynamic {
            let requests: String = module.order.iter().fold(String::new(), |mut out, request| {
                let phase = if request.is_deferred {
                    "Deferred"
                } else {
                    "Evaluation"
                };
                let name = &self.graph.module(request.id).name;
                let _ = write!(out, "{phase} crate::{name}::MODULE,");
                out
            });
            let call = if module.is_async {
                "evaluate(&coroutine).await"
            } else {
                "Ok(evaluate()?)"
            };
            let _ = write!(
                out,
                "\njs::module_record! {{ MODULE, {}, [{requests}], |coroutine| ::std::boxed::Box::pin(async move {{ {call} }}) }}\n",
                module.is_async
            );
        }
        out.push_str(&self.namespace());
        out
    }

    /// The functions that make the module's namespace objects, if some module uses them.
    fn namespace(&mut self) -> String {
        let id = self.module.id;
        let is_used = self.namespaces.used.contains(&id);
        let is_deferred = self.namespaces.deferred.contains(&id);
        if !is_used && !is_deferred {
            return String::new();
        }
        let mut entries = String::new();
        for name in self.graph.exported_names(id) {
            let Some(resolved) = self.graph.resolve_export(id, &name) else {
                continue;
            };
            let binding = match resolved {
                Resolved::Namespace(id) => format!(
                    "js::Binding::new(crate::{}::namespace())",
                    self.graph.module(id).name
                ),
                Resolved::DeferredNamespace(id) => format!(
                    "js::Binding::new(crate::{}::deferred_namespace())",
                    self.graph.module(id).name
                ),
                Resolved::Default(id) => {
                    format!("crate::{}::DEFAULT.binding()", self.graph.module(id).name)
                }
                Resolved::Variable(id, symbol) => {
                    let module = self.graph.module(id);
                    let name = &module.analysis.statics[&Capture::Symbol(symbol)];
                    format!("crate::{}::{name}.binding()", module.name)
                }
            };
            let _ = write!(entries, "(js::key!({}), {binding}),", quote(&name));
        }
        let mut out = String::new();
        if is_used {
            let _ = write!(
                out,
                "\n/// The module's namespace object.\npub fn namespace() -> js::Value {{\n if NAMESPACE.value().is_undefined() {{\n NAMESPACE.initialize(js::module_namespace_create([{entries}]).into());\n }}\n NAMESPACE.value()\n}}\n"
            );
        }
        if is_deferred {
            let _ = write!(
                out,
                "\njs::module_environment! {{ DEFERRED }}\n\n/// The namespace object that runs the module once it is used.\npub fn deferred_namespace() -> js::Value {{\n if DEFERRED.value().is_undefined() {{\n DEFERRED.initialize(js::deferred_namespace_create([{entries}], &MODULE).into());\n }}\n DEFERRED.value()\n}}\n"
            );
        }
        out
    }

    /// The source text of a node.
    fn text(&self, span: Span) -> &'g str {
        self.module
            .source
            .get(span.start as usize..span.end as usize)
            .unwrap_or_default()
    }

    /// How V8 names a callee in "… is not a function".
    fn describe(&self, expression: &Expression<'a>) -> String {
        // Before a name, and before what is in brackets.
        let (dot, chain) = match expression.as_member_expression() {
            Some(it) if it.optional() => ("?.", "?."),
            _ => (".", ""),
        };
        match expression {
            Expression::Identifier(id) if patterns::is_source(&id.name) => self
                .symbol(id)
                .map(|symbol| self.module.scoping.symbol_declaration(symbol))
                .and_then(|node| self.module.nodes.kind(node).as_variable_declarator())
                .and_then(|it| it.init.as_ref())
                .map(|init| self.describe(init))
                .unwrap_or_default(),
            // See `members`.
            Expression::Identifier(id) if id.name.contains(' ') => self.text(id.span).to_owned(),
            Expression::Identifier(id) => patterns::name_in_errors(&id.name).to_owned(),
            Expression::ThisExpression(_) => "this".to_owned(),
            Expression::NullLiteral(_) => "null".to_owned(),
            Expression::NumericLiteral(_) => self.text(expression.span()).to_owned(),
            Expression::ObjectExpression(it) if it.properties.is_empty() => "{}".to_owned(),
            Expression::SequenceExpression(it) => {
                let parts: Vec<String> =
                    it.expressions.iter().map(|it| self.describe(it)).collect();
                format!("({})", parts.join(" , "))
            }
            Expression::StaticMemberExpression(it) if let Some(name) = ScopedName::of(it) => {
                name.name.to_owned()
            }
            Expression::StaticMemberExpression(it) => {
                let object = self.describe(&it.object);
                let written = self.text(it.property.span);
                // See `keys`.
                let is_variable = written != it.property.name
                    && !written.starts_with(['"', '\'', '`'])
                    && self.text(it.span).ends_with(']');
                if is_variable {
                    format!("{object}{chain}[{written}]")
                } else {
                    format!("{object}{dot}{}", it.property.name)
                }
            }
            Expression::PrivateFieldExpression(it) => {
                format!(
                    "{}{chain}[#{}]",
                    self.describe(&it.object),
                    untyped_name(function_name(&it.field.name))
                )
            }
            Expression::ComputedMemberExpression(it) => {
                let property = match &it.expression {
                    Expression::StringLiteral(text) => {
                        return format!(
                            "{}{dot}{}",
                            self.describe(&it.object),
                            text.value.display()
                        );
                    }
                    Expression::NumericLiteral(_) => self.text(it.expression.span()).to_owned(),
                    property => self.describe(property),
                };
                format!("{}{chain}[{property}]", self.describe(&it.object))
            }
            Expression::CallExpression(it) => format!("{}(...)", self.describe(&it.callee)),
            _ => "(intermediate value)".to_owned(),
        }
    }

    /// Whether a statement list declares anything with `using`.
    fn has_using(statements: &[Statement<'a>]) -> bool {
        statements.iter().any(|statement| {
            matches!(statement, Statement::VariableDeclaration(it) if it.kind.is_using())
        })
    }
}

/// A Rust string literal.
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character if character.is_control() || is_invisible(character) => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(character));
            }
            character => out.push(character),
        }
    }
    out.push('"');
    out
}

/// Characters that would be hard to see in source, or that rustc warns about.
fn is_invisible(character: char) -> bool {
    matches!(character, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn units(text: JSStr<'_>) -> String {
    let units: Vec<String> = text.encode_utf16().map(|unit| unit.to_string()).collect();
    format!("js::JsString::from_utf16(&[{}])", units.join(", "))
}

/// A String value.
fn js_string(text: JSStr<'_>) -> String {
    match text.as_str() {
        Some(text) => format!("js::string!({})", quote(text)),
        None => format!("js::Value::String({})", units(text)),
    }
}

/// A property key with this text.
fn js_key(text: JSStr<'_>) -> String {
    match text.as_str() {
        Some(text) => format!("js::key!({})", quote(text)),
        None => format!("js::PropertyKey::from(&{})", units(text)),
    }
}

/// The property `object.name` accesses, for one access.
fn site(name: &str) -> String {
    format!("js::site!({})", quote(name))
}

/// An `f64` literal.
fn number_literal(value: f64) -> String {
    if value.is_infinite() {
        "f64::INFINITY".to_owned()
    } else {
        format!("{value:?}")
    }
}

/// `ToUint32` of a literal.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the remainder is in range"
)]
fn literal_to_uint32(value: f64) -> u32 {
    if value.is_finite() {
        value.trunc().rem_euclid(4_294_967_296.0) as u32
    } else {
        0
    }
}

/// The expressions of arguments, of those that are spread too.
fn argument_expressions<'e, 'a>(arguments: &'e [Argument<'a>]) -> Vec<&'e Expression<'a>> {
    let expressions = arguments.iter().map(|it| match it {
        Argument::SpreadElement(it) => &it.argument,
        it => it.to_expression(),
    });
    expressions.collect()
}

/// Code for the array of a rest parameter that is a reference to the arguments.
fn slice_array(slice: &str) -> String {
    format!("js::create_array_from_list({slice}.iter().cloned())")
}

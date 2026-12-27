//! What a program declares its variables and the results of `JSON.parse` to be.
//!
//! The passes before this print no types. So for `JSON.parse`, `trioxide` writes a description of the
//! type as the second argument of the call: `n`, `s` and `b` for a Number, String and Boolean, `[…]`
//! for arrays, `{name:…,…}` for objects, `^2.` for the third array or object in the description,
//! `(ns{…})` for a Number, String or this object, `(f{…})` for `false` or this object, `(t{…})` for
//! `true` or this object, `*` for anything, then `~` if it can be `null` and `?` if a property can be
//! left out. The names of variables end in one of the first three after [`TYPE`], or in one of
//! [`TYPED_ARRAYS`] or [`BUILT_INS`], in `o` for a parameter that gets only objects, or in `k_` and
//! the name of a class. Those of private fields can end in the last.
//! Directives say it for other fields, see [`typed_fields`], and for what a function returns, see
//! [`instance_result`] and [`primitive_result`]. The keys of assignments with a calculated name are
//! arguments of [`WRITES`], after what the assignment can reach.

use std::borrow::Cow;

use oxc_allocator::{Allocator, CloneIn as _, TakeIn as _};
use oxc_ast::{
    ast::{
        Argument, AssignmentTarget, BinaryExpression, BindingIdentifier, CallExpression, Class, ClassElement,
        ComputedMemberExpression, Directive, Expression, IdentifierName, IdentifierReference,
        MethodDefinition, Program, Statement,
    },
    builder::AstBuilder,
};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_semantic::Scoping;
use oxc_str::Ident;
use oxc_syntax::{operator::BinaryOperator, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

use oxc_span::{GetSpan as _, SPAN, Span};
use trioxide_types::{BuiltInClass, Sorts, TypedArrayKind, Written};

use crate::{
    analysis::Elements,
    structs::{Primitive, is_inherited, is_json_call},
};

/// What separates a variable's name from its type.
const TYPE: &str = "$trioxide_";

/// The name of a variable that is declared to be of the type that `letter` stands for.
pub fn typed_name(name: &str, letter: char) -> String {
    format!("{name}{TYPE}{letter}")
}

/// The same for one that is declared to hold instances of a class, `null` or `undefined`.
pub fn instance_name(name: &str, class: &str) -> String {
    format!("{name}{TYPE}k_{class}")
}

/// The same for one that holds an object of a literal whose properties have these names.
pub fn object_name(name: &str, names: &str) -> String {
    let name = name.split_once(TYPE).map_or(name, |(name, _)| name);
    format!("{name}{TYPE}l_{names}")
}

/// The names of the properties of the objects that a variable holds, if a guess says so.
pub fn declared_object(name: &str) -> Option<&str> {
    name.split_once(TYPE)?.1.strip_prefix("l_")
}

/// The names of an object's properties as one text, which has them in the order of the alphabet.
/// `None` if there are none, or too many, or some that can't be part of that.
pub fn object_names(mut names: Vec<&str>) -> Option<String> {
    let is_plain = |it: char| it.is_ascii_alphanumeric() || matches!(it, '_' | '$');
    names.sort_unstable();
    names.dedup();
    let mut all = names.iter();
    let are_plain = all.all(|it| {
        it.chars().all(is_plain) && !it.is_empty() && !it.starts_with(|it: char| it.is_ascii_digit())
    });
    (are_plain && !names.is_empty() && names.len() <= MOST_NAMES).then(|| names.join("."))
}

/// How many names that can be.
const MOST_NAMES: usize = 32;

/// What the text on the right of an `instanceof` starts with that asks whether something is an
/// object of a literal with certain names. The program can't have it, as names have no such
/// character.
const OBJECT: &str = ".object.";

/// That text.
pub fn object_test(names: &str) -> String {
    format!("{OBJECT}{names}")
}

/// The names that such a test is about.
pub fn tested_object<'e>(it: &'e BinaryExpression<'_>) -> Option<&'e str> {
    match &it.right {
        Expression::StringLiteral(text) if it.operator == BinaryOperator::Instanceof => {
            text.value.as_str()?.strip_prefix(OBJECT)
        }
        _ => None,
    }
}

/// The name of the function that calls of a constant run, if the constant's own is passed around.
/// `None` if that name has a type.
pub fn shared_name(name: &str) -> Option<String> {
    (!name.contains(TYPE)).then(|| format!("{name}{TYPE}own"))
}

/// The name of the class whose instances a variable or private field is declared to hold, and that
/// name without the number that a copy could have.
pub fn declared_class(name: &str) -> Option<(&str, Option<&str>)> {
    let (_, class) = name.split_once(TYPE)?.1.split_once("k_")?;
    let of_copy = class
        .rsplit_once('_')
        .filter(|(_, number)| !number.is_empty() && number.bytes().all(|it| it.is_ascii_digit()));
    Some((class, of_copy.map(|(name, _)| name)))
}

/// The start of a directive that says what a function returns.
const RESULT: &str = "trioxide:returns ";

/// The directive for a function that is declared to return instances of a class, `null` or
/// `undefined`.
pub fn instance_result(class: &str) -> String {
    format!("\"{RESULT}{class}\";")
}

/// The directive for a function that is declared to return what `letter` stands for or `undefined`.
pub fn primitive_result(letter: char) -> String {
    // No class is called that.
    format!("\"{RESULT}*{letter}\";")
}

/// What a function is declared to return.
#[derive(Debug, Clone)]
pub enum DeclaredResult {
    /// Instances of the class with this name, `null` or `undefined`.
    Instance(String),
    /// Such values or `undefined`.
    Primitive(Primitive),
}

/// What a function with these directives is declared to return.
pub fn declared_result(directives: &[Directive<'_>]) -> Option<DeclaredResult> {
    let mut texts = directives.iter().map(|it| it.directive.as_str());
    let result = texts.find_map(|it| it.strip_prefix(RESULT))?;
    match result.strip_prefix('*') {
        Some(letter) => primitive_of(letter.chars().next()?).map(DeclaredResult::Primitive),
        None => Some(DeclaredResult::Instance(result.to_owned())),
    }
}

/// The directive of a method that is declared to be called on anything.
const ANY_RECEIVER: &str = "trioxide:any this";

/// Whether a method with these directives is declared to be called on more than instances of its
/// class. One called on something else could still run, so the class can't be a struct.
pub fn has_any_receiver(directives: &[Directive<'_>]) -> bool {
    directives.iter().any(|it| it.directive == ANY_RECEIVER)
}

/// That directive.
pub fn any_receiver() -> String {
    format!("\"{ANY_RECEIVER}\";")
}

/// The start of a directive that has the name with its type of a constructor's parameter that is a
/// field too, as only the parameter can be renamed.
const PROPERTY: &str = "trioxide:property ";

/// The directive for such a parameter.
pub fn typed_property(name: &str) -> String {
    format!("\"{PROPERTY}{name}\";")
}

/// The start of a directive that has the names with their types of fields of its method's class.
/// Other objects can have properties of these names, so the fields keep them.
const FIELDS: &str = "trioxide:fields ";

/// The directive for such fields.
pub fn typed_fields(names: &[String]) -> String {
    format!("\"{FIELDS}{}\";", names.join(" "))
}

/// The names with their types of the fields of a class that has them in a directive.
pub fn declared_fields<'a>(class: &'a Class<'a>) -> Vec<&'a str> {
    let methods = class.body.body.iter().filter_map(|it| match it {
        ClassElement::MethodDefinition(it) => it.value.body.as_ref(),
        _ => None,
    });
    let mut directives = methods.flat_map(|it| &it.directives);
    let names = directives.find_map(|it| it.directive.as_str().strip_prefix(FIELDS));
    names.unwrap_or_default().split_whitespace().collect()
}

/// Gives the parameters of constructors the names that directives have for them. This is done once
/// the fields are assigned from them.
pub fn name_properties<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    let mut finder = PropertyFinder::default();
    finder.visit_program(program);
    if !finder.has_any {
        return;
    }
    let scoping = trioxide_js::rebuild_scoping(program);
    finder.visit_program(program);
    PropertyNamer {
        ast: AstBuilder::from_program(allocator, program),
        names: finder.names,
        scoping,
    }
    .visit_program(program);
}

#[derive(Default)]
struct PropertyFinder {
    has_any: bool,
    /// The new names of parameters, if the program has symbols.
    names: FxHashMap<SymbolId, String>,
}

impl<'a> Visit<'a> for PropertyFinder {
    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        let body = it.value.body.as_ref().filter(|_| it.kind.is_constructor());
        for directive in body.into_iter().flat_map(|it| &it.directives) {
            let Some(typed) = directive.directive.as_str().strip_prefix(PROPERTY) else {
                continue;
            };
            self.has_any = true;
            let parameters = it.value.params.items.iter();
            let mut names = parameters.flat_map(|it| it.pattern.get_binding_identifiers());
            let own = names.find(|it| it.name == untyped_name(typed));
            if let Some(symbol) = own.and_then(|it| it.symbol_id.get()) {
                self.names.insert(symbol, typed.to_owned());
            }
        }
        walk::walk_method_definition(self, it);
    }
}

struct PropertyNamer<'a> {
    ast: AstBuilder<'a>,
    names: FxHashMap<SymbolId, String>,
    scoping: Scoping,
}

impl<'a> VisitMut<'a> for PropertyNamer<'a> {
    fn visit_binding_identifier(&mut self, it: &mut BindingIdentifier<'a>) {
        if let Some(name) = it.symbol_id.get().and_then(|it| self.names.get(&it)) {
            it.name = Ident::from_str_in(name, &self.ast);
        }
    }

    fn visit_identifier_reference(&mut self, it: &mut IdentifierReference<'a>) {
        let reference = it.reference_id.get();
        let symbol = reference.and_then(|it| self.scoping.get_reference(it).symbol_id());
        if let Some(name) = symbol.and_then(|it| self.names.get(&it)) {
            it.name = Ident::from_str_in(name, &self.ast);
        }
    }
}

/// The name of a function that isn't there, which gets the key of an `object[key]` that is assigned
/// or deleted. Its first argument says what that can reach: names after `=`, `#` for elements, or
/// the number of [`Sorts`].
const WRITES: &str = "trioxide$writes";

/// The name of a function that isn't there, which gets a value whose type only a declaration says.
/// Its first argument is the letter for that type, and its last [`VALUE_END`].
const VALUE: &str = "trioxide$declared(";

/// What such a call ends with, which no value can contain.
const VALUE_END: &str = ", \"trioxide$end\")";

/// What to write before and after such a value, whose type `letter` stands for.
pub fn declared_value(letter: char) -> (String, String) {
    (format!("{VALUE}\"{letter}\", "), VALUE_END.to_owned())
}

/// The same in TypeScript, where the value keeps its type.
pub fn declared_value_as(letter: char, is_optional: bool) -> (String, String) {
    let ty = match letter {
        'n' => "number",
        's' => "string",
        _ => "boolean",
    };
    let others = if is_optional { " | undefined" } else { "" };
    let (before, after) = declared_value(letter);
    (format!("({before}"), format!("{after} as {ty}{others})"))
}

/// What to write before such a key. A `)` goes after it.
pub fn written_key(written: &Written) -> Option<String> {
    let text = match written {
        Written::Named(names) => {
            let is_plain = |it: char| it.is_ascii_alphanumeric() || matches!(it, '_' | '$' | '-');
            let mut all = names.iter();
            if !all.all(|name| !name.is_empty() && name.chars().all(is_plain)) {
                return None;
            }
            format!("={}", names.join(" "))
        }
        Written::Numbered => "#".to_owned(),
        Written::Dictionary(sorts) => sorts.number().to_string(),
    };
    Some(format!("{WRITES}(\"{text}\", "))
}

/// How many names an assignment can have a branch for each of.
const MOST_BRANCHES: usize = 4;

/// A name that isn't there, before an array whose type only a declaration says.
const LIST: &str = "trioxide$list";

/// What to write before and after the array in `array.map(…)`, to have it make a list of its own
/// kind: `[...array].map(…)`. Unlike a real copy, this keeps the holes of the array, and other values
/// than arrays are an error.
pub fn declared_list() -> (String, String) {
    (format!("[...({LIST}, "), ")]".to_owned())
}

/// What the types of a module say about parts of it, by where those are.
#[derive(Debug, Default)]
pub struct Said {
    /// What each `object[key]` that is assigned or deleted can reach.
    pub written: FxHashMap<Span, Written>,
    /// The types of values, which can be `undefined` too.
    pub values: FxHashMap<Span, Primitive>,
    /// The values that are declared to be arrays, of which the program makes its own.
    pub lists: FxHashSet<Span>,
}

/// Removes these calls. Returns what they say. Statements that assign one of a few properties,
/// `content[type] += text`, become `if (type === "head") content.head += text; else content.body +=
/// text;`, as `content` needs no calculated names then.
pub fn unwrap_calls<'a>(allocator: &'a Allocator, program: &mut Program<'a>) -> Said {
    let mut said = Said::default();
    if [WRITES, VALUE, LIST]
        .iter()
        .any(|it| program.source_text.contains(it))
    {
        let ast = AstBuilder::from_program(allocator, program);
        Unwrapper {
            allocator,
            ast,
            said: &mut said,
        }
        .visit_program(program);
    }
    said
}

struct Unwrapper<'f, 'a> {
    allocator: &'a Allocator,
    ast: AstBuilder<'a>,
    said: &'f mut Said,
}

impl<'a> Unwrapper<'_, 'a> {
    /// Takes the value out of a call that says its type.
    ///
    /// Inlining a function whose result has one makes a call around another.
    fn unwrap_value(&mut self, it: &mut Expression<'a>) {
        while let Expression::CallExpression(call) = it
            && matches!(&call.callee, Expression::Identifier(id) if id.name == "trioxide$declared")
            && let [Argument::StringLiteral(letter), value, _] = &mut call.arguments[..]
            && let Some(letter) = letter.value.as_str().and_then(|it| it.chars().next())
            && let Some(ty) = primitive_of(letter)
            && let Some(value) = value.as_expression_mut()
        {
            let value = value.take_in(&self.ast);
            self.said.values.insert(value.span(), ty);
            *it = value;
        }
    }

    /// Takes the array out of what says that it is one.
    fn unwrap_list(&mut self, it: &mut Expression<'a>) {
        while let Expression::SequenceExpression(all) = it
            && let [Expression::Identifier(id), array] = all.expressions.as_mut_slice()
            && id.name == LIST
        {
            let array = array.take_in(&self.ast);
            self.said.lists.insert(array.span());
            *it = array;
        }
    }

    /// Takes the key out of such a call.
    fn unwrap(&self, it: &mut Expression<'a>) -> Option<Written> {
        let Expression::CallExpression(call) = it else {
            return None;
        };
        if !matches!(&call.callee, Expression::Identifier(id) if id.name == WRITES) {
            return None;
        }
        let [Argument::StringLiteral(text), key] = &mut call.arguments[..] else {
            return None;
        };
        let text = text.value.as_str()?;
        let written = match text.strip_prefix('=') {
            Some(names) => Written::Named(names.split(' ').map(str::to_owned).collect()),
            None if text == "#" => Written::Numbered,
            None => Written::Dictionary(Sorts::of_number(text.parse().ok()?)?),
        };
        let key = key.as_expression_mut()?.take_in(&self.ast);
        *it = key;
        Some(written)
    }

    /// The statement with a branch for each name, if this is an assignment to one of a few.
    fn branches(&mut self, it: &mut Statement<'a>) -> Option<Statement<'a>> {
        let Statement::ExpressionStatement(statement) = it else {
            return None;
        };
        let statement = &mut **statement;
        let Expression::AssignmentExpression(assignment) = &mut statement.expression else {
            return None;
        };
        let assignment = &mut **assignment;
        let AssignmentTarget::ComputedMemberExpression(target) = &mut assignment.left else {
            return None;
        };
        self.unwrap_value(&mut assignment.right);
        if let Expression::CallExpression(call) = &mut target.expression
            && let Some(key) = call
                .arguments
                .get_mut(1)
                .and_then(|it| it.as_expression_mut())
        {
            self.unwrap_value(key);
        }
        // All of this is written, or evaluated, more than once.
        let is_plain = matches!(target.object, Expression::Identifier(_))
            && matches!(
                assignment.right,
                Expression::Identifier(_)
                    | Expression::StringLiteral(_)
                    | Expression::NumericLiteral(_)
                    | Expression::BooleanLiteral(_)
            );
        if !is_plain {
            return None;
        }
        let Expression::CallExpression(call) = &target.expression else {
            return None;
        };
        let most = match call.arguments.get(1)? {
            Argument::Identifier(_) => MOST_BRANCHES,
            // A property is only read once.
            Argument::StaticMemberExpression(it)
                if matches!(
                    it.object,
                    Expression::Identifier(_) | Expression::ThisExpression(_)
                ) =>
            {
                2
            }
            _ => return None,
        };
        let Some(Argument::StringLiteral(text)) = call.arguments.first() else {
            return None;
        };
        let names: Vec<&'a str> = text.value.as_str()?.strip_prefix('=')?.split(' ').collect();
        let is_name =
            |it: &&str| !it.contains('-') && !it.starts_with(|first: char| first.is_ascii_digit());
        if names.len() > most || !names.iter().all(is_name) {
            return None;
        }
        self.unwrap(&mut target.expression)?;
        let ast = &self.ast;
        let assign = |name: &'a str| {
            let object = target.object.clone_in(self.allocator);
            let property = IdentifierName::new(SPAN, name, ast);
            let left = AssignmentTarget::new_static_member_expression(
                target.span,
                object,
                property,
                false,
                ast,
            );
            let value = Expression::new_assignment_expression(
                assignment.span,
                assignment.operator,
                left,
                assignment.right.clone_in(self.allocator),
                ast,
            );
            Statement::new_expression_statement(statement.span, value, ast)
        };
        let (last, others) = names.split_last()?;
        let last = assign(last);
        Some(others.iter().rev().fold(last, |rest, name| {
            let text = Expression::new_string_literal(SPAN, *name, None, ast);
            let key = target.expression.clone_in(self.allocator);
            let equality = BinaryOperator::StrictEquality;
            let test = Expression::new_binary_expression(SPAN, key, equality, text, ast);
            Statement::new_if_statement(statement.span, test, assign(name), Some(rest), ast)
        }))
    }
}

impl<'a> VisitMut<'a> for Unwrapper<'_, 'a> {
    fn visit_statement(&mut self, it: &mut Statement<'a>) {
        if let Some(branches) = self.branches(it) {
            *it = branches;
        }
        walk_mut::walk_statement(self, it);
    }

    fn visit_computed_member_expression(&mut self, it: &mut ComputedMemberExpression<'a>) {
        if let Some(written) = self.unwrap(&mut it.expression) {
            self.said.written.insert(it.span, written);
        }
        walk_mut::walk_computed_member_expression(self, it);
    }

    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        self.unwrap(it);
        self.unwrap_list(it);
        self.unwrap_value(it);
        walk_mut::walk_expression(self, it);
    }
}

/// Code without those calls.
fn without_calls(code: &str) -> Cow<'_, str> {
    if let Some((before, rest)) = code.split_once(LIST)
        && let Some(before) = before.trim_end().strip_suffix("[...(")
    {
        let rest = rest.trim_start_matches([',', ' ', '\n', '\t']);
        let end = closing(rest);
        let after = rest[end..].strip_prefix(')').unwrap_or_default();
        let after = after.trim_start().strip_prefix(']').unwrap_or(after);
        return Cow::Owned(format!("{before}{}{after}", &rest[..end]));
    }
    if let Some((before, rest)) = code.split_once(VALUE) {
        let value = rest.split_once(", ").map_or(rest, |(_, value)| value);
        // Another of these calls can end first, but all go.
        return Cow::Owned(format!("{before}{}", value.replacen(VALUE_END, "", 1)));
    }
    let mut parts = code.split(WRITES);
    let first = parts.next().unwrap_or_default();
    let mut out = String::new();
    for part in parts {
        // The key, up to the parenthesis that closes the call.
        let key = part.split_once(", ").map_or("", |(_, key)| key);
        let end = closing(key);
        out.push_str(&key[..end]);
        out.push_str(key[end..].strip_prefix(')').unwrap_or_default());
    }
    if out.is_empty() {
        Cow::Borrowed(code)
    } else {
        Cow::Owned(format!("{first}{out}"))
    }
}

/// Where the parenthesis is that closes one before `code`.
fn closing(code: &str) -> usize {
    let mut depth = 0;
    let end = code.find(|it| {
        match it {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        depth < 0
    });
    end.unwrap_or(code.len())
}

/// Code without the types that names, directives and keys have.
pub fn untyped_code(code: &str) -> Cow<'_, str> {
    if let Cow::Owned(code) = without_calls(code) {
        return Cow::Owned(untyped_code(&code).into_owned());
    }
    let is_directive = |line: &str| {
        let texts = [RESULT, ANY_RECEIVER, PROPERTY, FIELDS];
        let line = line.trim_start().strip_prefix('"');
        line.is_some_and(|line| texts.iter().any(|it| line.starts_with(it)))
    };
    if !code.contains(TYPE) && !code.lines().any(is_directive) {
        return Cow::Borrowed(code);
    }
    let mut out = String::with_capacity(code.len());
    for line in code.split_inclusive('\n').filter(|it| !is_directive(it)) {
        let mut parts = line.split(TYPE);
        out.extend(parts.next());
        let is_part = |it: char| it.is_alphanumeric() || matches!(it, '_' | '$');
        out.extend(parts.map(|it| it.trim_start_matches(is_part)));
    }
    Cow::Owned(out)
}

/// A variable's name without its type, or what marks a [guess](crate::guesses).
pub fn untyped_name(name: &str) -> &str {
    let name = name.strip_prefix(crate::guesses::GUESSED).unwrap_or(name);
    name.split_once(TYPE).map_or(name, |(name, _)| name)
}

/// The field that a variable holds, if a pass made it for one of a parameter that is declared to be
/// an object.
pub fn field_of_object(name: &str) -> Option<&str> {
    let (_, letter) = name.split_once(TYPE)?;
    let field = letter.strip_prefix(OBJECTS)?.strip_prefix('_')?;
    let is_copy = field.bytes().all(|it| it.is_ascii_digit());
    (!is_copy).then_some(field)
}

/// What a variable is declared to be, if it isn't `undefined`. Passes number the names of
/// variables that they copy, and derive names for others from them in different ways.
pub fn declared_primitive(name: &str) -> Option<Primitive> {
    primitive_of(declared_letter(name)?)
}

fn primitive_of(letter: char) -> Option<Primitive> {
    match letter {
        'n' => Some(Primitive::Number),
        's' => Some(Primitive::String),
        'b' => Some(Primitive::Boolean),
        _ => None,
    }
}

/// The letter for a parameter that is declared to hold only objects, `null` or `undefined`.
pub const OBJECTS: char = 'o';

/// Whether a parameter is declared so.
pub fn holds_objects(name: &str) -> bool {
    declared_letter(name) == Some(OBJECTS)
}

/// The letters that stand for typed arrays.
const TYPED_ARRAYS: [(char, TypedArrayKind); 11] = [
    ('i', TypedArrayKind::Int8),
    ('u', TypedArrayKind::Uint8),
    ('c', TypedArrayKind::Uint8Clamped),
    ('h', TypedArrayKind::Int16),
    ('w', TypedArrayKind::Uint16),
    ('l', TypedArrayKind::Int32),
    ('d', TypedArrayKind::Uint32),
    ('f', TypedArrayKind::Float32),
    ('g', TypedArrayKind::Float64),
    ('j', TypedArrayKind::BigInt64),
    ('q', TypedArrayKind::BigUint64),
];

/// The letter for a typed array.
pub fn letter_of(kind: TypedArrayKind) -> Option<char> {
    let mut letters = TYPED_ARRAYS.iter();
    letters
        .find(|(_, it)| *it == kind)
        .map(|(letter, _)| *letter)
}

/// The elements of a variable that is declared to be a typed array.
pub fn declared_elements(name: &str) -> Option<Elements> {
    let letter = declared_letter(name)?;
    let mut letters = TYPED_ARRAYS.iter();
    letters
        .find(|(it, _)| *it == letter)
        .map(|(_, kind)| Elements::One(*kind))
}

/// The letters that stand for the language's classes.
const BUILT_INS: [(char, BuiltInClass); 2] =
    [('t', BuiltInClass::Date), ('v', BuiltInClass::DataView)];

/// The letter for one of the language's classes.
pub fn letter_of_class(class: BuiltInClass) -> Option<char> {
    let mut letters = BUILT_INS.iter();
    letters
        .find(|(_, it)| *it == class)
        .map(|(letter, _)| *letter)
}

/// The class of the language whose instances a variable is declared to hold.
pub fn declared_built_in(name: &str) -> Option<BuiltInClass> {
    let letter = declared_letter(name)?;
    let mut letters = BUILT_INS.iter();
    letters
        .find(|(it, _)| *it == letter)
        .map(|(_, class)| *class)
}

fn declared_letter(name: &str) -> Option<char> {
    let (_, rest) = name.split_once(TYPE)?;
    let letter = rest.chars().next()?;
    let is_copy = |number: &str| !number.is_empty() && number.bytes().all(|it| it.is_ascii_digit());
    (rest.len() == 1 || rest.get(1..)?.strip_prefix('_').is_some_and(is_copy)).then_some(letter)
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

#[cfg(test)]
mod tests {
    use super::{declared_value, untyped_code};

    #[test]
    fn code_loses_the_types_of_values() {
        let marked = |letter, value: &str| {
            let (before, after) = declared_value(letter);
            format!("{before}{value}{after}")
        };
        let inner = marked('n', "a.size");
        let code = format!("({}) + {}", marked('s', "a.text.split(')', 1)[0]"), inner);
        assert_eq!(untyped_code(&code), "(a.text.split(')', 1)[0]) + a.size");
        let nested = marked('s', &format!("f({inner}, 2)"));
        assert_eq!(untyped_code(&nested), "f(a.size, 2)");
        let (before, after) = super::declared_list();
        let list = format!("return {before}all(db){after}.map((it) => it.id);");
        assert_eq!(untyped_code(&list), "return all(db).map((it) => it.id);");
    }
}

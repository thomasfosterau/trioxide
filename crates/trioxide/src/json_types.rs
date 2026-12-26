//! Types for the results of `JSON.parse`, which TypeScript checks nothing of.
//!
//! The JS passes print plain JavaScript, so what a program declares is written into its calls
//! before them: `JSON.parse(text) as Point` becomes `JSON.parse(text, "trioxide:{x:n,y:n}")`. A
//! reviver that isn't a function has no effect. `trioxide_translate::declared` reads these
//! descriptions.

use std::fmt::Write as _;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrowFunctionBody, ArrowFunctionExpression, BindingIdentifier, CallExpression, Expression,
    Function, ReturnStatement, SimpleAssignmentTarget, TSType, TSTypeAnnotation,
    VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::scope::ScopeFlags;
use trioxide_common::ModuleId;
use trioxide_types::{Declaration, DeclaredPart, DeclaredType, Type, TypeOracle};

/// The longest description.
const MAX_LENGTH: usize = 4096;

/// The source of a module with descriptions of the types that its `JSON.parse` calls are declared
/// to return, if it has any.
pub(crate) fn describe_parsed(
    oracle: &mut dyn TypeOracle,
    module: ModuleId,
    source: &str,
    source_type: SourceType,
) -> Option<String> {
    if !source_type.is_typescript() || !source.contains("JSON") {
        return None;
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    let mut finder = Finder::default();
    finder.visit_program(&parsed.program);
    if finder.has_own {
        return None;
    }
    let mut out = String::new();
    let mut done = 0;
    finder.found.sort_unstable_by_key(|(end, _)| *end);
    for (end, declared) in finder.found {
        let Some(declaration) = oracle.declaration_at(module, declared) else {
            continue;
        };
        let Some(text) = Describer::describe(&declaration) else {
            continue;
        };
        out.push_str(&source[done..end]);
        out.push_str(", \"trioxide:");
        out.push_str(&text);
        out.push('"');
        done = end;
    }
    (done > 0).then(|| out + &source[done..])
}

/// Finds the calls, by the end of their argument, and the types that they are declared to return.
#[derive(Default)]
struct Finder {
    found: Vec<(usize, Span)>,
    /// Whether the module has a `JSON` of its own, or changes the global one.
    has_own: bool,
    /// What the function that this is in is declared to return.
    returns: Option<Span>,
}

impl Finder {
    /// `value` is declared to be of the type at `declared`.
    fn declare(&mut self, value: &Expression<'_>, declared: Span) {
        let value = match value {
            Expression::ParenthesizedExpression(it) => &it.expression,
            value => value,
        };
        if let Expression::CallExpression(call) = value
            && is_parse(call)
            && let [text] = &call.arguments[..]
            && !text.is_spread()
        {
            self.found.push((text.span().end as usize, declared));
        }
    }

    /// Goes through a function that is declared to return this.
    fn within(&mut self, returns: Option<Span>, visit: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.returns, returns);
        visit(self);
        self.returns = outer;
    }
}

fn is_parse(it: &CallExpression<'_>) -> bool {
    matches!(&it.callee, Expression::StaticMemberExpression(member)
        if !it.optional
            && !member.optional
            && member.property.name == "parse"
            && matches!(&member.object, Expression::Identifier(id) if id.name == "JSON"))
}

fn annotation(it: Option<&TSTypeAnnotation<'_>>) -> Option<Span> {
    let ty = &it?.type_annotation;
    // It says something about a parameter.
    (!matches!(ty, TSType::TSTypePredicate(_))).then(|| ty.span())
}

impl<'a> Visit<'a> for Finder {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        self.has_own |= it.name == "JSON";
    }

    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        self.has_own |= matches!(it, SimpleAssignmentTarget::StaticMemberExpression(it)
            if matches!(&it.object, Expression::Identifier(id) if id.name == "JSON"));
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_expression(&mut self, it: &Expression<'a>) {
        match it {
            Expression::TSAsExpression(it) => {
                self.declare(&it.expression, it.type_annotation.span());
            }
            Expression::TSTypeAssertion(it) => {
                self.declare(&it.expression, it.type_annotation.span());
            }
            Expression::AssignmentExpression(it) if it.operator.is_assign() => {
                self.declare(&it.right, it.left.span());
            }
            _ => {}
        }
        walk::walk_expression(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        let declared = annotation(it.type_annotation.as_deref());
        if let (Some(declared), Some(init)) = (declared, &it.init) {
            self.declare(init, declared);
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if let (Some(declared), Some(argument)) = (self.returns, &it.argument) {
            self.declare(argument, declared);
        }
        walk::walk_return_statement(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        // The others return something that holds it.
        let is_plain = !it.r#async && !it.generator;
        let returns = annotation(it.return_type.as_deref()).filter(|_| is_plain);
        self.within(returns, |this| walk::walk_function(this, it, flags));
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let returns = annotation(it.return_type.as_deref()).filter(|_| !it.r#async);
        if let Some(declared) = returns
            && !matches!(it.body, ArrowFunctionBody::FunctionBody(_))
        {
            self.declare(it.body.to_expression(), declared);
        }
        self.within(returns, |this| {
            walk::walk_arrow_function_expression(this, it);
        });
    }
}

/// Writes the description of a type.
struct Describer<'d> {
    parts: &'d [DeclaredPart],
    /// The arrays and objects so far, by what tells them apart.
    numbers: Vec<Numbered>,
    out: String,
}

/// What tells arrays and objects of different types apart.
#[derive(PartialEq)]
enum Numbered {
    /// An array of these elements.
    Array(DeclaredType),
    /// An object of any of these types.
    Object(Vec<usize>),
}

impl<'d> Describer<'d> {
    /// The description of a type, if anything in it has a representation of its own.
    fn describe(declaration: &'d Declaration) -> Option<String> {
        let mut describer = Self {
            parts: &declaration.parts,
            numbers: Vec::new(),
            out: String::new(),
        };
        describer.add(&declaration.ty);
        let has_parts = !describer.numbers.is_empty();
        (has_parts && describer.out.len() <= MAX_LENGTH).then_some(describer.out)
    }

    /// Adds the description of a type.
    fn add(&mut self, ty: &DeclaredType) {
        let mut letters = String::new();
        let mut suffix = String::new();
        for member in ty.rest.members() {
            match member {
                Type::Never => {}
                Type::Number(_) => letters.push('n'),
                Type::Boolean => letters.push('b'),
                Type::String => letters.push('s'),
                Type::Null => suffix.push('~'),
                Type::Undefined => suffix.push('?'),
                _ => return self.out.push('*'),
            }
        }
        // They are in the other order in the union.
        let suffix: String = suffix.chars().rev().collect();
        let Ok(part) = self.part(&ty.parts) else {
            return self.out.push('*');
        };
        if let Some(only) = ty.only.filter(|_| part.is_some()) {
            letters = letters.replace('b', if only { "t" } else { "f" });
        }
        match (part, letters.len()) {
            (Some(part), 0) => self.add_part(part),
            (Some(part), _) => {
                self.out.push('(');
                self.out.push_str(&letters);
                self.add_part(part);
                self.out.push(')');
            }
            (None, 1) => self.out.push_str(&letters),
            (None, _) => return self.out.push('*'),
        }
        self.out.push_str(&suffix);
    }

    /// The one array or object that stands for all of these, if there are any. There is none for
    /// arrays and objects together, and for those that have no representation of their own.
    fn part(&self, parts: &[usize]) -> Result<Option<Numbered>, ()> {
        let parts_of = parts.iter().map(|part| &self.parts[*part]);
        let mut arrays = Vec::new();
        for part in parts_of {
            match part {
                DeclaredPart::Array(element) => arrays.push(element),
                // Everything is an `{}`.
                DeclaredPart::Object(properties) => {
                    if properties.is_empty() || !properties.iter().all(|(name, _)| is_plain(name)) {
                        return Err(());
                    }
                }
            }
        }
        match &arrays[..] {
            [] if parts.is_empty() => Ok(None),
            [] => Ok(Some(Numbered::Object(parts.to_vec()))),
            [first, others @ ..] => {
                let is_same = arrays.len() == parts.len() && others.iter().all(|it| it == first);
                let array = Numbered::Array((*first).clone());
                is_same.then_some(Some(array)).ok_or(())
            }
        }
    }

    fn add_part(&mut self, part: Numbered) {
        if let Some(number) = self.numbers.iter().position(|it| *it == part) {
            let _ = write!(self.out, "^{number}.");
            return;
        }
        // Types that are too long can take long as well.
        if self.out.len() > MAX_LENGTH {
            return;
        }
        let content = match &part {
            Numbered::Array(element) => Ok(element.clone()),
            Numbered::Object(parts) => Err(self.merged(parts)),
        };
        self.numbers.push(part);
        match content {
            Ok(element) => {
                self.out.push('[');
                self.add(&element);
                self.out.push(']');
            }
            Err(properties) => {
                let mut separator = '{';
                for (name, ty) in &properties {
                    self.out.push(separator);
                    self.out.push_str(name);
                    self.out.push(':');
                    self.add(ty);
                    separator = ',';
                }
                self.out.push('}');
            }
        }
    }

    /// The properties of all of these objects. Those that some of them don't have are optional.
    fn merged(&self, parts: &[usize]) -> Vec<(&'d str, DeclaredType)> {
        let mut merged: Vec<(&str, DeclaredType)> = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            let DeclaredPart::Object(properties) = &self.parts[*part] else {
                continue;
            };
            let optional = |rest: &Type| Type::union([rest.clone(), Type::Undefined]);
            for (name, ty) in &mut merged {
                if !properties.iter().any(|(own, _)| own == name) {
                    ty.rest = optional(&ty.rest);
                }
            }
            for (name, own) in properties {
                if let Some((_, ty)) = merged.iter_mut().find(|(known, _)| known == name) {
                    let has_boolean =
                        |it: &DeclaredType| it.rest.members().contains(&Type::Boolean);
                    ty.only = match (has_boolean(ty), has_boolean(own)) {
                        (true, true) => ty.only.filter(|it| Some(*it) == own.only),
                        (true, false) => ty.only,
                        (false, _) => own.only,
                    };
                    ty.rest = Type::union([ty.rest.clone(), own.rest.clone()]);
                    ty.parts.extend(&own.parts);
                    ty.parts.sort_unstable();
                    ty.parts.dedup();
                } else {
                    let mut ty = own.clone();
                    if index > 0 {
                        ty.rest = optional(&ty.rest);
                    }
                    merged.push((name, ty));
                }
            }
        }
        merged
    }
}

/// Whether a property's name needs no quotes.
fn is_plain(name: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$');
    !name.is_empty() && name.chars().all(is_part) && !name.starts_with(|c: char| c.is_ascii_digit())
}

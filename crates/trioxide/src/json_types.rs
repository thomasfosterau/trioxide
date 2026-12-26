//! Types for the results of `JSON.parse`, which TypeScript checks nothing of.
//!
//! The JS passes print plain JavaScript, so what a program declares is written into its calls
//! before them: `JSON.parse(text) as Point` becomes `JSON.parse(text, "trioxide:{x:n,y:n}")`. A
//! reviver that isn't a function has no effect. `trioxide_translate::declared` reads these
//! descriptions.

use std::sync::Arc;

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
use trioxide_types::{Shape, Type, TypeOracle};

/// How deep the types go that are described. What is deeper can be anything.
const MAX_DEPTH: usize = 12;

/// The longest description, for types that have the same parts again and again.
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
        let Some(ty) = oracle.declared_type_at(module, declared, MAX_DEPTH) else {
            continue;
        };
        let mut text = String::new();
        describe(&ty, &mut text);
        // Nothing else has a representation of its own.
        if !text.contains(['[', '{']) || text.len() > MAX_LENGTH {
            continue;
        }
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

/// Adds the description of a type.
fn describe(ty: &Type, out: &mut String) {
    match ty {
        Type::Number(_) => out.push('n'),
        Type::Boolean => out.push('b'),
        Type::String => out.push('s'),
        Type::Array(element) => {
            out.push('[');
            describe(element, out);
            out.push(']');
        }
        // Everything is an `{}`.
        Type::Object(shape)
            if !shape.properties.is_empty()
                && shape.properties.iter().all(|(name, _)| is_plain(name)) =>
        {
            let mut separator = '{';
            for (name, ty) in &shape.properties {
                out.push(separator);
                out.push_str(name);
                out.push(':');
                describe(ty, out);
                separator = ',';
            }
            out.push('}');
        }
        Type::Union(members) => {
            let has = |nullish: &Type| members.contains(nullish);
            let mut others = members
                .iter()
                .filter(|it| !matches!(it, Type::Null | Type::Undefined));
            let mut merged = None;
            let other = match (others.next(), others.next()) {
                (Some(other), None) => other,
                (Some(_), Some(_)) => match merge_objects(members) {
                    Some(all) => merged.insert(all),
                    None => return out.push('*'),
                },
                (None, _) => return out.push('*'),
            };
            let start = out.len();
            describe(other, out);
            if &out[start..] == "*" {
                return;
            }
            if has(&Type::Null) {
                out.push('~');
            }
            if has(&Type::Undefined) {
                out.push('?');
            }
        }
        _ => out.push('*'),
    }
}

/// One type for all objects in a union, with the properties of all of them. Those that some of the
/// objects don't have are optional. `None` if anything else is in the union.
fn merge_objects(members: &[Type]) -> Option<Type> {
    let mut shapes = Vec::new();
    for member in members {
        match member {
            Type::Null | Type::Undefined => {}
            Type::Object(shape) => shapes.push(shape),
            _ => return None,
        }
    }
    let mut names = Vec::new();
    for (name, _) in shapes.iter().flat_map(|it| &it.properties) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let properties = names.into_iter().map(|name| {
        let types = shapes.iter().map(|shape| {
            let mut own = shape.properties.iter();
            let own = own.find(|(own, _)| own == name);
            own.map_or(Type::Undefined, |(_, ty)| ty.clone())
        });
        let ty = Type::union(types);
        (name.clone(), ty)
    });
    Some(Type::Object(Arc::new(Shape {
        properties: properties.collect(),
        exact: false,
    })))
}

/// Whether a property's name needs no quotes.
fn is_plain(name: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$');
    !name.is_empty() && name.chars().all(is_part) && !name.starts_with(|c: char| c.is_ascii_digit())
}

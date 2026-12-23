//! Component scripts and `load` functions.

use std::fmt::Write as _;

use oxc_ast::ast::{
    BindingPattern, CallExpression, Declaration, Expression, FormalParameters, ObjectPattern,
    PropertyKey, Statement, VariableDeclaration, VariableDeclarationKind, VariableDeclarator,
};
use oxc_span::GetSpan as _;
use rustc_hash::FxHashMap;

use super::{
    Binding, Lowered, Lowerer, Prop, Return, declaration, function_declaration, rust_name,
    unsupported,
};
use crate::types::{Nullish, Type};

/// A component's struct, as it is put together.
#[derive(Default)]
struct Struct {
    fields: String,
    /// The fields' values before the script runs.
    initial: String,
    script: String,
}

impl Struct {
    fn field(&mut self, name: &str, ty: &str, initial: &str) {
        let _ = write!(self.fields, "{name}: {ty}, ");
        let _ = write!(self.initial, "{name}: {initial}, ");
    }
}

impl<'a> Lowerer<'a> {
    pub(super) fn component(&mut self, unit: usize) {
        self.unit = unit;
        self.ret = Return::None;
        self.closures.clear();
        self.scopes = vec![FxHashMap::default()];
        let body = self.units[unit].body;
        let mut methods = Vec::new();
        for function in body.iter().filter_map(function_declaration) {
            let Some(id) = &function.id else { continue };
            match self.signature(function) {
                Ok(mut signature) => {
                    if signature.name == "mount" {
                        signature.name.push('_');
                    }
                    self.bind(&id.name, Binding::Method(signature.clone()));
                    methods.push((function, signature));
                }
                Err(error) => {
                    self.bind(&id.name, Binding::Unusable(String::new()));
                    self.record(Err(error));
                }
            }
        }
        let mut out = Struct::default();
        for statement in body {
            let result = match statement {
                Statement::ImportDeclaration(import) if import.specifiers.is_none() => {
                    unsupported(import.span, "imports for side effects aren't supported")
                }
                Statement::ImportDeclaration(_) | Statement::FunctionDeclaration(_) => Ok(()),
                statement => match declaration(statement) {
                    Some(Declaration::VariableDeclaration(variables)) => {
                        self.variables_of_component(variables, &mut out)
                    }
                    Some(
                        Declaration::TSTypeAliasDeclaration(_)
                        | Declaration::TSInterfaceDeclaration(_),
                    ) => Ok(()),
                    Some(other) => unsupported(other.span(), "this isn't supported"),
                    None => self.statement(statement, &mut out.script),
                },
            };
            self.record(result);
        }
        let app = self.app;
        let index = self.units[unit].component.expect("it is a component");
        let template = self.fragment(&app.components[index].fragment.nodes, None);

        let mut code = String::new();
        for (function, signature) in methods {
            let result = self.function(function, &signature, "self: &Rc<Self>, ", &mut code);
            self.record(result);
        }
        let name = self.components[&unit].clone();
        let mut props = String::new();
        for prop in self.component_props(unit).unwrap_or_default() {
            let field = rust_name(&prop.name, trioxide_common::Span::default());
            let _ = write!(
                props,
                "{}: {}, ",
                if prop.ty == Type::Children {
                    "children".into()
                } else {
                    field.unwrap_or_default()
                },
                self.prop_type(&prop)
            );
        }
        let Struct {
            fields,
            initial,
            script,
        } = out;
        let _ = write!(
            self.items,
            "struct {name}Props {{ {props} }}
            struct {name} {{ {fields} }}
            impl {name} {{
                fn mount(props: {name}Props, at: ui::Target) {{
                    let this = Rc::new(Self {{ {initial} }});
                    {script}
                    {template}
                }}
                {code}
            }}
            "
        );
    }

    /// The type a prop is passed as.
    pub(super) fn prop_type(&self, prop: &Prop) -> String {
        match &prop.ty {
            Type::Children => "ui::Children".into(),
            ty => {
                let ty = super::types::optional_type(ty.clone(), prop.optional);
                format!("Rc<dyn Fn() -> {}>", self.objects.rust(&ty))
            }
        }
    }

    /// The props a component declares.
    pub(super) fn component_props(&mut self, unit: usize) -> Lowered<Vec<Prop>> {
        if let Some(props) = self.props.get(&unit) {
            return Ok(props.clone());
        }
        let current = std::mem::replace(&mut self.unit, unit);
        let mut props = Ok(Vec::new());
        for statement in self.units[unit].body {
            let Some(Declaration::VariableDeclaration(variables)) = declaration(statement) else {
                continue;
            };
            for declarator in &variables.declarations {
                if rune(declarator).is_some_and(|(name, _)| name == "$props") {
                    props = match &declarator.type_annotation {
                        Some(annotation) => self.props_type(&annotation.type_annotation),
                        None => unsupported(declarator.span, "the props need a type annotation"),
                    };
                }
            }
        }
        let props = match props {
            Ok(props) => props,
            // The component itself reports it.
            Err(error) if current != unit => {
                self.unit = current;
                return unsupported(error.span, "");
            }
            Err(error) => return Err(error),
        };
        self.unit = current;
        self.props.insert(unit, props.clone());
        Ok(props)
    }

    fn variables_of_component(
        &mut self,
        variables: &'a VariableDeclaration<'a>,
        out: &mut Struct,
    ) -> Lowered<()> {
        let constant = match variables.kind {
            VariableDeclarationKind::Const => true,
            VariableDeclarationKind::Let => false,
            _ => return unsupported(variables.span, "only `let` and `const` are supported"),
        };
        for declarator in &variables.declarations {
            // If this fails, the uses of the variable shouldn't be errors too.
            for name in names(&declarator.id) {
                self.bind(name, Binding::Unusable(String::new()));
            }
            self.variable_of_component(declarator, constant, out)?;
        }
        Ok(())
    }

    fn variable_of_component(
        &mut self,
        declarator: &'a VariableDeclarator<'a>,
        constant: bool,
        out: &mut Struct,
    ) -> Lowered<()> {
        let rune = rune(declarator);
        if let (Some(("$props", _)), BindingPattern::ObjectPattern(pattern)) =
            (&rune, &declarator.id)
        {
            return self.props(pattern, out);
        }
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return unsupported(declarator.id.span(), "destructuring isn't supported here");
        };
        let js = id.name.to_string();
        let name = rust_name(&js, id.span)?;
        let annotation = match &declarator.type_annotation {
            Some(annotation) => Some(self.resolve(&annotation.type_annotation)?),
            None => None,
        };
        let binding = match rune {
            Some(("$derived", call)) => {
                let expression = only_argument(call)?;
                let annotation = self.rune_type(call, annotation)?;
                self.closures.push(true);
                let value = self.expression(expression, annotation.as_ref());
                self.closures.pop();
                let value = Self::annotated(value?, annotation, expression.span())?;
                let compute = self.closure("", &value.owned());
                let _ = writeln!(out.script, "this.{name}.init({compute});");
                self.derived(name, js.clone(), value.ty, expression, out)?
            }
            Some(("$derived.by", call)) => {
                let function = only_argument(call)?;
                let annotation = self.rune_type(call, annotation)?;
                let (compute, ty) = self.computation(function, annotation)?;
                let _ = writeln!(out.script, "this.{name}.init({compute});");
                self.derived(name, js.clone(), ty, function, out)?
            }
            None | Some(("$state", _)) => {
                let init = match (&rune, &declarator.init) {
                    (Some((_, call)), _) => only_argument(call)?,
                    (None, Some(init)) => init,
                    (None, None) => {
                        return unsupported(
                            declarator.span,
                            "this variable needs an initial value",
                        );
                    }
                };
                let state = rune.is_some();
                let annotation = match rune {
                    Some((_, call)) => self.rune_type(call, annotation)?,
                    None => annotation,
                };
                let value = self.expression(init, annotation.as_ref())?;
                let value = Self::annotated(value, annotation, init.span())?;
                Self::check_data(&value.ty, init)?;
                let _ = writeln!(out.script, "this.{name}.init({});", value.owned());
                out.field(
                    &name,
                    &format!("ui::Slot<{}>", self.objects.rust(&value.ty)),
                    if state {
                        "ui::Slot::state()"
                    } else {
                        "ui::Slot::plain()"
                    },
                );
                Binding::Slot {
                    name,
                    js: js.clone(),
                    ty: value.ty,
                    constant,
                }
            }
            Some((_, call)) => {
                return unsupported(
                    call.span,
                    "only `$state`, `$derived`, `$derived.by` and destructured `$props` are \
                     supported",
                );
            }
        };
        self.bind(&js, binding);
        Ok(())
    }

    fn derived(
        &mut self,
        name: String,
        js: String,
        ty: Type,
        init: &Expression<'a>,
        out: &mut Struct,
    ) -> Lowered<Binding> {
        Self::check_data(&ty, init)?;
        let rust = format!("ui::Derived<{}>", self.objects.rust(&ty));
        out.field(&name, &rust, "ui::Derived::new()");
        Ok(Binding::Derived { name, js, ty })
    }

    /// Whether a variable can hold a value of the type.
    pub(super) fn check_data(ty: &Type, init: &Expression<'a>) -> Lowered<()> {
        match ty {
            Type::Void | Type::Children => {
                unsupported(init.span(), "this can't be kept in a variable")
            }
            Type::Missing(nullish) => unsupported(
                init.span(),
                format!(
                    "this is only ever {0}; annotate what else it can be, as in `string | {0}`",
                    nullish.text()
                ),
            ),
            _ => Ok(()),
        }
    }

    /// The type argument of a rune, or else the variable's annotation.
    fn rune_type(
        &mut self,
        call: &'a CallExpression<'a>,
        annotation: Option<Type>,
    ) -> Lowered<Option<Type>> {
        match &call.type_arguments {
            Some(arguments) => Ok(Some(self.resolve(&arguments.params[0])?)),
            None => Ok(annotation),
        }
    }

    /// `let { a, b = 1 }: Props = $props()`.
    fn props(&mut self, pattern: &'a ObjectPattern<'a>, out: &mut Struct) -> Lowered<()> {
        if let Some(rest) = &pattern.rest {
            return unsupported(rest.span, "rest props aren't supported");
        }
        let props = self.component_props(self.unit)?;
        for property in &pattern.properties {
            let PropertyKey::StaticIdentifier(key) = &property.key else {
                return unsupported(property.key.span(), "this key isn't supported");
            };
            let Some(prop) = props.iter().find(|prop| prop.name == key.name.as_str()) else {
                return unsupported(
                    property.span,
                    match key.name.as_str() {
                        "data" => "there is no `data`: this page has no `load` in a +page.ts",
                        _ => "this prop isn't in the props' type, or isn't supported",
                    },
                );
            };
            let (target, default) = match &property.value {
                BindingPattern::AssignmentPattern(assignment) => {
                    (&assignment.left, Some(&assignment.right))
                }
                target => (target, None),
            };
            let BindingPattern::BindingIdentifier(id) = target else {
                return unsupported(target.span(), "nested destructuring isn't supported");
            };
            let name = rust_name(&id.name, id.span)?;
            let field = rust_name(&prop.name, key.span)?;
            let mut ty = super::types::optional_type(prop.ty.clone(), prop.optional);
            if prop.ty == Type::Children {
                out.field(&name, "ui::Children", "props.children");
                ty = Type::Children;
            } else if let Some(default) = default {
                let inner = match ty {
                    Type::Maybe(inner, Nullish::Undefined) => *inner,
                    ty => ty,
                };
                if !matches!(
                    default.get_inner_expression(),
                    Expression::NumericLiteral(_)
                        | Expression::StringLiteral(_)
                        | Expression::BooleanLiteral(_)
                ) {
                    return unsupported(default.span(), "a prop's default must be a literal");
                }
                let value = self.typed(default, &inner)?;
                let rust = format!("Rc<dyn Fn() -> {}>", self.objects.rust(&inner));
                let initial = if prop.optional {
                    format!(
                        "ui::prop(move || (props.{field})().unwrap_or_else(|| {}))",
                        value.owned()
                    )
                } else {
                    format!("props.{field}")
                };
                out.field(&name, &rust, &initial);
                ty = inner;
            } else {
                let rust = format!("Rc<dyn Fn() -> {}>", self.objects.rust(&ty));
                out.field(&name, &rust, &format!("props.{field}"));
            }
            self.bind(&id.name, Binding::Prop { name, ty });
        }
        Ok(())
    }

    /// Lowers the `load` function of the current module to `load_{index}` and returns the type
    /// of its data.
    pub(super) fn load(&mut self, route: &[String], index: usize) -> Lowered<Type> {
        let mut found = None;
        let body = self.units[self.unit].body;
        for statement in body {
            let Statement::ExportDeclaration(export) = statement else {
                continue;
            };
            match &export.declaration {
                Declaration::FunctionDeclaration(function)
                    if function.id.as_ref().is_some_and(|id| id.name == "load") =>
                {
                    let body = function.body.as_deref();
                    found = body.map(|body| {
                        (
                            &*function.params,
                            &body.statements,
                            body.span,
                            function.r#async,
                        )
                    });
                }
                Declaration::VariableDeclaration(variables) => {
                    let load = variables.declarations.iter().find(|d| {
                        d.id.get_binding_identifier()
                            .is_some_and(|id| id.name == "load")
                    });
                    let Some(load) = load else { continue };
                    let init = load.init.as_ref().map(Expression::get_inner_expression);
                    let Some(Expression::ArrowFunctionExpression(arrow)) = init else {
                        return unsupported(load.span, "`load` must be a function");
                    };
                    let oxc_ast::ast::ArrowFunctionBody::FunctionBody(body) = &arrow.body else {
                        return unsupported(arrow.span, "`load` needs a body in braces");
                    };
                    found = Some((&*arrow.params, &body.statements, body.span, arrow.r#async));
                }
                _ => {}
            }
        }
        let Some((params, statements, span, is_async)) = found else {
            return unsupported(
                trioxide_common::Span::new(0, 0),
                "this file must export a `load` function",
            );
        };
        if is_async {
            return unsupported(span, "an async `load` isn't supported");
        }
        self.scopes = vec![FxHashMap::default()];
        self.closures.clear();
        self.load_params(params, route)?;
        self.ret = Return::Load(None);
        let code = self.body(statements, span)?;
        let Return::Load(Some(ty)) = std::mem::replace(&mut self.ret, Return::None) else {
            return unsupported(span, "`load` must return an object");
        };
        let _ = writeln!(
            self.items,
            "fn load_{index}(params: &[String]) -> Result<{}, ui::HttpError> {{ {code} }}",
            self.objects.rust(&ty)
        );
        Ok(ty)
    }

    fn load_params(&mut self, params: &'a FormalParameters<'a>, route: &[String]) -> Lowered<()> {
        let Some(event) = params.items.first() else {
            return Ok(());
        };
        let message = "`load` can only take `{ params }`";
        let BindingPattern::ObjectPattern(pattern) = &event.pattern else {
            return unsupported(event.span, message);
        };
        for property in &pattern.properties {
            match (&property.key, &property.value) {
                (PropertyKey::StaticIdentifier(key), BindingPattern::BindingIdentifier(id))
                    if key.name == "params" =>
                {
                    self.bind(&id.name, Binding::Params(route.to_vec()));
                }
                _ => return unsupported(property.span, message),
            }
        }
        Ok(())
    }
}

/// The rune a variable is initialised with, if it is one, and its call.
fn rune<'a>(declarator: &'a VariableDeclarator<'a>) -> Option<(&'a str, &'a CallExpression<'a>)> {
    let Some(Expression::CallExpression(call)) = declarator
        .init
        .as_ref()
        .map(Expression::get_inner_expression)
    else {
        return None;
    };
    match &call.callee {
        Expression::Identifier(id) if id.name.starts_with('$') => Some((id.name.as_str(), call)),
        Expression::StaticMemberExpression(member) => match &member.object {
            Expression::Identifier(id) if id.name == "$derived" && member.property.name == "by" => {
                Some(("$derived.by", call))
            }
            Expression::Identifier(id) if id.name.starts_with('$') => Some(("$", call)),
            _ => None,
        },
        _ => None,
    }
}

fn only_argument<'a>(call: &'a CallExpression<'a>) -> Lowered<&'a Expression<'a>> {
    match call.arguments.as_slice() {
        [argument] if argument.as_expression().is_some() => {
            Ok(argument.as_expression().expect("just checked"))
        }
        _ => unsupported(call.span, "this needs an initial value"),
    }
}

/// The variables a pattern declares.
fn names<'a>(pattern: &'a BindingPattern<'a>) -> Vec<&'a str> {
    match pattern {
        BindingPattern::BindingIdentifier(id) => vec![id.name.as_str()],
        BindingPattern::ObjectPattern(pattern) => pattern
            .properties
            .iter()
            .flat_map(|p| names(&p.value))
            .collect(),
        BindingPattern::AssignmentPattern(assignment) => names(&assignment.left),
        BindingPattern::ArrayPattern(_) => Vec::new(),
    }
}

//! Templates.

use std::fmt::Write as _;

use oxc_ast::ast::Expression;
use oxc_parser::Parser;
use oxc_span::{GetSpan as _, SourceType};
use trioxide_common::{Diagnostic, Span};
use trioxide_native::quote;

use super::{Binding, Lowered, Lowerer, blanked, rust_name, types::optional_type, unsupported};
use crate::{
    app::{Attribute, AttributeKind, AttributeValue, Fragment, Node, NodeKind, Range},
    types::{Format, Nullish, Type, Value},
};

/// Attributes Svelte sets as boolean properties.
const PROPERTIES: &[&str] = &[
    "checked",
    "controls",
    "disabled",
    "formnovalidate",
    "inert",
    "loop",
    "multiple",
    "novalidate",
    "open",
    "playsinline",
    "readonly",
    "required",
    "reversed",
];

/// Elements that need more than creating them and setting their attributes.
const UNSUPPORTED_ELEMENTS: &[&str] = &[
    "audio", "canvas", "iframe", "math", "object", "pre", "script", "select", "slot", "style",
    "svg", "template", "textarea", "video",
];

/// Elements whose whitespace-only texts Svelte removes.
const NO_WHITESPACE: &[&str] = &[
    "colgroup", "datalist", "table", "tbody", "tfoot", "thead", "tr",
];

impl<'a> Lowerer<'a> {
    fn parse(&mut self, range: &Range) -> Lowered<&'a Expression<'a>> {
        let source = self.units[self.unit].source;
        let text = blanked(self.allocator, source, range.start, range.end);
        match Parser::new(self.allocator, text, SourceType::ts()).parse_expression() {
            Ok(expression) => Ok(self.allocator.alloc(expression)),
            Err(errors) => {
                let path = self.units[self.unit].path.to_path_buf();
                self.errors.extend(
                    errors
                        .iter()
                        .map(|error| Diagnostic::from_oxc(error, Some(path.clone()))),
                );
                unsupported(range.span(), "")
            }
        }
    }

    /// Code that adds `nodes` at `at`. `parent` is the element they are in, if they are
    /// directly in one.
    pub(super) fn fragment(&mut self, nodes: &'a [Node], parent: Option<&str>) -> String {
        let mut out = String::new();
        let nodes = clean(nodes, parent);
        let mut rest = nodes.as_slice();
        while let Some(first) = rest.first() {
            let texts = rest.iter().take_while(|node| node.is_text()).count();
            let result = if texts > 0 {
                let (run, others) = rest.split_at(texts);
                rest = others;
                self.text(run, &mut out)
            } else {
                rest = &rest[1..];
                match first {
                    Cleaned::Node(node) => self.node(node, &mut out),
                    Cleaned::Text(_) => unreachable!("texts are taken above"),
                }
            };
            self.record(result);
        }
        out
    }

    /// Adjacent texts and `{expression}`s are one DOM text.
    fn text(&mut self, run: &[Cleaned<'a>], out: &mut String) -> Lowered<()> {
        if let [Cleaned::Text(text)] = run {
            let _ = writeln!(out, "ui::text(at, {});", quote(text));
            return Ok(());
        }
        let mut format = Format::default();
        self.closures.push(true);
        let mut result = Ok(());
        for part in run {
            match part {
                Cleaned::Text(text) => format.text(text),
                Cleaned::Node(node) => {
                    let NodeKind::ExpressionTag { expression } = &node.kind else {
                        unreachable!("only texts and expressions are in a run")
                    };
                    let text = self
                        .parse(expression)
                        .and_then(|expression| self.text_of(expression, Some("")));
                    match text {
                        Ok(text) => format.arg(text),
                        Err(error) => result = Err(error),
                    }
                }
            }
        }
        self.closures.pop();
        result?;
        let _ = writeln!(
            out,
            "ui::dynamic_text(at, {});",
            self.closure("", &format.finish())
        );
        Ok(())
    }

    /// Lowers code of a closure that is kept.
    fn kept<T>(&mut self, lower: impl FnOnce(&mut Self) -> Lowered<T>) -> Lowered<T> {
        self.closures.push(true);
        let result = lower(self);
        self.closures.pop();
        result
    }

    /// A closure that adds `fragment`.
    fn block(&mut self, fragment: Option<&'a Fragment>) -> String {
        let Some(fragment) = fragment else {
            return "|_| {}".into();
        };
        self.closures.push(true);
        let code = self.scoped(|this| this.fragment(&fragment.nodes, None));
        self.closures.pop();
        self.closure("at", &code)
    }

    fn node(&mut self, node: &'a Node, out: &mut String) -> Lowered<()> {
        match &node.kind {
            NodeKind::RegularElement {
                name,
                scope,
                attributes,
                fragment,
            } => self.element(node.span(), (name, scope), attributes, fragment, out),
            NodeKind::Component {
                name,
                attributes,
                fragment,
            } => self.child(node.span(), name, attributes, fragment, out),
            NodeKind::IfBlock {
                test,
                consequent,
                alternate,
            } => {
                let test = self.parse(test)?;
                let test = self.kept(|this| this.condition(test))?;
                let test = self.closure("", &test.owned());
                let consequent = self.block(Some(consequent));
                let alternate = self.block(alternate.as_ref());
                let _ = writeln!(out, "ui::if_block(at, {test}, {consequent}, {alternate});");
                Ok(())
            }
            NodeKind::EachBlock { .. } => self.each(node, out),
            NodeKind::RenderTag { expression } => {
                let expression = self.parse(expression)?;
                if let Expression::CallExpression(call) = expression
                    && call.arguments.is_empty()
                    && !call.optional
                    && let Expression::Identifier(id) = &call.callee
                    && let Some(Binding::Prop {
                        name,
                        ty: Type::Children,
                    }) = self.binding(&id.name, id.span)?
                {
                    let _ = writeln!(out, "(this.{name})(at);");
                    return Ok(());
                }
                unsupported(node.span(), "only `{@render children()}` is supported")
            }
            NodeKind::SvelteHead { fragment } => {
                for node in &fragment.nodes {
                    match &node.kind {
                        NodeKind::Comment => {}
                        NodeKind::Text { data } if data.trim().is_empty() => {}
                        NodeKind::TitleElement { fragment } => self.title(fragment, out)?,
                        _ => {
                            return unsupported(
                                node.span(),
                                "only `<title>` is supported in `<svelte:head>`",
                            );
                        }
                    }
                }
                Ok(())
            }
            _ => unsupported(node.span(), "this isn't supported in a template"),
        }
    }

    fn title(&mut self, fragment: &'a Fragment, out: &mut String) -> Lowered<()> {
        let title = self.kept(|this| this.parts(&fragment.nodes))?;
        let title = self.closure("", &title);
        let _ = writeln!(out, "ui::title({title});");
        Ok(())
    }

    /// Texts and expressions as one `String`, with nothing for `null` and `undefined`.
    fn parts(&mut self, parts: &'a [Node]) -> Lowered<String> {
        if let Some(text) = static_text(parts) {
            return Ok(Value::string_literal(&text).owned());
        }
        let mut format = Format::default();
        for part in parts {
            match &part.kind {
                NodeKind::Text { data } => format.text(data),
                NodeKind::ExpressionTag { expression } => {
                    let expression = self.parse(expression)?;
                    format.arg(self.text_of(expression, Some(""))?);
                }
                _ => return unsupported(part.span(), "this isn't supported here"),
            }
        }
        Ok(format.finish())
    }

    fn each(&mut self, node: &'a Node, out: &mut String) -> Lowered<()> {
        let NodeKind::EachBlock {
            expression,
            context,
            index,
            key,
            body,
            fallback,
        } = &node.kind
        else {
            unreachable!("only for each blocks")
        };
        let items = self.parse(expression)?;
        let items = self.kept(|this| this.expression(items, None))?;
        let Type::Array(item) = &items.ty else {
            return unsupported(expression.span(), "only arrays are supported here");
        };
        let item = (**item).clone();
        let item_name = match context {
            Some(Range {
                name: Some(name), ..
            }) => Some(name),
            Some(context) => {
                return unsupported(context.span(), "destructuring isn't supported here");
            }
            None => None,
        };
        let items = self.closure("", &items.owned());
        let mut names = Vec::new();
        for (name, ty) in [(item_name, item), (index.as_ref(), Type::Number)] {
            names.push(match name {
                Some(name) => (rust_name(name, node.span())?, Some((name, ty))),
                None => ("_".to_string(), None),
            });
        }
        let params = format!("{}, {}", names[0].0, names[1].0);

        let key = match key {
            None => None,
            Some(range) => {
                let expression = self.parse(range)?;
                self.closures.push(true);
                let key = self.scoped(|this| {
                    for (rust, item) in &names {
                        if let Some((name, ty)) = item {
                            let depth = this.closures.len();
                            this.bind(
                                name,
                                Binding::Local {
                                    name: rust.clone(),
                                    ty: ty.clone(),
                                    constant: true,
                                    depth,
                                },
                            );
                        }
                    }
                    this.expression(expression, None)
                });
                self.closures.pop();
                let key = key?;
                if !matches!(key.ty, Type::Number | Type::String | Type::Boolean) {
                    return unsupported(range.span(), "a key must be a number, string or boolean");
                }
                Some(self.closure(&params, &format!("ui::Key::from({})", key.owned())))
            }
        };

        self.closures.push(true);
        let content = self.scoped(|this| {
            for (rust, item) in &names {
                if let Some((name, ty)) = item {
                    this.bind(
                        name,
                        Binding::Item {
                            name: rust.clone(),
                            ty: ty.clone(),
                        },
                    );
                }
            }
            this.scoped(|this| this.fragment(&body.nodes, None))
        });
        self.closures.pop();
        let content = self.closure(&format!("at, {params}"), &content);
        let fallback = self.block(fallback.as_ref());
        let _ = match key {
            Some(key) => writeln!(
                out,
                "ui::keyed_each(at, {items}, {key}, {content}, {fallback});"
            ),
            None => writeln!(out, "ui::each(at, {items}, {content}, {fallback});"),
        };
        Ok(())
    }

    fn element(
        &mut self,
        span: Span,
        (name, scope): (&str, &str),
        attributes: &'a [Attribute],
        fragment: &'a Fragment,
        out: &mut String,
    ) -> Lowered<()> {
        if UNSUPPORTED_ELEMENTS.contains(&name) || name.contains('-') {
            return unsupported(span, format!("`<{name}>` isn't supported"));
        }
        let _ = writeln!(out, "{{ let node = ui::element(at, {});", quote(name));
        // Bindings depend on the other attributes, such as `type`.
        let (bindings, others): (Vec<_>, Vec<_>) = attributes
            .iter()
            .partition(|attribute| matches!(attribute.kind, AttributeKind::BindDirective { .. }));
        let result = self.class(attributes, scope, out);
        self.record(result);
        for attribute in others.into_iter().chain(bindings) {
            let result = self.attribute(name, attribute, attributes, out);
            self.record(result);
        }
        let content = self.scoped(|this| this.fragment(&fragment.nodes, Some(name)));
        if !content.is_empty() {
            let _ = write!(out, "let at = ui::inside(node); {content}");
        }
        out.push_str("}\n");
        Ok(())
    }

    /// The `class` attribute, `class:` directives and the class that scopes the styles.
    fn class(&mut self, attributes: &'a [Attribute], scope: &str, out: &mut String) -> Lowered<()> {
        let mut value = None;
        let mut directives = String::new();
        for attribute in attributes {
            match &attribute.kind {
                AttributeKind::Attribute { name, value: class } if name == "class" => {
                    value = Some(class);
                }
                AttributeKind::ClassDirective { name, expression } => {
                    let expression = self.parse(expression)?;
                    let test = self.kept(|this| this.condition(expression))?;
                    let _ = write!(
                        directives,
                        "if {} {{ if !class.is_empty() {{ class.push(' '); }} class.push_str({}); }}",
                        test.owned(),
                        quote(name)
                    );
                }
                _ => {}
            }
        }
        let text = match value {
            None | Some(AttributeValue::Flag(_)) => "String::new()".into(),
            Some(AttributeValue::Parts(parts)) if static_text(parts).is_some() => {
                let text = static_text(parts).unwrap_or_default();
                // Svelte tidies classes that are written out.
                let text = text.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
                if directives.is_empty() {
                    let class = if scope.is_empty() || text.is_empty() {
                        format!("{text}{scope}")
                    } else {
                        format!("{text} {scope}")
                    };
                    if !class.is_empty() || value.is_some() {
                        let _ = writeln!(out, "ui::attribute(node, \"class\", {});", quote(&class));
                    }
                    return Ok(());
                }
                Value::string_literal(&text).owned()
            }
            Some(AttributeValue::Parts(parts)) => self.kept(|this| this.parts(parts))?,
            Some(AttributeValue::Expression(node)) => {
                let NodeKind::ExpressionTag { expression } = &node.kind else {
                    return unsupported(node.span(), "this isn't supported here");
                };
                let range = expression;
                let expression = self.parse(range)?;
                let value = self.kept(|this| this.expression(expression, None))?;
                let text = match &value.ty {
                    Type::String => Some(value.owned()),
                    Type::Maybe(ty, _) if **ty == Type::String => Some(format!(
                        "{}.unwrap_or_default()",
                        Value::compound(value.owned(), value.ty.clone()).operand()
                    )),
                    _ => None,
                };
                match text {
                    Some(text) => text,
                    None => return unsupported(range.span(), "a class must be a string"),
                }
            }
        };
        if value.is_none() && directives.is_empty() {
            if !scope.is_empty() {
                let _ = writeln!(out, "ui::attribute(node, \"class\", {});", quote(scope));
            }
            return Ok(());
        }
        let scope = quote(scope);
        let body = if directives.is_empty() {
            format!("ui::class(&{text}, {scope})")
        } else {
            // Directives go after the scoping class.
            format!(
                "let mut class = ui::class(&{text}, {scope}).unwrap_or_default(); {directives} \
                 ui::class(&class, \"\")"
            )
        };
        let class = self.closure("", &body);
        let _ = writeln!(out, "ui::dynamic_attribute(node, \"class\", {class});");
        Ok(())
    }

    fn attribute(
        &mut self,
        element: &str,
        attribute: &'a Attribute,
        all: &'a [Attribute],
        out: &mut String,
    ) -> Lowered<()> {
        let (name, value) = match &attribute.kind {
            AttributeKind::Attribute { name, .. } if name == "class" => return Ok(()),
            AttributeKind::ClassDirective { .. } => return Ok(()),
            AttributeKind::Attribute { name, value } => (name.to_ascii_lowercase(), value),
            AttributeKind::BindDirective { name, expression } => {
                return self.bind_directive(element, name, expression, all, out);
            }
            AttributeKind::Other => {
                return unsupported(attribute.span(), "this isn't supported on an element");
            }
        };
        if matches!(name.as_str(), "autofocus" | "muted" | "style") && name != "style" {
            return unsupported(attribute.span(), format!("`{name}` isn't supported"));
        }
        let node = match value {
            AttributeValue::Flag(_) => {
                let _ = writeln!(out, "ui::attribute(node, {}, \"\");", quote(&name));
                return Ok(());
            }
            AttributeValue::Parts(parts) => {
                if let Some(text) = static_text(parts) {
                    let _ = writeln!(
                        out,
                        "ui::attribute(node, {}, {});",
                        quote(&name),
                        quote(&text)
                    );
                    return Ok(());
                }
                let value = self.kept(|this| this.parts(parts))?;
                let _ = if name == "value" {
                    return unsupported(attribute.span(), "give `value` a single expression");
                } else {
                    writeln!(
                        out,
                        "ui::dynamic_attribute(node, {}, {});",
                        quote(&name),
                        self.closure("", &format!("Some({value})"))
                    )
                };
                return Ok(());
            }
            AttributeValue::Expression(node) => node,
        };
        let NodeKind::ExpressionTag { expression: range } = &node.kind else {
            return unsupported(node.span(), "this isn't supported here");
        };
        let expression = self.parse(range)?;
        if let Some(event) = name.strip_prefix("on") {
            let handler = Type::Function(vec![Type::Event], Box::new(Type::Void));
            let code = match expression.get_inner_expression() {
                Expression::ArrowFunctionExpression(_) | Expression::Identifier(_) => {
                    self.kept(|this| this.handler(expression, &handler))?
                }
                other => return unsupported(other.span(), "this must be a function"),
            };
            let _ = writeln!(out, "ui::listen(node, {}, {code});", quote(event));
            return Ok(());
        }
        let value = self.kept(|this| this.expression(expression, None))?;
        let quoted = quote(&name);
        if PROPERTIES.contains(&name.as_str()) {
            if value.ty != Type::Boolean {
                return unsupported(range.span(), format!("`{name}` must be a boolean"));
            }
            let value = self.closure("", &value.owned());
            let _ = writeln!(out, "ui::dynamic_property(node, {quoted}, {value});");
            return Ok(());
        }
        if name == "value" {
            let text = value.display(Some("")).filter(|_| element == "input");
            let Some(text) = text else {
                return unsupported(range.span(), "`value` is only supported on `<input>`");
            };
            let value = self.closure("", &format!("({text}).to_string()"));
            let _ = writeln!(out, "ui::dynamic_value(node, {value});");
            return Ok(());
        }
        // Svelte assigns these to the property of that name, if the element has one.
        let scalar = match &value.ty {
            Type::Number | Type::Boolean => Some(format!("Some(({}).into())", value.owned())),
            Type::Maybe(ty, _) if matches!(**ty, Type::Number | Type::Boolean) => {
                Some(format!("({}).map(Into::into)", value.owned()))
            }
            _ => None,
        };
        if let Some(code) = scalar {
            let code = self.closure("", &code);
            let _ = writeln!(out, "ui::dynamic_scalar(node, {quoted}, {code});");
            return Ok(());
        }
        let code = match &value.ty {
            Type::Maybe(ty, _) => Value::place("it", (**ty).clone())
                .display(None)
                .map(|text| format!("({}).map(|it| ({text}).to_string())", value.owned())),
            Type::Missing(_) => Some("None".into()),
            _ => value
                .display(None)
                .map(|text| format!("Some(({text}).to_string())")),
        };
        let Some(code) = code else {
            return unsupported(
                range.span(),
                format!("{} can't be an attribute", value.ty.js()),
            );
        };
        let code = self.closure("", &code);
        let _ = writeln!(out, "ui::dynamic_attribute(node, {quoted}, {code});");
        Ok(())
    }

    /// An event handler, as a closure.
    fn handler(&mut self, expression: &'a Expression<'a>, ty: &Type) -> Lowered<String> {
        if let Expression::Identifier(id) = expression.get_inner_expression()
            && let Some(Binding::Prop {
                name,
                ty: Type::Function(params, _),
            }) = self.binding(&id.name, id.span)?
        {
            // Read when the event happens, as in Svelte.
            let argument = match params.as_slice() {
                [] => "",
                [Type::Event] => "event",
                _ => return unsupported(id.span, "this function isn't an event handler"),
            };
            return Ok(self.closure("event", &format!("(this.{name})()({argument});")));
        }
        if let Expression::ArrowFunctionExpression(arrow) = expression.get_inner_expression() {
            return self.arrow_closure(arrow, ty);
        }
        let value = self.expression(expression, Some(ty))?;
        let value = Self::coerce(value, ty, expression.span())?;
        Ok(format!(
            "{{ let handler = {}; move |event| handler(event) }}",
            value.owned()
        ))
    }

    fn bind_directive(
        &mut self,
        element: &str,
        name: &str,
        range: &Range,
        attributes: &'a [Attribute],
        out: &mut String,
    ) -> Lowered<()> {
        let kind = attributes
            .iter()
            .find_map(|attribute| match &attribute.kind {
                AttributeKind::Attribute { name, value } if name == "type" => Some(match value {
                    AttributeValue::Parts(parts) => match parts.as_slice() {
                        [
                            Node {
                                kind: NodeKind::Text { data },
                                ..
                            },
                        ] => data.as_str(),
                        _ => "?",
                    },
                    _ => "?",
                }),
                _ => None,
            });
        let kind = kind.unwrap_or("text");
        let (function, expected) = match (element, name, kind) {
            ("input", "value", "text" | "search" | "email" | "password" | "tel" | "url") => {
                ("bind_value", Type::String)
            }
            ("input", "value", "number") => ("bind_number", Type::Number.maybe(Nullish::Null)),
            ("input", "checked", "checkbox") => ("bind_checked", Type::Boolean),
            _ => {
                return unsupported(
                    range.span(),
                    format!("`bind:{name}` isn't supported on this element"),
                );
            }
        };
        let expression = self.parse(range)?;
        let (place, ty) = self.kept(|this| this.bindable(expression))?;
        if ty != expected {
            let why = if function == "bind_number" {
                "an empty number input is `null`, so this must be declared as `number | null`"
                    .into()
            } else {
                format!("this must be {}", expected.js())
            };
            return unsupported(range.span(), why);
        }
        let get = self.closure("", &format!("{place}.get()"));
        let set = self.closure("value", &format!("{place}.set(value)"));
        let _ = writeln!(out, "ui::{function}(node, {get}, {set});");
        Ok(())
    }

    /// A component in a template.
    fn child(
        &mut self,
        span: Span,
        name: &str,
        attributes: &'a [Attribute],
        fragment: &'a Fragment,
        out: &mut String,
    ) -> Lowered<()> {
        let Some(Binding::Component(unit)) = self.binding(name, span)? else {
            return unsupported(span, format!("`{name}` isn't a component of this app"));
        };
        let mut given: Vec<(&str, String)> = Vec::new();
        let props = self.component_props(unit)?;
        for attribute in attributes {
            let AttributeKind::Attribute { name, value } = &attribute.kind else {
                return unsupported(attribute.span(), "this isn't supported on a component");
            };
            let Some(prop) = props
                .iter()
                .find(|prop| prop.name == *name && prop.ty != Type::Children)
            else {
                return unsupported(
                    attribute.span(),
                    format!("the component has no prop `{name}`"),
                );
            };
            let ty = optional_type(prop.ty.clone(), prop.optional);
            let span = attribute.span();
            let value = self.kept(|this| {
                let value = match value {
                    AttributeValue::Flag(_) => Value::atom("true", Type::Boolean),
                    AttributeValue::Parts(parts) => Value::atom(this.parts(parts)?, Type::String),
                    AttributeValue::Expression(node) => {
                        let NodeKind::ExpressionTag { expression } = &node.kind else {
                            return unsupported(node.span(), "this isn't supported here");
                        };
                        let expression = this.parse(expression)?;
                        return this.typed(expression, &ty);
                    }
                };
                Self::coerce(value, &ty, span)
            })?;
            given.push((
                name,
                format!("ui::prop({})", self.closure("", &value.owned())),
            ));
        }
        let mut fields = String::new();
        let has_content = !clean(&fragment.nodes, None).is_empty();
        for prop in &props {
            let value = if prop.ty == Type::Children {
                if !has_content && !prop.optional {
                    return unsupported(span, "this component needs content");
                }
                format!("Rc::new({})", self.block(Some(fragment)))
            } else if let Some((_, value)) = given.iter().find(|(name, _)| *name == prop.name) {
                value.clone()
            } else if prop.optional || matches!(prop.ty, Type::Maybe(_, Nullish::Undefined)) {
                "ui::prop(|| None)".into()
            } else {
                return unsupported(
                    span,
                    format!("this component needs the prop `{}`", prop.name),
                );
            };
            let field = if prop.ty == Type::Children {
                "children".into()
            } else {
                rust_name(&prop.name, span)?
            };
            let _ = write!(fields, "{field}: {value}, ");
        }
        if has_content && !props.iter().any(|prop| prop.ty == Type::Children) {
            return unsupported(span, "this component doesn't take content");
        }
        let name = &self.components[&unit];
        let _ = writeln!(out, "{name}::mount({name}Props {{ {fields} }}, at);");
        Ok(())
    }
}

/// The text of an attribute without expressions.
fn static_text(parts: &[Node]) -> Option<String> {
    parts
        .iter()
        .map(|part| match &part.kind {
            NodeKind::Text { data } => Some(data.as_str()),
            _ => None,
        })
        .collect()
}

/// A node after [`clean`].
enum Cleaned<'a> {
    Text(String),
    Node(&'a Node),
}

impl Cleaned<'_> {
    fn is_text(&self) -> bool {
        match self {
            Self::Text(_) => true,
            Self::Node(node) => matches!(node.kind, NodeKind::ExpressionTag { .. }),
        }
    }
}

/// Removes comments and whitespace as Svelte does (its `clean_nodes`): all of it at the ends,
/// and all but one space between a text and anything other than an `{expression}`.
fn clean<'a>(nodes: &'a [Node], parent: Option<&str>) -> Vec<Cleaned<'a>> {
    const SPACE: [char; 4] = [' ', '\t', '\r', '\n'];
    let mut out: Vec<Cleaned<'a>> = Vec::new();
    // What goes elsewhere, such as the title, doesn't count.
    let mut hoisted = Vec::new();
    for node in nodes {
        match &node.kind {
            NodeKind::Comment => {}
            NodeKind::SvelteHead { .. } => hoisted.push(Cleaned::Node(node)),
            NodeKind::Text { data } => out.push(Cleaned::Text(data.clone())),
            _ => out.push(Cleaned::Node(node)),
        }
    }
    let blank = |node: Option<&Cleaned<'_>>| matches!(node, Some(Cleaned::Text(text)) if text.trim_matches(SPACE).is_empty());
    while blank(out.first()) {
        out.remove(0);
    }
    while blank(out.last()) {
        out.pop();
    }
    if let Some(Cleaned::Text(text)) = out.first_mut() {
        *text = text.trim_start_matches(SPACE).to_string();
    }
    if let Some(Cleaned::Text(text)) = out.last_mut() {
        *text = text.trim_end_matches(SPACE).to_string();
    }
    for index in 0..out.len() {
        let ends_with_space =
            |node: &Cleaned<'_>| matches!(node, Cleaned::Text(text) if text.ends_with(SPACE));
        let is_expression = |node: Option<&Cleaned<'_>>| matches!(node, Some(Cleaned::Node(node)) if matches!(node.kind, NodeKind::ExpressionTag { .. }));
        let previous = index.checked_sub(1).map(|index| &out[index]);
        let after_space = previous.is_some_and(ends_with_space);
        let (after, before) = (is_expression(previous), is_expression(out.get(index + 1)));
        let Cleaned::Text(text) = &mut out[index] else {
            continue;
        };
        if !after && text.starts_with(SPACE) {
            let space = if after_space { "" } else { " " };
            *text = format!("{space}{}", text.trim_start_matches(SPACE));
        }
        if !before && text.ends_with(SPACE) {
            *text = format!("{} ", text.trim_end_matches(SPACE));
        }
    }
    let removable = parent.is_some_and(|parent| NO_WHITESPACE.contains(&parent));
    out.retain(|node| match node {
        Cleaned::Text(text) => !text.is_empty() && (!removable || text != " "),
        Cleaned::Node(_) => true,
    });
    hoisted.extend(out);
    hoisted
}

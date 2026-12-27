//! Class definitions (ECMA-262 §15.7).

use std::fmt::Write as _;

use oxc_ast::ast::{
    Class, ClassElement, Decorator, Expression, MethodDefinition, MethodDefinitionKind,
    ObjectMethodKind, PropertyKey as AstPropertyKey, UnaryOperator,
};
use oxc_span::GetSpan as _;
use oxc_syntax::node::NodeId;

use super::{Ex, Lowerer, Maker, expression::accessor_name, function::length, quote};
use crate::{
    analysis::{Capture, Storage, Type},
    declared::untyped_name,
    older_fields::function_name,
    statics::original_name,
};

/// Names of the variables a class definition's code uses.
struct Parts {
    constructor: String,
    prototype: String,
    /// The class its static fields are defined on: a decorator can have replaced the
    /// constructor.
    class: String,
    /// The `js::ClassDecoration`, if anything in the class is decorated.
    decoration: Option<String>,
    fields: String,
    methods: String,
    /// Code that runs once the class is complete: static fields and blocks.
    last: String,
}

/// What a decorator needs to know of the element it is applied to.
struct Element {
    /// The `js::ElementKind`.
    kind: &'static str,
    is_static: bool,
    is_private: bool,
}

impl<'a> Lowerer<'_, 'a> {
    /// The value that stands for a private name of a class.
    fn private_name_value(&self, it: &Class<'a>, id: usize) -> String {
        let info = &self.module.analysis.private_names[id];
        let text = if info.name.starts_with("accessor ") {
            "#accessor storage".to_owned()
        } else {
            format!("#{}", untyped_name(&info.name))
        };
        let method = it.body.body.iter().find_map(|element| match element {
            ClassElement::MethodDefinition(method)
                if method.key.is_private_identifier()
                    && method
                        .key
                        .private_name()
                        .is_some_and(|name| *name == *info.name) =>
            {
                Some(method)
            }
            _ => None,
        });
        match method {
            Some(method) => {
                let class = it
                    .id
                    .as_ref()
                    .map_or("anonymous", |id| original_name(&id.name));
                let receiver = if method.r#static {
                    format!("class {class}")
                } else {
                    format!("an instance of class {class}")
                };
                format!(
                    "js::PrivateName::method({}, {}).to_value()",
                    quote(&text),
                    quote(&receiver)
                )
            }
            None => format!("js::PrivateName::new({}).to_value()", quote(&text)),
        }
    }

    /// Notes the private names of a class that has no object, in case code uses them on what
    /// isn't an instance of it.
    fn note_private_names(&mut self, it: &Class<'a>) {
        let names = &self.module.analysis.class_private_names;
        for &id in names.get(&it.node_id.get()).into_iter().flatten() {
            let value = self.private_name_value(it, id);
            self.unused_private_names.push((id, value));
        }
    }

    pub(super) fn class_declaration(&mut self, it: &Class<'a>, out: &mut String) {
        let structs = &self.module.analysis.structs;
        if let Some(&(id, class)) = structs.by_class.get(&it.node_id.get()) {
            self.note_private_names(it);
            self.struct_class(it, id, class, out);
            return;
        }
        if structs.unused.contains_key(&it.node_id.get()) {
            self.note_private_names(it);
            return;
        }
        let Some(symbol) = it.id.as_ref().and_then(|id| id.symbol_id.get()) else {
            return;
        };
        let Some(variable) = self.variable(symbol) else {
            return;
        };
        let name = self.name(Capture::Symbol(symbol));
        if variable.storage == Storage::Shared && !variable.is_early {
            let _ = writeln!(out, "let {name} = js::Binding::uninitialized();");
        }
        let class = self.class(it, "js::key!(\"\")").code;
        let _ = if variable.storage == Storage::Local {
            let mutable = if self.module.scoping.symbol_is_mutated(symbol) {
                "mut "
            } else {
                ""
            };
            writeln!(out, "let {mutable}{name} = {class};")
        } else {
            // The block initialises the variable; its value is for class expressions.
            writeln!(out, "let _ = {class};")
        };
    }

    /// `ClassDefinitionEvaluation`, as a block. `key` is code for the name of a class without
    /// one.
    pub(super) fn class(&mut self, it: &Class<'a>, key: &str) -> Ex {
        let is_in_class = std::mem::replace(&mut self.is_in_class, true);
        let class = self.class_definition(it, key);
        self.is_in_class = is_in_class;
        class
    }

    fn class_definition(&mut self, it: &Class<'a>, key: &str) -> Ex {
        let mut out = "{ ".to_owned();
        let symbol = it.id.as_ref().and_then(|id| id.symbol_id.get());
        let binding = symbol.filter(|symbol| {
            self.variable(*symbol).is_some_and(|variable| {
                matches!(variable.storage, Storage::Shared | Storage::Static)
            })
        });
        if let Some(symbol) = binding
            && it.is_expression()
        {
            let name = self.name(Capture::Symbol(symbol));
            let _ = writeln!(out, "let {name} = js::Binding::uninitialized();");
        }
        // Evaluated before the class, and called once its elements are there.
        let class_decorators = if it.decorators.is_empty() {
            None
        } else {
            let name = self.unique("class_decorators");
            let decorators = self.decorators(&it.decorators);
            let _ = writeln!(out, "let {name} = {decorators};");
            Some(name)
        };
        let private_names = self
            .module
            .analysis
            .class_private_names
            .get(&it.node_id.get());
        for &id in private_names.into_iter().flatten() {
            let info = &self.module.analysis.private_names[id];
            let name = self.name(Capture::Private(id));
            let value = self.private_name_value(it, id);
            let _ = if info.is_static {
                writeln!(out, "{name}.initialize({value});")
            } else {
                writeln!(out, "let {name} = js::Binding::new({value});")
            };
        }
        let superclass = match &it.heritage {
            Some(heritage) => {
                let value = self.expression(&heritage.expression).owned();
                format!("Some({value})")
            }
            None => "None".to_owned(),
        };
        let key = match &it.id {
            Some(id) => format!("js::key!({})", quote(original_name(&id.name))),
            None => key.to_owned(),
        };
        let is_decorated = crate::analysis::is_decorated(it);
        let constructor = self.unique("constructor");
        let mut parts = Parts {
            class: if is_decorated {
                self.unique("class")
            } else {
                constructor.clone()
            },
            decoration: is_decorated.then(|| self.unique("decoration")),
            constructor,
            prototype: self.unique("prototype"),
            fields: self.unique("fields"),
            methods: self.unique("private_methods"),
            last: String::new(),
        };
        let constructor = it.body.body.iter().find_map(|element| match element {
            ClassElement::MethodDefinition(method)
                if method.kind.is_constructor() && method.value.body.is_some() =>
            {
                Some(&method.value)
            }
            _ => None,
        });
        let maker = constructor.filter(|function| {
            it.heritage.is_none() && !is_decorated && self.makes(function, Some(&it.body.body))
        });
        if let Some(function) = maker {
            self.makers.insert(function.node_id.get(), Maker::Class);
        }
        let code = match constructor {
            Some(function)
                if let Some(direct) = self.module.analysis.direct.get(&function.node_id.get()) =>
            {
                let id = function.node_id.get();
                self.direct_function(function, direct, Type::Any);
                self.direct_new_function(id, direct);
                let code = self.direct_object_code(id, direct, "call.this");
                format!("{}, [], |call| {code}", length(&function.params))
            }
            Some(function) => {
                let (frame, code) = self.function_code(function, it.heritage.is_some());
                let code = self.compiled_code(&code);
                let captures = self.captures(&self.module.analysis.frames[frame.0].captures);
                format!("{}, {captures}, {code}", length(&function.params))
            }
            None if it.heritage.is_some() => "0, [], js::default_derived_constructor".to_owned(),
            None => "0, [], js::default_constructor".to_owned(),
        };
        let create = if maker.is_some() {
            format!("maker_class_create(&{key}, {code})")
        } else {
            format!("class_create(&{key}, {superclass}, {code})?")
        };
        let _ = writeln!(
            out,
            "let ({}, {}) = js::{create};",
            parts.constructor, parts.prototype
        );
        if self.module.keeps_source {
            let name = &parts.constructor;
            let class = self.with_source(name.clone(), it.span);
            let _ = writeln!(out, "let {name} = {class};");
        }
        if let Some(decoration) = &parts.decoration {
            let _ = writeln!(
                out,
                "let mut {decoration} = js::ClassDecoration::new(&{}, &{})?;",
                parts.constructor, parts.prototype
            );
        }

        let mut elements = String::new();
        for element in &it.body.body {
            self.class_element(element, &it.body.body, &mut parts, &mut elements);
        }
        let has_fields = elements.contains(&format!("{}.push", parts.fields));
        let has_methods = elements.contains(&format!("{}.push", parts.methods));
        for (name, is_used) in [(&parts.fields, has_fields), (&parts.methods, has_methods)] {
            if is_used {
                let _ = writeln!(out, "let mut {name} = ::std::vec::Vec::new();");
            }
        }
        out.push_str(&elements);
        let list = |name: &str, is_used: bool| {
            if is_used {
                name.to_owned()
            } else {
                "::std::vec::Vec::new()".to_owned()
            }
        };
        if let Some(decoration) = &parts.decoration {
            let decorators = class_decorators.as_deref().unwrap_or("[]");
            let class_initializers = self.unique("class_initializers");
            let (constructor, class) = (&parts.constructor, &parts.class);
            let fields = list(&parts.fields, has_fields);
            let _ = write!(
                out,
                "{decoration}.apply()?;
                js::set_decorated_elements(&{constructor}, {fields}, &mut {decoration});
                let ({class}, {class_initializers}) = {decoration}.apply_to_class(&{key}, &{decorators})?;"
            );
            parts.last = format!(
                "{decoration}.initialize_static_methods(&{class})?; {} {class_initializers}.run(&{class})?;",
                parts.last
            );
        } else if has_fields || has_methods {
            let _ = writeln!(
                out,
                "js::set_class_elements(&{}, {}, {});",
                parts.constructor,
                list(&parts.fields, has_fields),
                list(&parts.methods, has_methods)
            );
        }
        if let Some(symbol) = binding {
            let name = self.name(Capture::Symbol(symbol));
            let _ = writeln!(out, "{name}.initialize((&{}).into());", parts.class);
        }
        out.push_str(&parts.last);
        let _ = write!(out, "js::Value::Object({}) }}", parts.class);
        Ex::value(out)
    }

    /// `DecoratorListEvaluation`: a `Vec<js::Callee>`.
    fn decorators(&mut self, decorators: &[Decorator<'a>]) -> String {
        let decorators: Vec<String> = decorators
            .iter()
            .map(|decorator| self.callee(&decorator.expression))
            .collect();
        format!("::std::vec![{}]", decorators.join(", "))
    }

    /// Evaluates an element's decorators, which come before its key. Gives the variable that
    /// holds them.
    fn element_decorators(
        &mut self,
        decorators: &[Decorator<'a>],
        out: &mut String,
    ) -> Option<String> {
        if decorators.is_empty() {
            return None;
        }
        let name = self.temporary("decorators");
        let decorators = self.decorators(decorators);
        let _ = writeln!(out, "let {name} = {decorators};");
        Some(name)
    }

    fn class_element(
        &mut self,
        element: &ClassElement<'a>,
        all: &[ClassElement<'a>],
        parts: &mut Parts,
        out: &mut String,
    ) {
        match element {
            ClassElement::StaticBlock(it) => {
                let frame = self.module.analysis.frame_of[&it.node_id.get()];
                let function = self.class_element_code(frame, Err(&it.body));
                let name = self.temporary("block");
                let _ = writeln!(
                    parts.last,
                    "{{ let {name} = {function}; js::make_method(&{name}, &{}); {name}.call(&(&{}).into(), &[])?; }}",
                    parts.constructor, parts.class
                );
            }
            ClassElement::MethodDefinition(it) => {
                // TypeScript's older decorators are compiled before this.
                if let Some(decorator) = it
                    .value
                    .params
                    .items
                    .iter()
                    .find_map(|item| item.decorators.first())
                {
                    self.unsupported(
                        decorator.span,
                        "parameters can only have decorators with \"experimentalDecorators\"",
                    );
                }
                if it.kind.is_constructor() || it.value.body.is_none() {
                    return;
                }
                self.method(it, all, parts, out);
            }
            ClassElement::PropertyDefinition(it) => {
                let decorators = self.element_decorators(&it.decorators, out);
                let is_used_later = it.r#static || decorators.is_some();
                let (key, name) = self.field_key(&it.key, is_used_later, out);
                let is_private = matches!(it.key, AstPropertyKey::PrivateIdentifier(_));
                let element = Element {
                    kind: "Field",
                    is_static: it.r#static,
                    is_private,
                };
                let decorated = Self::decorate(&element, &key, decorators, parts)
                    .map(|code| self.field_initializers(&code, out));
                let create = if is_private { "private" } else { "new" };
                let function = function_name(it).map(|it| format!("js::key!({})", quote(it)));
                let field = self.field(
                    create,
                    &key,
                    function.as_ref().unwrap_or(&name),
                    (it.node_id.get(), it.value.as_ref()),
                    it.r#static,
                    parts,
                );
                Self::add_field(&field, decorated.as_deref(), it.r#static, parts, out);
            }
            ClassElement::AccessorProperty(it) => {
                let decorators = self.element_decorators(&it.decorators, out);
                let storage = self.private_name(it.node_id.get());
                let is_used_later = decorators.is_some();
                let (key, name) = self.field_key(&it.key, is_used_later, out);
                let is_private = matches!(it.key, AstPropertyKey::PrivateIdentifier(_));
                if is_private {
                    let (getter, setter) = (self.temporary("getter"), self.temporary("setter"));
                    let element = format!(
                        "{{ let ({getter}, {setter}) = js::field_accessor(&{name}, {storage}); js::PrivateElement::Accessor({getter}.into(), {setter}.into()) }}"
                    );
                    Self::add_private_method(&key, &element, it.r#static, parts, out);
                } else {
                    let target = if it.r#static {
                        &parts.constructor
                    } else {
                        &parts.prototype
                    };
                    let _ = writeln!(
                        out,
                        "js::define_field_accessor(&{target}, &{key}, {storage})?;"
                    );
                }
                let element = Element {
                    kind: "Accessor",
                    is_static: it.r#static,
                    is_private,
                };
                let decorated = Self::decorate(&element, &key, decorators, parts)
                    .map(|code| self.field_initializers(&code, out));
                let field = self.field(
                    "private",
                    &storage,
                    &name,
                    (it.node_id.get(), it.value.as_ref()),
                    it.r#static,
                    parts,
                );
                Self::add_field(&field, decorated.as_deref(), it.r#static, parts, out);
            }
            ClassElement::TSIndexSignature(it) => {
                self.unsupported(
                    it.span(),
                    "this TypeScript syntax can't be compiled to Rust",
                );
            }
        }
    }

    /// Code that gives a decorated element's decorators to the class's decoration. `key` is
    /// code for its key, or a reference to its private name.
    fn decorate(
        element: &Element,
        key: &str,
        decorators: Option<String>,
        parts: &Parts,
    ) -> Option<String> {
        let decorators = decorators?;
        let decoration = parts.decoration.as_ref()?;
        let (add, key) = if element.is_private {
            ("private_element", key.to_owned())
        } else {
            ("element", format!("&{key}"))
        };
        Some(format!(
            "{decoration}.{add}(js::ElementKind::{}, {}, {key}, {decorators})",
            element.kind, element.is_static
        ))
    }

    /// Declares the variable with a decorated field's initialisers.
    fn field_initializers(&mut self, code: &str, out: &mut String) -> String {
        let name = self.unique("initializers");
        let _ = writeln!(out, "let {name} = {code};");
        name
    }

    /// A `js::FieldDefinition`, made by its function `create`. `key` is code for its key or
    /// private name, and `name` for the one an anonymous function gets.
    fn field(
        &mut self,
        create: &str,
        key: &str,
        name: &str,
        (node, value): (NodeId, Option<&Expression<'a>>),
        is_static: bool,
        parts: &Parts,
    ) -> String {
        if matches!(value.map(Expression::get_inner_expression), Some(Expression::ArrayExpression(it)) if it.elements.is_empty())
        {
            return format!("js::FieldDefinition::{create}({key}, None).empty_array()");
        }
        if let Some(value) = value.filter(|value| is_constant(value)) {
            let value = self.expression(value).owned();
            return format!("js::FieldDefinition::{create}({key}, None).constant({value})");
        }
        let initializer =
            self.initializer(value.map(|value| (node, value)), name, is_static, parts);
        format!("js::FieldDefinition::{create}({key}, {initializer})")
    }

    /// A field's initialiser: an `Option<js::Object>`.
    fn initializer(
        &mut self,
        value: Option<(NodeId, &Expression<'a>)>,
        key: &str,
        is_static: bool,
        parts: &Parts,
    ) -> String {
        let Some((node, value)) = value else {
            return "None".to_owned();
        };
        let frame = self.module.analysis.frame_of[&node];
        let function = self.class_element_code(frame, Ok((value, key)));
        let name = self.temporary("initializer");
        let home = if is_static {
            &parts.constructor
        } else {
            &parts.prototype
        };
        format!("Some({{ let {name} = {function}; js::make_method(&{name}, &{home}); {name} }})")
    }

    /// Defines a static field once the class is complete, or adds one for instances.
    fn add_field(
        field: &str,
        decorated: Option<&str>,
        is_static: bool,
        parts: &mut Parts,
        out: &mut String,
    ) {
        let decorated = decorated.map_or_else(String::new, |name| format!(".decorated(&{name})"));
        let _ = if is_static {
            writeln!(parts.last, "{field}{decorated}.define(&{})?;", parts.class)
        } else {
            writeln!(out, "{}.push({field}{decorated});", parts.fields)
        };
    }

    /// Adds a private method or accessor to the class or, later, its instances.
    fn add_private_method(
        name: &str,
        element: &str,
        is_static: bool,
        parts: &Parts,
        out: &mut String,
    ) {
        let _ = if let Some(decoration) = &parts.decoration {
            writeln!(
                out,
                "{decoration}.private_method({is_static}, {name}, {element});"
            )
        } else if is_static {
            writeln!(
                out,
                "js::private_method_or_accessor_add(&{}, {name}, {element})?;",
                parts.constructor
            )
        } else {
            writeln!(out, "{}.push(({name}.clone(), {element}));", parts.methods)
        };
    }

    /// A field's key, and code for the name of an anonymous function it holds. The key of a
    /// static field is evaluated now but used later.
    fn field_key(
        &mut self,
        key: &AstPropertyKey<'a>,
        is_used_later: bool,
        out: &mut String,
    ) -> (String, String) {
        if let AstPropertyKey::PrivateIdentifier(id) = key {
            let name = format!(
                "js::key!({})",
                quote(&format!("#{}", untyped_name(&id.name)))
            );
            return (self.private_name(id.node_id.get()), name);
        }
        if let Some(key) = Self::static_key(key) {
            return (key.clone(), key);
        }
        let mut code = self.key(key);
        if is_used_later {
            let name = self.unique("key");
            let _ = writeln!(out, "let {name} = {code};");
            code = name;
        }
        (code, "js::key!(\"\")".to_owned())
    }

    fn method(
        &mut self,
        it: &MethodDefinition<'a>,
        all: &[ClassElement<'a>],
        parts: &Parts,
        out: &mut String,
    ) {
        let target = if it.r#static {
            &parts.constructor
        } else {
            &parts.prototype
        };
        let kind = match it.kind {
            MethodDefinitionKind::Get => ObjectMethodKind::Get,
            MethodDefinitionKind::Set => ObjectMethodKind::Set,
            _ => ObjectMethodKind::Method,
        };
        let mut element = Element {
            kind: match it.kind {
                MethodDefinitionKind::Get => "Getter",
                MethodDefinitionKind::Set => "Setter",
                _ => "Method",
            },
            is_static: it.r#static,
            is_private: false,
        };
        let AstPropertyKey::PrivateIdentifier(id) = &it.key else {
            out.push_str("{ ");
            let decorators = self.element_decorators(&it.decorators, out);
            let define = match kind {
                ObjectMethodKind::Method => "define_method",
                ObjectMethodKind::Get => "define_getter",
                ObjectMethodKind::Set => "define_setter",
            };
            let key = self.key(&it.key);
            let name = self.temporary("key");
            let function = self.function(&it.value, &accessor_name(kind, &name), true);
            let decorate = Self::decorate(&element, &name, decorators, parts)
                .map_or_else(String::new, |code| format!("{code};"));
            let _ = writeln!(
                out,
                "let {name} = {key}; js::{define}(&{target}, &{name}, &{function}, false)?; {decorate} }}"
            );
            return;
        };
        element.is_private = true;
        let decorators = self.element_decorators(&it.decorators, out);
        let reference = self.private_name(id.node_id.get());
        if let Some(code) = Self::decorate(&element, &reference, decorators, parts) {
            let _ = writeln!(out, "{code};");
        }
        let private_name = self.private_name(id.node_id.get());
        let key = format!(
            "js::key!({})",
            quote(&format!("#{}", untyped_name(&id.name)))
        );
        let mut create = |method: &MethodDefinition<'a>, kind: ObjectMethodKind| {
            let function = self.function(&method.value, &accessor_name(kind, &key), true);
            let name = self.temporary("method");
            format!(
                "{{ let {name} = {function}; js::make_method(&{name}, &{target}); js::Value::Object({name}) }}"
            )
        };
        let element = if kind == ObjectMethodKind::Method {
            format!("js::PrivateElement::Method({})", create(it, kind))
        } else {
            let mut accessors = all.iter().filter_map(|element| match element {
                ClassElement::MethodDefinition(method)
                    if matches!(&method.key, AstPropertyKey::PrivateIdentifier(other)
                        if other.name == id.name) =>
                {
                    Some(&**method)
                }
                _ => None,
            });
            // The first of a getter and setter defines both.
            let first = accessors.next();
            if first.is_some_and(|first| first.span != it.span) {
                return;
            }
            let second = accessors.next();
            let mut find = |wanted: MethodDefinitionKind, kind| {
                [Some(it), second]
                    .into_iter()
                    .flatten()
                    .find(|method| method.kind == wanted)
                    .map_or_else(
                        || "js::Value::Undefined".to_owned(),
                        |method| create(method, kind),
                    )
            };
            let getter = find(MethodDefinitionKind::Get, ObjectMethodKind::Get);
            let setter = find(MethodDefinitionKind::Set, ObjectMethodKind::Set);
            format!("js::PrivateElement::Accessor({getter}, {setter})")
        };
        Self::add_private_method(&private_name, &element, it.r#static, parts, out);
    }
}

/// Whether an initialiser is a literal of a primitive, so its value can be made beforehand.
fn is_constant(value: &Expression<'_>) -> bool {
    match value.get_inner_expression() {
        Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::StringLiteral(_) => true,
        Expression::UnaryExpression(it) => {
            matches!(
                it.operator,
                UnaryOperator::UnaryNegation | UnaryOperator::Void
            ) && matches!(it.argument, Expression::NumericLiteral(_))
        }
        _ => false,
    }
}

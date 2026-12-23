//! Class definitions (ECMA-262 §15.7).

use std::fmt::Write as _;

use oxc_ast::ast::{
    Class, ClassElement, MethodDefinition, MethodDefinitionKind, ObjectMethodKind,
    PropertyKey as AstPropertyKey,
};
use oxc_span::GetSpan as _;

use super::{Ex, Lowerer, expression::accessor_name, function::length, quote};
use crate::analysis::{Capture, Storage};

/// Names of the variables a class definition's code uses.
struct Parts {
    constructor: String,
    prototype: String,
    fields: String,
    methods: String,
    /// Code that runs once the class is complete: static fields and blocks.
    last: String,
}

impl<'a> Lowerer<'_, 'a> {
    pub(super) fn class_declaration(&mut self, it: &Class<'a>, out: &mut String) {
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
        if let Some(decorator) = it.decorators.first() {
            return self.unsupported(decorator.span, "decorators can't be compiled to Rust yet");
        }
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
        let private_names = self
            .module
            .analysis
            .class_private_names
            .get(&it.node_id.get());
        for &id in private_names.into_iter().flatten() {
            let info = &self.module.analysis.private_names[id];
            let name = self.name(Capture::Private(id));
            let text = if info.name.starts_with("accessor ") {
                "#accessor storage".to_owned()
            } else {
                format!("#{}", info.name)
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
            let value = match method {
                Some(method) => {
                    let class = it.id.as_ref().map_or("anonymous", |id| id.name.as_str());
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
            };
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
            Some(id) => format!("js::key!({})", quote(&id.name)),
            None => key.to_owned(),
        };
        let mut parts = Parts {
            constructor: self.unique("constructor"),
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
        let code = match constructor {
            Some(function) => {
                let (frame, code) = self.function_code(function, it.heritage.is_some());
                let captures = self.captures(&self.module.analysis.frames[frame.0].captures);
                format!(
                    "{}, {captures}, |call| {{ {code} }}",
                    length(&function.params)
                )
            }
            None if it.heritage.is_some() => "0, [], js::default_derived_constructor".to_owned(),
            None => "0, [], js::default_constructor".to_owned(),
        };
        let _ = writeln!(
            out,
            "let ({}, {}) = js::class_create(&{key}, {superclass}, {code})?;",
            parts.constructor, parts.prototype
        );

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
        if has_fields || has_methods {
            let list = |name: &str, is_used: bool| {
                if is_used {
                    name.to_owned()
                } else {
                    "::std::vec::Vec::new()".to_owned()
                }
            };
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
            let _ = writeln!(out, "{name}.initialize((&{}).into());", parts.constructor);
        }
        out.push_str(&parts.last);
        let _ = write!(out, "js::Value::Object({}) }}", parts.constructor);
        Ex::value(out)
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
                let constructor = &parts.constructor;
                let _ = writeln!(
                    parts.last,
                    "{{ let {name} = {function}; js::make_method(&{name}, &{constructor}); {name}.call(&(&{constructor}).into(), &[])?; }}"
                );
            }
            ClassElement::MethodDefinition(it) => {
                if let Some(decorator) = it.decorators.first() {
                    self.unsupported(decorator.span, "decorators can't be compiled to Rust yet");
                }
                if it.kind.is_constructor() || it.value.body.is_none() {
                    return;
                }
                self.method(it, all, parts, out);
            }
            ClassElement::PropertyDefinition(it) => {
                if let Some(decorator) = it.decorators.first() {
                    self.unsupported(decorator.span, "decorators can't be compiled to Rust yet");
                }
                let target = if it.r#static {
                    parts.constructor.clone()
                } else {
                    parts.prototype.clone()
                };
                let (key, name) = self.field_key(&it.key, it.r#static, out);
                let initializer = match &it.value {
                    Some(value) => {
                        let frame = self.module.analysis.frame_of[&it.node_id.get()];
                        let function = self.class_element_code(frame, Ok((value, &name)));
                        let temporary = self.temporary("initializer");
                        format!(
                            "Some({{ let {temporary} = {function}; js::make_method(&{temporary}, &{target}); {temporary} }})"
                        )
                    }
                    None => "None".to_owned(),
                };
                let create = if matches!(it.key, AstPropertyKey::PrivateIdentifier(_)) {
                    "private"
                } else {
                    "new"
                };
                let field = format!("js::FieldDefinition::{create}({key}, {initializer})");
                let _ = if it.r#static {
                    writeln!(parts.last, "{field}.define(&{})?;", parts.constructor)
                } else {
                    writeln!(out, "{}.push({field});", parts.fields)
                };
            }
            ClassElement::AccessorProperty(it) => {
                let target = if it.r#static {
                    parts.constructor.clone()
                } else {
                    parts.prototype.clone()
                };
                let storage = self.private_name(it.node_id.get());
                let (key, name) = self.field_key(&it.key, false, out);
                if matches!(it.key, AstPropertyKey::PrivateIdentifier(_)) {
                    self.unsupported(it.span, "private accessors can't be compiled to Rust yet");
                    return;
                }
                let _ = writeln!(
                    out,
                    "js::define_field_accessor(&{target}, &{key}, &{storage})?;"
                );
                let initializer = match &it.value {
                    Some(value) => {
                        let frame = self.module.analysis.frame_of[&it.node_id.get()];
                        format!(
                            "Some({})",
                            self.class_element_code(frame, Ok((value, &name)))
                        )
                    }
                    None => "None".to_owned(),
                };
                let field = format!("js::FieldDefinition::private(&{storage}, {initializer})");
                let _ = if it.r#static {
                    writeln!(parts.last, "{field}.define(&{})?;", parts.constructor)
                } else {
                    writeln!(out, "{}.push({field});", parts.fields)
                };
            }
            ClassElement::TSIndexSignature(it) => {
                self.unsupported(
                    it.span(),
                    "this TypeScript syntax can't be compiled to Rust",
                );
            }
        }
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
            let name = format!("js::key!({})", quote(&format!("#{}", id.name)));
            return (format!("&{}", self.private_name(id.node_id.get())), name);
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
        let AstPropertyKey::PrivateIdentifier(id) = &it.key else {
            let define = match kind {
                ObjectMethodKind::Method => "define_method",
                ObjectMethodKind::Get => "define_getter",
                ObjectMethodKind::Set => "define_setter",
            };
            let key = self.key(&it.key);
            let name = self.temporary("key");
            let function = self.function(&it.value, &accessor_name(kind, &name), true);
            let _ = writeln!(
                out,
                "{{ let {name} = {key}; js::{define}(&{target}, &{name}, &{function}, false)?; }}"
            );
            return;
        };
        let private_name = self.private_name(id.node_id.get());
        let key = format!("js::key!({})", quote(&format!("#{}", id.name)));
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
        let _ = if it.r#static {
            writeln!(
                out,
                "js::private_method_or_accessor_add(&{target}, &{private_name}, {element})?;"
            )
        } else {
            writeln!(out, "{}.push(({private_name}, {element}));", parts.methods)
        };
    }
}

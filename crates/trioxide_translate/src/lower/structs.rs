//! Classes that are Rust structs, and their instances.

use std::fmt::Write as _;

use oxc_ast::ast::{
    ArrayExpression, BinaryExpression, BindingPattern, CallExpression, Class, ClassElement,
    ComputedMemberExpression, Expression, LogicalExpression, ObjectExpression, PropertyKey,
    StaticMemberExpression,
};
use oxc_syntax::{
    operator::{BinaryOperator, LogicalOperator},
    symbol::SymbolId,
};

use super::{Body, Ex, Lowerer, quote};
use crate::{
    analysis::{Capture, FrameId, Storage, Type},
    names::Names,
    structs::{InstanceType, ListMethod, Struct, StructId, properties, taken_apart},
};

/// Names that generated code or Rust's prelude gives a meaning.
const TAKEN: &[&str] = &["Self", "Box", "Option", "Result", "String", "Vec"];

/// The Rust names of a struct and what belongs to it.
#[derive(Debug)]
pub(super) struct StructNames {
    pub name: String,
    pub fields: Vec<String>,
    /// The function that makes an instance.
    pub new: String,
}

impl StructNames {
    /// Chooses names that aren't in `items` yet, and adds them.
    pub fn new(structure: &Struct, items: &mut Names) -> Self {
        let characters = structure.name.chars();
        let name: String = characters
            .filter(|character| character.is_alphanumeric())
            .collect();
        let starts_well = name.starts_with(char::is_alphabetic);
        let name = if !starts_well || TAKEN.contains(&&*name) {
            format!("Class{name}")
        } else {
            name
        };
        let mut fields = Names::default();
        // The collector's.
        fields.unique("header".to_owned());
        let names = structure.fields.iter();
        Self {
            name: items.unique(name),
            fields: names.map(|field| fields.variable(&field.name)).collect(),
            new: items.variable(&format!("{}_new", structure.name)),
        }
    }
}

/// How a member expression reads an instance's field.
pub(super) struct FieldAccess {
    /// The Rust name.
    pub name: String,
    /// The property, as a Rust string.
    pub key: String,
    pub object: InstanceType,
    pub ty: Type,
    pub is_link: bool,
}

impl FieldAccess {
    /// Reads the field of `object`, code that can be the receiver of a method.
    pub fn get(&self, object: &str) -> Ex {
        let receiver = if self.object.is_nullable {
            format!("{object}.reading({})?", self.key)
        } else {
            object.to_owned()
        };
        let code = format!("{receiver}.{}.get()", self.name);
        match self.ty {
            Type::Number => Ex::number(code).simple(),
            Type::Boolean => Ex::boolean(code).simple(),
            Type::Instance(ty) if !ty.is_nullable => Ex::instance(format!("{code}.known()"), ty),
            Type::Instance(ty) => Ex::instance(code, ty),
            _ => Ex::value(code),
        }
    }

    /// Assigns the field of `object`, code that can be used twice, as a statement.
    pub fn set(&self, object: &str, value: &Ex) -> String {
        let code = value.represented_as(self.stored());
        let link = if matches!(self.ty, Type::Instance(_)) {
            "link"
        } else {
            "link_value"
        };
        let assign = |receiver: &str, value: &str| {
            if self.is_link {
                format!("{receiver}.{link}(|it| &it.{}, {value});", self.name)
            } else {
                format!("{receiver}.{}.set({value});", self.name)
            }
        };
        if !self.object.is_nullable {
            return assign(object, &code);
        }
        // The value is evaluated before the object is checked.
        let receiver = format!("{object}.assigning({})?", self.key);
        format!("{{ let value = {code}; {} }}", assign(&receiver, "value"))
    }

    /// The type of what the field stores. It starts without an instance.
    fn stored(&self) -> Type {
        stored(self.ty)
    }
}

/// The type of what a field or shared variable stores, which can start without an instance.
pub(super) fn stored(ty: Type) -> Type {
    match ty {
        Type::Instance(ty) => Type::Instance(InstanceType {
            is_nullable: true,
            ..ty
        }),
        ty => ty,
    }
}

/// How a member expression names an element of a list.
pub(super) struct ElementAccess {
    pub list: InstanceType,
    pub element: InstanceType,
    /// The index, as an `f64`.
    pub index: String,
}

impl ElementAccess {
    /// Reads the element of `list`, code that can be the receiver of a method.
    fn get(&self, list: &str) -> Ex {
        let index = &self.index;
        let check = if self.list.is_nullable { "?" } else { "" };
        let element = InstanceType {
            is_nullable: true,
            ..self.element
        };
        Ex::instance(format!("{list}.at({index}){check}"), element)
    }

    /// Assigns the element, as a statement.
    pub fn set(&self, list: &str, value: &Ex) -> String {
        let index = &self.index;
        let check = if self.list.is_nullable { "?" } else { "" };
        let value = value.represented_as(stored(Type::Instance(self.element)));
        format!("{list}.set_at({index}, {value}){check};")
    }
}

impl<'a> Lowerer<'_, 'a> {
    /// Declares the kinds of lists and of objects that literals make.
    pub(super) fn literal_structs(&self) -> String {
        let mut out = self.object_structs();
        let all = self.module.analysis.structs.all.iter();
        for (list, names) in all.zip(&self.names.structs) {
            let Some(element) = list.element().filter(|_| list.module == self.place) else {
                continue;
            };
            let public = public(list);
            let (name, elements, new) = (&names.name, &names.fields[0], &names.new);
            let element = self.type_name(element.of);
            let is_cyclic = list.is_cyclic;
            let (header, header_value) = if is_cyclic {
                ("header: js::Header,", "header: js::Header::new(),")
            } else {
                ("", "")
            };
            // The collector follows the elements only if they can lead back to the list.
            let notes = if is_cyclic {
                format!(
                    "fn is_newer(&self, value: &js::Nullable<{element}>) -> bool {{ js::is_newer(self, value) }}
                    fn added(list: &js::Instance<Self>, is_newer: bool) {{ js::added(list, is_newer); }}"
                )
            } else {
                String::new()
            };
            let _ = write!(
                out,
                "\n{public}struct {name} {{ {header} {public}{elements}: js::Elements<{element}> }}

                impl js::List for {name} {{
                    type Element = {element};
                    fn elements(&self) -> &js::Elements<{element}> {{ &self.{elements} }}
                    {notes}
                }}

                {public}fn {new}<const N: usize>(elements: [js::Nullable<{element}>; N]) -> js::Instance<{name}> {{
                    js::Instance::new({name} {{ {header_value} {elements}: js::Elements::new(elements) }})
                }}\n"
            );
            if is_cyclic {
                let _ = write!(
                    out,
                    "\nimpl js::Cyclic for {name} {{
                        fn header(&self) -> &js::Header {{ &self.header }}
                        fn trace(&self, links: &mut js::Links<'_, '_>) {{ links.elements(&self.{elements}); }}
                    }}\n"
                );
            }
        }
        out
    }

    /// An array literal that is a list.
    pub(super) fn list_literal(&mut self, it: &ArrayExpression<'a>) -> Option<Ex> {
        let ty = *self.module.analysis.structs.types.get(&it.node_id.get())?;
        let element = self.structure(ty.of).0.element()?;
        let new = self.maker(ty.of);
        let elements = it.elements.iter();
        let elements: Vec<_> = elements.filter_map(|it| it.as_expression()).collect();
        let elements = self.list_values(&elements, element);
        Some(Ex::instance(format!("{new}([{elements}])"), ty))
    }

    /// Values for a list, in the representation that stores them.
    fn list_values(&mut self, values: &[&Expression<'a>], element: InstanceType) -> String {
        let stored = stored(Type::Instance(element));
        let values = self.operands(values);
        let values: Vec<String> = values.iter().map(|it| it.represented_as(stored)).collect();
        values.join(", ")
    }

    /// `list[index]`.
    pub(super) fn list_element(&mut self, it: &ComputedMemberExpression<'a>) -> Option<Ex> {
        let (mut list, element) = self.module.analysis.list(&it.object)?;
        list.is_nullable &= !it.optional;
        let mut object = self.object_of(&it.object, it.optional);
        self.keep(&mut object, &[&it.expression]);
        let index = self.expression(&it.expression).to_number();
        let access = ElementAccess {
            list,
            element,
            index,
        };
        Some(access.get(&object.operand()))
    }

    /// `list.length`.
    pub(super) fn list_length(&mut self, it: &StaticMemberExpression<'a>) -> Option<Ex> {
        self.module.analysis.list(&it.object)?;
        let object = self.object_of(&it.object, it.optional);
        let list = method_receiver(&object, &it.property.name);
        Some(Ex::number(format!("{list}.length()")).simple())
    }

    /// A call of a list's method.
    pub(super) fn list_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let (_, method) = self.module.analysis.list_call(it)?;
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let (_, element) = self.module.analysis.list(&member.object)?;
        let arguments = it.arguments.iter();
        let arguments: Vec<_> = arguments.filter_map(|it| it.as_expression()).collect();
        let mut object = self.object_of(&member.object, member.optional);
        self.keep(&mut object, &arguments);
        let list = method_receiver(&object, &member.property.name);
        let element = InstanceType {
            is_nullable: true,
            ..element
        };
        Some(match method {
            ListMethod::Push => {
                let values = self.list_values(&arguments, element);
                let push = if arguments.len() == 1 {
                    format!("push({values})")
                } else {
                    format!("push_all([{values}])")
                };
                Ex::number(format!("{list}.{push}?")).simple()
            }
            ListMethod::Pop => Ex::instance(format!("{list}.pop()"), element),
            ListMethod::Shift => Ex::instance(format!("{list}.shift()"), element),
        })
    }

    /// Finds the functions of the module whose `this` is an instance.
    pub(super) fn find_struct_frames(&mut self) {
        let analysis = &self.module.analysis;
        for (index, it) in analysis.structs.all.iter().enumerate() {
            if it.module == self.place {
                let frames = it.frames.iter();
                let frames = frames.map(|node| (analysis.frame_of[node], StructId(index)));
                self.struct_frames.extend(frames);
            }
        }
    }

    /// The path of a struct's type.
    fn type_name(&self, id: StructId) -> String {
        let (structure, names) = self.structure(id);
        if structure.module == self.place {
            return names.name.clone();
        }
        self.item(structure.module, &names.name)
    }

    /// The path of the function that makes an instance.
    pub(super) fn maker(&self, id: StructId) -> String {
        let (structure, names) = self.structure(id);
        self.item(structure.module, &names.new)
    }

    /// Declares the top-level variables that hold instances and functions use.
    pub(super) fn instance_variables(&self) -> String {
        let analysis = &self.module.analysis;
        let mut all: Vec<_> = analysis
            .structs
            .variables
            .iter()
            .filter(|(symbol, _)| {
                self.variable(**symbol)
                    .is_some_and(|variable| variable.storage == Storage::Static)
            })
            .map(|(symbol, ty)| {
                let name = self.name(Capture::Symbol(*symbol));
                (name, self.type_name(ty.of))
            })
            .collect();
        if all.is_empty() {
            return String::new();
        }
        all.sort_unstable();
        let mut out = "\njs::instance_environment! {".to_owned();
        for (name, of) in all {
            let _ = write!(out, "{name}: {of},");
        }
        out.push_str("}\n");
        out
    }

    /// The method of a binding that is called `name` for instances that can't be in a cycle.
    pub(super) fn holding(&self, ty: InstanceType, name: &str) -> String {
        let structure = self.structure(ty.of).0;
        let suffix = if structure.is_cyclic { "_cyclic" } else { "" };
        format!("{name}{suffix}::<{}>", self.type_name(ty.of))
    }

    /// Reads a variable that functions use and that holds instances.
    pub(super) fn read_instance(
        &self,
        name: &str,
        js_name: &str,
        storage: Storage,
        ty: InstanceType,
    ) -> Ex {
        let of = self.type_name(ty.of);
        let key = quote(js_name);
        let code = match (storage, ty.is_nullable) {
            (Storage::Static, true) => format!("{name}.with(js::InstanceVariable::get)"),
            (Storage::Static, false) => format!("{name}.with(|it| it.known({key}))?"),
            (_, true) => format!("{name}.instance::<{of}>()"),
            (_, false) => format!("{name}.known_instance::<{of}>({key})?"),
        };
        Ex::instance(code, ty)
    }

    /// Assigns or initialises such a variable, as a statement.
    pub(super) fn write_instance(
        &self,
        name: &str,
        storage: Storage,
        ty: InstanceType,
        value: &Ex,
    ) -> String {
        let value = value.represented_as(stored(Type::Instance(ty)));
        if storage == Storage::Static {
            format!("{{ let value = {value}; {name}.with(|it| it.set(value)); }}")
        } else {
            format!("{name}.{}({value});", self.holding(ty, "hold"))
        }
    }

    /// The class of `this` in a frame, if that is a struct's.
    pub(super) fn receiver_of(&self, frame: FrameId) -> Option<InstanceType> {
        self.struct_frames.get(&frame).map(|&of| InstanceType {
            of,
            is_nullable: false,
        })
    }

    fn structure(&self, id: StructId) -> (&'_ Struct, &'_ StructNames) {
        (
            &self.module.analysis.structs.all[id.0],
            &self.names.structs[id.0],
        )
    }

    /// The Rust type of values of type `ty`.
    pub(super) fn representation(&self, ty: Type) -> String {
        match ty {
            Type::Number => "f64".to_owned(),
            Type::Boolean => "bool".to_owned(),
            Type::Instance(ty) => {
                let wrapper = if ty.is_nullable {
                    "Nullable"
                } else {
                    "Instance"
                };
                format!("js::{wrapper}<{}>", self.type_name(ty.of))
            }
            Type::Any | Type::Unknown => "js::Value".to_owned(),
        }
    }

    /// The field `name` of the instance that `object` evaluates to.
    pub(super) fn instance_field(
        &self,
        object: &Expression<'a>,
        name: &str,
    ) -> Option<FieldAccess> {
        let (object, field) = self.module.analysis.struct_field(object, name)?;
        let (structure, names) = self.structure(object.of);
        let index = structure
            .fields
            .iter()
            .position(|other| std::ptr::eq(other, field))?;
        Some(FieldAccess {
            name: names.fields[index].clone(),
            key: quote(&field.name),
            object,
            ty: field.ty,
            is_link: field.is_link,
        })
    }

    /// Declares a struct, and gives the initial values of its fields too.
    fn declare_struct(&self, id: StructId) -> (String, String) {
        let (structure, names) = self.structure(id);
        let name = &names.name;
        let public = public(structure);
        let mut fields = String::new();
        let mut initial = String::new();
        let mut links = String::new();
        if structure.is_cyclic {
            fields.push_str("header: js::Header,");
            initial.push_str("header: js::Header::new(),");
        }
        for (field, rust) in structure.fields.iter().zip(&names.fields) {
            let ty = match field.ty {
                Type::Number | Type::Boolean => {
                    format!("::std::cell::Cell<{}>", self.representation(field.ty))
                }
                Type::Instance(ty) if field.is_link => {
                    let _ = write!(links, "links.link(&self.{rust});");
                    format!("js::Link<{}>", self.type_name(ty.of))
                }
                _ if field.is_link => {
                    let _ = write!(links, "links.value(&self.{rust});");
                    "js::ValueLink".to_owned()
                }
                ty => format!("js::Field<{}>", self.representation(stored(ty))),
            };
            let _ = write!(fields, "{public}{rust}: {ty},");
            let _ = write!(initial, "{rust}: ::std::default::Default::default(),");
        }
        let mut out = format!("\n{public}struct {name} {{ {fields} }}\n");
        if structure.is_cyclic {
            let _ = write!(
                out,
                "\nimpl js::Cyclic for {name} {{
                    fn header(&self) -> &js::Header {{ &self.header }}
                    fn trace(&self, links: &mut js::Links<'_, '_>) {{ {links} }}
                }}\n"
            );
        }
        (out, initial)
    }

    /// Declares the structs for objects that literals make.
    fn object_structs(&self) -> String {
        let mut out = String::new();
        for (index, structure) in self.module.analysis.structs.all.iter().enumerate() {
            if structure.module != self.place || structure.symbol.is_some() || structure.is_list {
                continue;
            }
            let id = StructId(index);
            let (declaration, initial) = self.declare_struct(id);
            let (names, public) = (&self.names.structs[index], public(structure));
            let (mut parameters, mut start) = (String::new(), String::new());
            for index in 0..structure.fields.len() {
                let access = self.field_access(id, index);
                let ty = access.stored();
                let _ = write!(parameters, "argument_{index}: {},", self.representation(ty));
                let argument = match ty {
                    Type::Instance(ty) => Ex::instance(format!("argument_{index}"), ty),
                    Type::Number => Ex::number(format!("argument_{index}")),
                    Type::Boolean => Ex::boolean(format!("argument_{index}")),
                    _ => Ex::value(format!("argument_{index}")),
                };
                let _ = writeln!(start, "{}", access.set("this", &argument));
            }
            let (name, new) = (&names.name, &names.new);
            let _ = write!(
                out,
                "{declaration}
                {public}fn {new}({parameters}) -> js::Instance<{name}> {{
                    let this = js::Instance::new({name} {{ {initial} }}); {start} this
                }}\n"
            );
        }
        out
    }

    /// The field of an instance that isn't nullish.
    fn field_access(&self, of: StructId, index: usize) -> FieldAccess {
        let (structure, names) = self.structure(of);
        let field = &structure.fields[index];
        FieldAccess {
            name: names.fields[index].clone(),
            key: quote(&field.name),
            object: InstanceType {
                of,
                is_nullable: false,
            },
            ty: field.ty,
            is_link: field.is_link,
        }
    }

    /// Declares the variables that a pattern gives fields of an instance, if `object` is one.
    pub(super) fn take_apart(
        &mut self,
        pattern: &BindingPattern<'a>,
        object: &Expression<'a>,
        out: &mut String,
    ) -> bool {
        let Type::Instance(ty) = self.type_of(object) else {
            return false;
        };
        let Some(taken) = taken_apart(pattern) else {
            return false;
        };
        let value = self.expression(object);
        let source = self.unique("source");
        let _ = writeln!(
            out,
            "let {source} = {};",
            value.represented_as(Type::Instance(ty))
        );
        if ty.is_nullable {
            let _ = writeln!(
                out,
                "if {source}.is_nullish() {{
                    js::require_object_coercible(&{source}.nullish(), {}, {})?;
                }}
                let {source} = {source}.known();",
                quote(&self.describe(object)),
                quote(taken[0].name)
            );
        }
        for it in taken {
            let fields = &self.structure(ty.of).0.fields;
            let Some(index) = fields.iter().position(|field| field.name == it.name) else {
                continue;
            };
            let access = self.field_access(ty.of, index);
            let mut value = access.get(&source);
            if let Some(default) = it.default {
                let key = format!("js::key!({})", quote(self.js_name(it.symbol)));
                value = match access.ty {
                    // Never `undefined`.
                    Type::Number | Type::Boolean => value,
                    Type::Instance(field) if !field.is_nullable => value,
                    Type::Instance(_) => self.instance_or(&value, default, &key, it.symbol),
                    _ => self.with_default(&value, default, &key),
                };
            }
            self.declare(it.symbol, &value, out);
        }
        true
    }

    /// An instance, or `default` if it is `undefined`, for a variable.
    fn instance_or(
        &mut self,
        value: &Ex,
        default: &Expression<'a>,
        key: &str,
        symbol: SymbolId,
    ) -> Ex {
        let variable = self.variable(symbol);
        let ty = match variable.map(|variable| variable.ty) {
            Some(ty @ Type::Instance(_)) => stored(ty),
            _ => return value.clone(),
        };
        let name = self.temporary("value");
        let default = self.named(default, key).represented_as(ty);
        Ex {
            ty,
            ..Ex::value(format!(
                "{{ let {name} = {}; if {name}.is_undefined() {{ {default} }} else {{ {name} }} }}",
                value.represented_as(ty)
            ))
        }
    }

    /// An object literal whose object is a struct.
    pub(super) fn object_literal(&mut self, it: &ObjectExpression<'a>) -> Option<Ex> {
        let ty = *self.module.analysis.structs.types.get(&it.node_id.get())?;
        let properties = properties(it)?;
        let fields = self.structure(ty.of).0.fields.iter();
        let positions: Vec<_> = fields
            .map(|field| properties.iter().position(|(name, _)| *name == field.name))
            .collect();
        let mut values = vec![String::new(); properties.len()];
        for (field, position) in positions.iter().enumerate() {
            if let Some(position) = *position {
                let stored = self.field_access(ty.of, field).stored();
                let (name, value) = properties[position];
                let key = format!("js::key!({})", quote(name));
                values[position] = self.named(value, &key).represented_as(stored);
            }
        }
        let is_in_order = positions
            .iter()
            .enumerate()
            .all(|(field, position)| *position == Some(field));
        let new = self.maker(ty.of);
        if is_in_order {
            return Some(Ex::instance(format!("{new}({})", values.join(", ")), ty));
        }
        // The values are evaluated in the literal's order.
        let mut code = "{ ".to_owned();
        let mut names = Vec::new();
        for (index, value) in values.into_iter().enumerate() {
            let name = self.temporary(&format!("value_{index}"));
            let _ = write!(code, "let {name} = {value}; ");
            names.push(name);
        }
        let arguments: Vec<_> = positions
            .iter()
            .map(|position| match position {
                Some(position) => &names[*position],
                None => "::std::default::Default::default()",
            })
            .collect();
        let _ = write!(code, "{new}({}) }}", arguments.join(", "));
        Some(Ex::instance(code, ty))
    }

    /// Lowers a class to a struct with functions for what the module calls of it. Nothing needs
    /// an object for the class.
    pub(super) fn struct_class(&mut self, it: &Class<'a>, id: StructId) {
        let analysis = &self.module.analysis;
        let structure = &analysis.structs.all[id.0];
        let names = &self.names.structs[id.0];
        let (name, new) = (names.name.clone(), names.new.clone());
        let (declaration, initial) = self.declare_struct(id);
        self.items.push_str(&declaration);

        let this = InstanceType {
            of: id,
            is_nullable: false,
        };
        let mut start = String::new();
        for element in &it.body.body {
            if let ClassElement::PropertyDefinition(property) = element
                && let Some(key) = match &property.key {
                    PropertyKey::StaticIdentifier(key) => Some(key.name.to_string()),
                    PropertyKey::PrivateIdentifier(key) => Some(format!("#{}", key.name)),
                    _ => None,
                }
                && let Some(initializer) = &property.value
                && let Some(index) = structure.fields.iter().position(|field| field.name == key)
            {
                let field = &structure.fields[index];
                let access = FieldAccess {
                    name: names.fields[index].clone(),
                    key: quote(&field.name),
                    object: this,
                    ty: field.ty,
                    is_link: field.is_link,
                };
                let frame = analysis.frame_of[&property.node_id.get()];
                let body = Body {
                    receiver: Some(Type::Instance(this)),
                    ..Body::PLAIN
                };
                let key = format!("js::key!({})", quote(&key));
                let shares_this = analysis.frames[frame.0].shared.contains(&Capture::This);
                let mut value = self.in_function(frame, body, |this| this.named(initializer, &key));
                if shares_this {
                    let binding = self.holding(this, "holding");
                    let ty = value.ty;
                    value = Ex {
                        ty,
                        ..Ex::value(format!(
                            "{{ let this = js::Binding::{binding}(js::Nullable::Object(this.clone())); {} }}",
                            value.represented_as(ty)
                        ))
                    };
                }
                let _ = writeln!(start, "{}", access.set("this", &value));
            }
        }
        let mut signature = Vec::new();
        for element in &it.body.body {
            let ClassElement::MethodDefinition(method) = element else {
                continue;
            };
            let function = method.value.node_id.get();
            let is_constructor = structure.constructor == Some(function);
            let Some(direct) = analysis.direct.get(&function) else {
                continue;
            };
            if !is_constructor && !structure.methods.contains(&function) {
                continue;
            }
            self.direct_function(&method.value, direct, Type::Instance(this));
            if is_constructor {
                let mut arguments = vec!["&this".to_owned()];
                for (index, parameter) in self.parameter_types(direct).into_iter().enumerate() {
                    signature.push(format!("argument_{index}: {parameter}"));
                    arguments.push(format!("argument_{index}"));
                }
                let _ = writeln!(
                    start,
                    "self::{}({})?;",
                    self.names.direct[self.place][&function],
                    arguments.join(", ")
                );
            }
        }
        let _ = write!(
            self.items,
            "\n{}fn {new}({}) -> js::Completion<js::Instance<{name}>> {{
                let this = js::Instance::new({name} {{ {initial} }}); {start} Ok(this)
            }}\n",
            public(structure),
            signature.join(", ")
        );
    }

    /// Whether `ToBoolean` of an expression has to be lowered in parts, because operands of
    /// `&&` and `||` in it are instances.
    pub(super) fn has_instance_operand(&self, expression: &Expression<'a>) -> bool {
        match expression {
            Expression::ParenthesizedExpression(it) => self.has_instance_operand(&it.expression),
            Expression::LogicalExpression(it) if it.operator != LogicalOperator::Coalesce => {
                [&it.left, &it.right].into_iter().any(|operand| {
                    matches!(self.type_of(operand), Type::Instance(_))
                        || self.has_instance_operand(operand)
                })
            }
            _ => false,
        }
    }

    /// `ToBoolean` of an expression's value.
    pub(super) fn condition(&mut self, expression: &Expression<'a>) -> String {
        if !self.has_instance_operand(expression) {
            return self.expression(expression).condition();
        }
        match expression {
            Expression::ParenthesizedExpression(it) => self.condition(&it.expression),
            Expression::LogicalExpression(it) => {
                let left = self.condition(&it.left);
                let right = self.condition(&it.right);
                let operator = match it.operator {
                    LogicalOperator::And => "&&",
                    _ => "||",
                };
                format!("(({left}) {operator} ({right}))")
            }
            expression => self.expression(expression).condition(),
        }
    }

    /// `&&`, `||` and `??` whose left operand is an instance.
    pub(super) fn logical_instance(
        &mut self,
        it: &LogicalExpression<'a>,
        whole: Type,
    ) -> Option<Ex> {
        let Type::Instance(left_ty) = self.type_of(&it.left) else {
            return None;
        };
        let nullable = InstanceType {
            is_nullable: true,
            ..left_ty
        };
        let left = self.expression(&it.left);
        let left = left.represented_as(Type::Instance(nullable));
        let right = self.expression(&it.right);
        // What only one side can be is `whole`, unless the other has no part in it.
        let ty = match whole {
            Type::Instance(_) => whole,
            _ => Type::Any,
        };
        let name = self.temporary("left");
        let right = right.represented_as(ty);
        let bound = Ex::instance(name.clone(), nullable);
        let code = if it.operator == LogicalOperator::And {
            let nullish = match ty {
                Type::Instance(ty) if !ty.is_nullable => "unreachable!()".to_owned(),
                Type::Instance(_) => name.clone(),
                _ => format!("{name}.nullish()"),
            };
            format!("if {name}.is_object() {{ {right} }} else {{ {nullish} }}")
        } else {
            let object = match ty {
                Type::Instance(ty) if !ty.is_nullable => format!("{name}.known()"),
                _ => bound.owned(),
            };
            format!("if {name}.is_object() {{ {object} }} else {{ {right} }}")
        };
        Some(Ex {
            ty,
            ..Ex::value(format!("{{ let {name} = {left}; {code} }}"))
        })
    }

    /// `===` and the like between instances, or of one with `null` or `undefined`.
    pub(super) fn compare_instances(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        let types = [self.type_of(&it.left), self.type_of(&it.right)];
        let of = types.iter().find_map(|ty| match ty {
            Type::Instance(ty) => Some(ty.of),
            _ => None,
        })?;
        let (is_strict, is_negated) = match it.operator {
            BinaryOperator::StrictEquality => (true, false),
            BinaryOperator::StrictInequality => (true, true),
            BinaryOperator::Equality => (false, false),
            BinaryOperator::Inequality => (false, true),
            _ => return None,
        };
        let not = if is_negated { "!" } else { "" };
        let operands = self.operands(&[&it.left, &it.right]);
        let [left, right] = &operands[..] else {
            return None;
        };
        if let Type::Instance(ty) = left.ty
            && ty.is_nullable
        {
            let test = match (&*right.code, is_strict) {
                ("js::Value::Undefined", true) => Some("is_undefined"),
                ("js::Value::Null", true) => Some("is_null"),
                ("js::Value::Undefined" | "js::Value::Null", false) => Some("is_nullish"),
                _ => None,
            };
            if let Some(test) = test {
                return Some(Ex::boolean(format!("{not}{}.{test}()", left.operand())));
            }
        }
        let nullable = Type::Instance(InstanceType {
            of,
            is_nullable: true,
        });
        // Instances are compared by reference where neither can be nullish.
        let (ty, is_plain) = match (left.ty, right.ty) {
            (Type::Instance(a), Type::Instance(b)) if a.is_nullable == b.is_nullable => {
                (left.ty, true)
            }
            _ => (nullable, false),
        };
        let reference = |operand: &Ex| {
            if is_plain {
                operand.by_ref()
            } else {
                format!("&{}", operand.represented_as(ty))
            }
        };
        let (left, right) = (reference(left), reference(right));
        let is_nullable = !matches!(ty, Type::Instance(ty) if !ty.is_nullable);
        Some(if is_strict || !is_nullable {
            let operator = if is_negated { "!=" } else { "==" };
            Ex::boolean(format!("({left}) {operator} ({right})"))
        } else {
            Ex::boolean(format!("{not}({left}).is_loosely_equal({right})"))
        })
    }
}

/// The visibility of a struct and its fields.
fn public(structure: &Struct) -> &'static str {
    if structure.is_shared { "pub " } else { "" }
}

/// The object of a method call on a list, as code that can be the receiver in Rust.
fn method_receiver(object: &Ex, name: &str) -> String {
    match object.ty {
        Type::Instance(ty) if ty.is_nullable => receiver(object, name),
        _ => object.operand(),
    }
}

/// The object of a method call on an instance, as a reference to it.
pub(super) fn receiver(object: &Ex, name: &str) -> String {
    match object.ty {
        Type::Instance(ty) if ty.is_nullable => {
            format!("{}.reading({})?", object.operand(), quote(name))
        }
        _ => object.by_ref(),
    }
}

impl Ex {
    /// An owned instance.
    pub(super) fn instance(code: impl Into<String>, ty: InstanceType) -> Self {
        Self {
            ty: Type::Instance(ty),
            ..Self::value(code)
        }
    }

    /// As an owned instance of type `ty`.
    pub(super) fn as_instance(&self, ty: InstanceType) -> String {
        match self.ty {
            Type::Instance(own) if own.is_nullable == ty.is_nullable => self.owned(),
            Type::Instance(own) if ty.is_nullable => {
                debug_assert!(!own.is_nullable);
                format!("js::Nullable::Object({})", self.owned())
            }
            Type::Instance(_) => format!("{}.known()", self.owned()),
            _ => match &*self.code {
                "js::Value::Undefined" => "js::Nullable::Undefined".to_owned(),
                "js::Value::Null" => "js::Nullable::Null".to_owned(),
                _ => format!("js::Nullable::from_nullish({})", self.by_ref()),
            },
        }
    }
}

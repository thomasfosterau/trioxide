//! `JSON.stringify` of instances, and `JSON.parse` that makes them.

use std::fmt::Write as _;

use oxc_ast::ast::CallExpression;

use super::{
    Ex, Lowerer, quote,
    structs::{VARIANT, numbers, stored_element},
};
use crate::{
    analysis::Type,
    declared::{Declared, DeclaredPrimitive, DeclaredShape, json_parse},
    structs::{
        Boxing, Form, InstanceType, Parsed, Primitive, StructId, json_stringify, property_name,
        structured_clone,
    },
};

impl<'a> Lowerer<'_, 'a> {
    /// Has `JSON.stringify` write instances of a struct with properties.
    pub(super) fn write_json(&self, id: StructId) -> String {
        let converted = self.convert_to_json(id);
        let name = self.type_name(id);
        if self.is_always_converted(id) {
            // Nothing else may know how to write what the fields hold.
            return format!(
                "\nimpl js::ToJsonStruct for {name} {{
                    fn write_instance(&self, _: &mut js::JsonWriter) -> js::Completion<()> {{
                        unreachable!(\"`toJSON` says what to write\")
                    }}
                    {converted}
                }}\n"
            );
        }
        let properties = self.each_field(id, |name, field| {
            let (key, label) = (quote(name), quote(&format!(",\"{name}\":")));
            format!("out.property(start, {key}, {label}, &{field})?; ")
        });
        let mut fields = self.structure(id).0.fields.iter();
        let depth = if fields.any(|field| field.is_nested) {
            "let _depth = js::Depth::enter()?;"
        } else {
            ""
        };
        format!(
            "\nimpl js::ToJsonStruct for {name} {{
                fn write_instance(&self, out: &mut js::JsonWriter) -> js::Completion<()> {{
                    {depth} let start = out.open(); {properties} out.close(start); Ok(())
                }}
                {converted}
            }}\n"
        )
    }

    /// Has `JSON.stringify` write tuples as arrays.
    pub(super) fn write_tuple(&self, id: StructId) -> String {
        let name = self.type_name(id);
        let elements = self.each_element(id, |index, field| {
            format!("out.element({index}, &{field})?; ")
        });
        let mut fields = self.structure(id).0.fields.iter();
        let depth = if fields.any(|field| field.is_nested) {
            "let _depth = js::Depth::enter()?;"
        } else {
            ""
        };
        format!(
            "\nimpl js::ToJsonStruct for {name} {{
                fn write_instance(&self, out: &mut js::JsonWriter) -> js::Completion<()> {{
                    {depth} let start = out.open_array(); {elements} out.close_array(start); Ok(())
                }}
            }}\n"
        )
    }

    /// Has tuples be copied to arrays.
    pub(super) fn copy_tuple(&self, id: StructId) -> String {
        let name = self.type_name(id);
        let elements = self.each_element(id, |index, field| {
            format!(
                "object.literal_property(js::PropertyKey::Index({index}), copies.copy(&{field})); "
            )
        });
        format!(
            "\nimpl js::CopyStruct for {name} {{
                fn empty(&self) -> js::Object {{ js::create_array_from_list([]) }}
                fn fill(&self, object: &js::Object, copies: &mut js::Copies) {{ {elements} }}
            }}\n"
        )
    }

    /// Code for each element of a tuple, in their order. `code` gets the index and the value.
    fn each_element(&self, id: StructId, code: impl Fn(usize, &str) -> String) -> String {
        let fields = &self.structure(id).0.fields;
        let index = |field: usize| property_name(&fields[field].name).parse::<usize>().ok();
        let mut order: Vec<(usize, usize)> = (0..fields.len())
            .filter_map(|field| Some((index(field)?, field)))
            .collect();
        order.sort_unstable();
        let each = order
            .into_iter()
            .map(|(index, field)| code(index, &self.field_access(id, field).stored_value()));
        each.collect()
    }

    /// Whether all instances of a struct have a `toJSON`. What that returns has none.
    fn is_always_converted(&self, id: StructId) -> bool {
        let structure = self.structure(id).0;
        let Some((call, _)) = structure.json_call else {
            return false;
        };
        let targets = self.module.analysis.dispatches.get(&call);
        let mut made = structure.classes.iter().enumerate();
        targets.is_some_and(|targets| {
            !structure.is_family()
                || made.all(|(class, it)| {
                    !it.is_constructed || targets.iter().any(|(all, _)| all.contains(&class))
                })
        })
    }

    /// Has `JSON.stringify` write what the `toJSON` methods of a struct's classes return.
    fn convert_to_json(&self, id: StructId) -> String {
        let structure = self.structure(id).0;
        let is_family = structure.is_family();
        let Some((call, _)) = structure.json_call else {
            return String::new();
        };
        let targets = self.module.analysis.dispatches.get(&call).into_iter();
        let mut arms = String::new();
        for (classes, target) in targets.flatten() {
            let analysis = &self.graph.0[target.module].analysis;
            let Some(function) = analysis.direct.get(&target.function) else {
                continue;
            };
            let place = (target.module, target.function);
            let path = self.item(place.0, &self.names.direct[place.0][&place.1]);
            let result = self.called_result(call, place, function, &path, &["this".to_owned()]);
            let write = format!("out.converted(&{})", result.represented_as(result.ty));
            if !is_family {
                arms = write;
                break;
            }
            let _ = write!(arms, "{} => {write},", numbers(classes));
        }
        if is_family {
            arms = format!("match this.class {{ {arms} _ => this.write_instance(out) }}");
        }
        format!(
            "fn write_converted(this: &js::Instance<Self>, out: &mut js::JsonWriter) -> js::Completion<()> {{
                {arms}
            }}"
        )
    }

    /// Has instances of a struct with properties be copied to objects.
    pub(super) fn copy_object(&self, id: StructId) -> String {
        let properties = self.each_field(id, |name, field| {
            let name = quote(name);
            format!("object.copied_property(js::key!({name}), copies.copy(&{field})); ")
        });
        let name = self.type_name(id);
        let classes = &self.structure(id).0.classes;
        let empty = match &classes[..] {
            [] => String::new(),
            [class] => format!("js::Copies::instance_of({})", quote(&class.name)),
            classes => {
                let arms = classes.iter().enumerate().map(|(index, class)| {
                    format!(
                        "{index} => js::Copies::instance_of({}),",
                        quote(&class.name)
                    )
                });
                let arms: String = arms.collect();
                format!("match self.class {{ {arms} _ => unreachable!() }}")
            }
        };
        let empty = if empty.is_empty() {
            empty
        } else {
            format!("fn empty(&self) -> js::Object {{ {empty} }}")
        };
        let (boxed, whole) = match &self.structure(id).0.boxing {
            Some(boxing) => (
                self.box_struct(id, boxing),
                "fn whole(instance: &js::Instance<Self>) -> Option<js::Value> { Some(instance.boxed()) }",
            ),
            None => (String::new(), ""),
        };
        format!(
            "\nimpl js::CopyStruct for {name} {{
                {empty}
                {whole}
                fn fill(&self, object: &js::Object, copies: &mut js::Copies) {{ {properties} }}
            }}\n{boxed}"
        )
    }

    /// Has the objects for instances that are errors get what `Error` gives them.
    fn error_part(&self, id: StructId) -> String {
        let structure = self.structure(id).0;
        let Some(message) = structure.message().filter(|_| structure.is_error()) else {
            return String::new();
        };
        let classes = 0..structure.classes.len();
        let classes = classes.filter(|class| structure.is_error_class(*class));
        let classes: Vec<String> = classes.map(|class| class.to_string()).collect();
        let message = self.field_access(id, message).name;
        format!(
            "fn error(&self) -> Option<js::ShownError<'_>> {{
                matches!(self.class, {}).then(|| js::ShownError {{
                    part: &self.error,
                    message: self.{message}.get().known_string(),
                }})
            }}
            fn set_message(&self, message: js::JsString) {{ self.{message}.set(message.into()); }}",
            classes.join(" | ")
        )
    }

    /// Has instances of a class be put in objects.
    fn box_struct(&self, id: StructId, boxing: &Boxing) -> String {
        let structure = self.structure(id).0;
        let classes = structure.classes.iter().map(|class| {
            let extends = match (class.parent, class.native) {
                (_, Some(native)) => format!("Error({})", quote(native)),
                (Some(parent), None) => format!("Class({parent})"),
                (None, None) => "Nothing".to_owned(),
            };
            format!(
                "js::BoxedClass {{ name: {}, extends: js::Parent::{extends} }},",
                quote(&class.name)
            )
        });
        let classes: String = classes.collect();
        let class = if structure.is_family() {
            "fn class(&self) -> usize { self.class as usize }"
        } else {
            ""
        };
        let error = self.error_part(id);
        let (name, is_fixed) = (self.type_name(id), boxing.is_fixed);
        format!(
            "\nimpl js::BoxStruct for {name} {{
                const CLASSES: &'static [js::BoxedClass] = &[{classes}];
                const IS_FIXED: bool = {is_fixed};
                {class}
                fn carrier(&self) -> &js::Carrier {{ &self.carrier }}
                {error}
            }}\n"
        )
    }

    /// `JSON.stringify(value)`, if `value` is an instance.
    pub(super) fn stringify(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let ty = self.module.analysis.stringified(it)?;
        let nullable = InstanceType {
            is_nullable: true,
            ..ty
        };
        let (value, gap) = json_stringify(it)?;
        let value = self.expression(value).as_instance(nullable);
        let code = format!("js::json_stringify(&{value}, {})?", quote(&gap));
        Some(if self.module.analysis.may_omit(ty) {
            Ex::optional(Type::OptionalString, code)
        } else {
            Ex::string(format!("{code}.known_string()"))
        })
    }

    /// `structuredClone(value)`, if `value` is a list or object of a kind that has typed copies.
    pub(super) fn clone_value(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let (id, value) = structured_clone(it)?;
        if self.symbol(id).is_some() {
            return None;
        }
        let ty = *self.module.analysis.structs.types.get(&value.node_id())?;
        if !self.structure(ty.of).0.is_cloned {
            return None;
        }
        let value = self.expression(value).as_instance(ty);
        Some(Ex::instance(format!("js::typed_clone(&{value})"), ty))
    }

    /// Has `structuredClone` copy instances of a struct that literals make.
    pub(super) fn clone_struct(&self, id: StructId) -> String {
        let (structure, names) = self.structure(id);
        let name = &names.name;
        let copy = match structure.form {
            Form::List => "js::clone_list(self, clones)".to_owned(),
            Form::Map | Form::Set | Form::Record => "js::clone_collection(self, clones)".to_owned(),
            _ if structure.variants.is_empty() => self.cloned_object(id, None, &names.new),
            _ => {
                let variants = names.variants.iter().enumerate();
                let arms = variants.map(|(index, it)| {
                    let copy = self.cloned_object(id, Some(index), &it.new);
                    format!("{}::{} {{ .. }} => {copy},", names.kinds, it.name)
                });
                let arms: String = arms.collect();
                format!("match &self.{VARIANT} {{ {arms} }}")
            }
        };
        format!(
            "\nimpl js::CloneStruct for {name} {{
                fn clone_instance(&self, clones: &mut js::Clones) -> js::Instance<Self> {{ {copy} }}
            }}\n"
        )
    }

    /// Code that calls the function which makes such an object with copies of what `self` holds.
    fn cloned_object(&self, id: StructId, variant: Option<usize>, new: &str) -> String {
        let fields = self.given_fields(id, variant).into_iter();
        let values = fields.map(|index| {
            let value = self.field_access(id, index).given_value();
            format!("js::TypedClone::typed_clone(&{value}, clones)")
        });
        format!("self::{new}({})", values.collect::<Vec<_>>().join(", "))
    }

    /// `JSON.parse(text)`, if the program declares that it returns something that is a struct.
    pub(super) fn parse(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let node = it.node_id.get();
        let structs = &self.module.analysis.structs;
        let ty = match structs.types.get(&node) {
            Some(ty) => Type::Instance(*ty),
            None => *structs.mixed.get(&node)?,
        };
        let (text, declared) = json_parse(it)?;
        let parsed = structs.parsed.get(&node)?;
        let functions = self.shared_parts(&declared, parsed);
        let read = self.read_part(&declared, parsed);
        let output = self.representation(ty);
        let value = read.represented_as(ty);
        let text = self.expression(text);
        let text = match text.ty {
            Type::String => text.string_ref(),
            _ => format!("&{}", text.converted("to_string")),
        };
        let code = format!(
            "{{
                struct Read;
                impl js::JsonRead for Read {{
                    type Output = {output};
                    fn read(json: &mut impl js::JsonSource) -> js::Completion<{output}> {{
                        Ok({value})
                    }}
                }}
                {functions}
                js::json_parse::<Read>({text})?
            }}"
        );
        Some(match ty {
            Type::Instance(ty) => Ex::instance(code, ty),
            ty => Ex::of(ty, code),
        })
    }

    /// Functions that read the arrays and objects that a type has in several places.
    fn shared_parts(&self, declared: &Declared<'a>, parsed: &Parsed) -> String {
        let mut functions = String::new();
        for part in declared.parts() {
            let Some(number) = part.number().filter(|it| parsed.shared.contains(it)) else {
                continue;
            };
            let Some(of) = parsed.structs[number] else {
                continue;
            };
            let ty = InstanceType {
                of,
                is_nullable: false,
            };
            let output = self.representation(Type::Instance(ty));
            let value = self.read_new(part, parsed).as_instance(ty);
            let _ = write!(
                functions,
                "fn part_{number}(json: &mut impl js::JsonSource) -> js::Completion<{output}> {{
                    Ok({value})
                }}\n"
            );
        }
        functions
    }

    /// Code that reads a value of the type `part` from `json`.
    fn read_part(&self, part: &Declared<'a>, parsed: &Parsed) -> Ex {
        let value = match &part.shape {
            DeclaredShape::Any => return Ex::value("json.value()?"),
            DeclaredShape::Primitive(it) => read_primitive(*it),
            DeclaredShape::Union(primitives, held) => {
                let Some(id) = held.place().and_then(|it| parsed.structs[it]) else {
                    return Ex::value("json.value()?");
                };
                self.read_union(id, primitives, held, parsed)
            }
            DeclaredShape::Array(number, _)
            | DeclaredShape::Object(number, _)
            | DeclaredShape::Same(number) => match parsed.structs[*number] {
                Some(of) if parsed.shared.contains(number) => {
                    let ty = InstanceType {
                        of,
                        is_nullable: false,
                    };
                    Ex::instance(format!("part_{number}(json)?"), ty)
                }
                Some(_) => self.read_new(part, parsed),
                None => return Ex::value("json.value()?"),
            },
        };
        if !part.is_nullable {
            return value;
        }
        let (null, ty) = match value.ty {
            Type::Instance(ty) => {
                let ty = InstanceType {
                    is_nullable: true,
                    ..ty
                };
                ("js::Nullable::NULL", Type::Instance(ty))
            }
            Type::Mixed(_) => ("js::Mixed::Null", value.ty),
            _ => ("js::Value::Null", Type::Any),
        };
        let value = value.represented_as(ty);
        Ex {
            ty,
            ..Ex::value(format!("if json.is_null() {{ {null} }} else {{ {value} }}"))
        }
    }

    /// Code that reads any of these types, or an array or object that is an instance of `id`.
    fn read_union(
        &self,
        id: StructId,
        primitives: &[DeclaredPrimitive],
        held: &Declared<'a>,
        parsed: &Parsed,
    ) -> Ex {
        let is_list = self.structure(id).0.element().is_some();
        let mut arms = String::new();
        let mut names = Vec::new();
        for primitive in primitives {
            let (kind, name, value) = match primitive {
                DeclaredPrimitive::Any(it) => {
                    let (kind, name) = match it {
                        Primitive::Number => ("Number", "a number"),
                        Primitive::Boolean => ("Boolean", "a boolean"),
                        Primitive::String => ("Text", "a string"),
                    };
                    (kind, name, read_primitive(*it))
                }
                DeclaredPrimitive::Only(true) => {
                    ("Boolean", "true", Ex::boolean("json.only(true, EXPECTED)?"))
                }
                DeclaredPrimitive::Only(false) => (
                    "Boolean",
                    "false",
                    Ex::boolean("json.only(false, EXPECTED)?"),
                ),
            };
            names.push(name);
            let value = value.as_mixed();
            let _ = write!(arms, "js::JsonKind::{kind} => {value}, ");
        }
        let (kind, name) = if is_list {
            ("Array", "an array")
        } else {
            ("Object", "an object")
        };
        let value = self.read_part(held, parsed).as_mixed();
        let _ = write!(arms, "js::JsonKind::{kind} => {value}, ");
        let expected = quote(&format!("{} or {name}", names.join(", ")));
        let code = format!(
            "{{
                const EXPECTED: &str = {expected};
                match json.kind() {{ {arms} _ => json.expected(EXPECTED)?, }}
            }}"
        );
        Ex::of(Type::Mixed(id), code)
    }

    /// Code that reads an array or object that is an instance.
    fn read_new(&self, part: &Declared<'a>, parsed: &Parsed) -> Ex {
        match &part.shape {
            DeclaredShape::Array(number, element) if let Some(of) = parsed.structs[*number] => {
                let list = InstanceType {
                    of,
                    is_nullable: false,
                };
                let element = self.read_part(element, parsed);
                let stored = self.element_type(list).map(stored_element);
                let element = element.represented_as(stored.unwrap_or(Type::Any));
                let name = self.type_name(of);
                let code = format!("js::json_list::<{name}>(json.array(|json| Ok({element}))?)");
                Ex::instance(code, list)
            }
            DeclaredShape::Object(number, properties) if let Some(id) = parsed.structs[*number] => {
                self.read_object(id, *number, properties, parsed)
            }
            _ => Ex::value("json.value()?"),
        }
    }

    /// Code that reads an object with these properties.
    fn read_object(
        &self,
        id: StructId,
        number: usize,
        properties: &[(&'a str, Declared<'a>)],
        parsed: &Parsed,
    ) -> Ex {
        let (mut start, mut reads, mut values) = (String::new(), String::new(), Vec::new());
        for (index, field) in self.field_names(id).into_iter().enumerate() {
            let Some((name, part)) = properties.iter().find(|(name, _)| *name == field) else {
                values.push("::std::default::Default::default()".to_owned());
                continue;
            };
            let mut doubted = parsed.doubted.iter();
            let is_doubted = doubted.any(|(of, name)| *of == number && *name == field);
            let stored = self.field_access(id, index).stored();
            let variable = format!("value_{number}_{index}");
            let _ = write!(start, "let mut {variable} = None; ");
            let value = if is_doubted {
                Ex::value("json.value()?")
            } else {
                self.read_part(part, parsed)
            };
            let value = value.represented_as(stored);
            let _ = write!(reads, "b\"{name}\" => {variable} = Some({value}), ");
            let may_lack = is_doubted || part.is_optional || part.shape == DeclaredShape::Any;
            values.push(if may_lack {
                format!("{variable}.unwrap_or_default()")
            } else {
                format!("json.required({variable}, {})?", quote(name))
            });
        }
        let new = self.maker(id);
        let code = format!(
            "{{
                {start}
                json.object(|json, key| {{
                    match key {{ {reads} _ => json.skip()?, }}
                    Ok(())
                }})?;
                {new}({})
            }}",
            values.join(", ")
        );
        Ex::instance(
            code,
            InstanceType {
                of: id,
                is_nullable: false,
            },
        )
    }
}

/// Code that reads a primitive value.
fn read_primitive(primitive: Primitive) -> Ex {
    match primitive {
        Primitive::Number => Ex::number("json.number()?"),
        Primitive::Boolean => Ex::boolean("json.boolean()?"),
        Primitive::String => Ex::string("json.string()?"),
    }
}

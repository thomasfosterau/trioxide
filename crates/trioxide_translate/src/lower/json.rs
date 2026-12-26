//! `JSON.stringify` of instances, and `JSON.parse` that makes them.

use std::fmt::Write as _;

use oxc_ast::ast::CallExpression;

use super::{Ex, Lowerer, quote, structs::stored_element};
use crate::{
    analysis::Type,
    declared::{Declared, DeclaredShape, json_parse},
    structs::{InstanceType, Parsed, Primitive, StructId, json_stringify},
};

impl<'a> Lowerer<'_, 'a> {
    /// Has `JSON.stringify` write instances of a struct with properties.
    pub(super) fn write_json(&self, id: StructId) -> String {
        let properties = self.each_field(id, |name, field| {
            let (key, label) = (quote(name), quote(&format!(",\"{name}\":")));
            format!("out.property(start, {key}, {label}, &{field})?; ")
        });
        let name = self.type_name(id);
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
            }}\n"
        )
    }

    /// Has instances of a struct with properties be copied to objects.
    pub(super) fn copy_object(&self, id: StructId) -> String {
        let properties = self.each_field(id, |name, field| {
            let name = quote(name);
            format!("object.literal_property(js::key!({name}), copies.copy(&{field})); ")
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
        format!(
            "\nimpl js::CopyStruct for {name} {{
                {empty}
                fn fill(&self, object: &js::Object, copies: &mut js::Copies) {{ {properties} }}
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
        Some(if ty.is_nullable {
            Ex::optional(Type::OptionalString, code)
        } else {
            Ex::string(format!("{code}.known_string()"))
        })
    }

    /// `JSON.parse(text)`, if the program declares that it returns something that is a struct.
    pub(super) fn parse(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let node = it.node_id.get();
        let ty = *self.module.analysis.structs.types.get(&node)?;
        let (text, declared) = json_parse(it)?;
        let parsed = self.module.analysis.structs.parsed.get(&node)?;
        let read = self.read_part(&declared, parsed);
        let output = self.representation(Type::Instance(ty));
        let value = read.as_instance(ty);
        let text = self.expression(text);
        let text = match text.ty {
            Type::String => text.string_ref(),
            _ => format!("&js::to_string({})?", text.by_ref()),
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
                js::json_parse::<Read>({text})?
            }}"
        );
        Some(Ex::instance(code, ty))
    }

    /// Code that reads a value of the type `part` from `json`.
    fn read_part(&self, part: &Declared<'a>, parsed: &Parsed) -> Ex {
        let structure = |number: usize| parsed.structs[number];
        let value = match &part.shape {
            DeclaredShape::Any => return Ex::value("json.value()?"),
            DeclaredShape::Primitive(Primitive::Number) => Ex::number("json.number()?"),
            DeclaredShape::Primitive(Primitive::Boolean) => Ex::boolean("json.boolean()?"),
            DeclaredShape::Primitive(Primitive::String) => Ex::string("json.string()?"),
            DeclaredShape::Array(number, element) => {
                let Some(id) = structure(*number) else {
                    return Ex::value("json.value()?");
                };
                let list = InstanceType {
                    of: id,
                    is_nullable: false,
                };
                let element = self.read_part(element, parsed);
                let stored = self.element_type(list).map(stored_element);
                let element = element.represented_as(stored.unwrap_or(Type::Any));
                let name = self.type_name(id);
                let code = format!("js::json_list::<{name}>(json.array(|json| Ok({element}))?)");
                Ex::instance(code, list)
            }
            DeclaredShape::Object(number, properties) => {
                let Some(id) = structure(*number) else {
                    return Ex::value("json.value()?");
                };
                self.read_object(id, *number, properties, parsed)
            }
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
            _ => ("js::Value::Null", Type::Any),
        };
        let value = value.represented_as(ty);
        Ex {
            ty,
            ..Ex::value(format!("if json.is_null() {{ {null} }} else {{ {value} }}"))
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

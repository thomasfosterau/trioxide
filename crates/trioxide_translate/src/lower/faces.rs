//! Structs whose instances can be in any value, as the objects that stand for them.

use std::fmt::Write as _;

use oxc_ast::ast::{
    Class, ClassElement, Expression, MethodDefinitionKind, ObjectMethodKind, PropertyKey,
};

use super::{Ex, Lowerer, expression::accessor_name, quote};
use crate::{
    analysis::Type,
    structs::{StructClass, StructId},
};

impl Ex {
    /// The same as any value: an instance is the object that stands for it.
    pub(super) fn handed(self) -> Self {
        match self.ty {
            Type::Instance(_) | Type::Mixed(_) => {
                Self::value(format!("js::handed({})", self.by_ref()))
            }
            _ => self,
        }
    }
}

impl<'a> Lowerer<'_, 'a> {
    /// Lowers an expression whose value is an instance, but goes where any value can be.
    pub(super) fn faced(&mut self, expression: &Expression<'a>) -> Option<Ex> {
        let id = expression.node_id();
        if !self.module.analysis.structs.faced.contains_key(&id) {
            return None;
        }
        let outer = self.own.replace(id);
        let value = self.evaluated(expression);
        self.own = outer;
        Some(value.handed())
    }

    /// Says how untyped code uses the instances of a class.
    pub(super) fn faced_class(&mut self, it: &Class<'a>, id: StructId, class: &StructClass) {
        if !self.module.analysis.structs.all[id.0].is_opened {
            return;
        }
        let name = self.type_name(id);
        let class_name = quote(&class.name);
        let length = class.constructor.map_or(0, |_| {
            let constructor = it.body.body.iter().find_map(|element| match element {
                ClassElement::MethodDefinition(it)
                    if it.kind.is_constructor() && it.value.body.is_some() =>
                {
                    Some(&it.value.params)
                }
                _ => None,
            });
            constructor.map_or(0, |it| super::function::length(it))
        });
        let (mut keys, mut reads, mut writes) = (String::new(), String::new(), String::new());
        let mut assigned = Vec::new();
        for (place, &index) in class.properties.iter().flatten().enumerate() {
            let access = self.field_access(id, index);
            let key = &access.key;
            let _ = write!(keys, "js::key!({key}), ");
            let value = access.get("this").handed().owned();
            let _ = write!(reads, "{place} => {value},");
            let fitting = format!(
                "js::fitting::<{}>(&value, {key})?",
                self.representation(access.ty)
            );
            let value = super::expression::returned(access.ty, fitting);
            let _ = write!(writes, "{place} => {{ {} }}", access.set("this", &value));
            if self.structure(id).0.reassigned.contains(&index) {
                assigned.push(place.to_string());
            }
        }
        let methods = self.faced_methods(it, &name, &class_name);
        let assigned = if assigned.is_empty() {
            "false".to_owned()
        } else {
            format!("matches!(field, {})", assigned.join(" | "))
        };
        let _ = write!(
            self.items,
            "\nimpl js::Faced for {name} {{
                fn face(&self) -> &js::Face {{ &self.face }}
                fn class() -> &'static ::std::thread::LocalKey<js::FacedClass> {{
                    ::std::thread_local! {{
                        static CLASS: js::FacedClass = js::FacedClass::of_struct(
                            {class_name}, {length},
                            ::std::vec![{keys}],
                            |prototype| {{ {methods} Ok(()) }},
                        );
                    }}
                    &CLASS
                }}
                fn read(this: &js::Instance<Self>, field: usize) -> js::Value {{
                    match field {{ {reads} _ => js::Value::Undefined }}
                }}
                fn write(this: &js::Instance<Self>, field: usize, value: js::Value) -> js::Completion<()> {{
                    match field {{ {writes} _ => {{}} }}
                    Ok(())
                }}
                fn is_assigned(field: usize) -> bool {{ {assigned} }}
            }}\n"
        );
    }

    /// Defines the methods and accessors of the prototype.
    fn faced_methods(&mut self, it: &Class<'a>, name: &str, class_name: &str) -> String {
        let mut out = String::new();
        for element in &it.body.body {
            let ClassElement::MethodDefinition(method) = element else {
                continue;
            };
            let function = method.value.node_id.get();
            let PropertyKey::StaticIdentifier(key) = &method.key else {
                continue;
            };
            if method.kind.is_constructor() || method.r#static {
                continue;
            }
            let Some(direct) = self.module.analysis.direct.get(&function) else {
                continue;
            };
            let (kind, define) = match method.kind {
                MethodDefinitionKind::Get => (ObjectMethodKind::Get, "define_getter"),
                MethodDefinitionKind::Set => (ObjectMethodKind::Set, "define_setter"),
                _ => (ObjectMethodKind::Method, "define_method"),
            };
            let key = format!("js::key!({})", quote(&key.name));
            let this = format!("&js::known_instance::<{name}>(&call.this, {class_name})?");
            let code = self.direct_object_code(function, direct, &this);
            let object = self.create(
                self.module.analysis.frame_of[&function],
                "Method",
                &accessor_name(kind, &key),
                &method.value.params,
                &format!("|call| {code}"),
            );
            let _ = writeln!(out, "js::{define}(prototype, &{key}, &{object}, false)?;");
        }
        out
    }
}

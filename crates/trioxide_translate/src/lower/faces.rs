//! Structs whose instances can be in any value, as the objects that stand for them.

use std::fmt::Write as _;

use oxc_ast::ast::{
    Class, ClassElement, Expression, MethodDefinitionKind, ObjectMethodKind, PropertyKey,
};

use oxc_syntax::node::NodeId;

use super::{Ex, Lowerer, expression::accessor_name, quote};
use crate::{
    analysis::Type,
    structs::{StructId, symbol_function, symbol_key},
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
        let structs = &self.module.analysis.structs;
        // What a private name needs an instance of another class to be gets the object.
        if !structs.faced.contains_key(&id) || structs.types.claim(id).is_some() {
            return None;
        }
        let outer = self.own.replace(id);
        let value = self.evaluated(expression);
        self.own = outer;
        Some(value.handed())
    }

    /// What a call of a field gets, whose receiver is the object that stands for the instance.
    /// `name` is that of the field.
    pub(super) fn called_field(&mut self, object: &Expression<'a>, name: &str) -> Option<String> {
        let id = object.node_id();
        let structs = &self.module.analysis.structs;
        let Some(Type::Instance(ty)) = structs.faced.get(&id) else {
            return None;
        };
        let (of, is_nullable) = (ty.of, ty.is_nullable);
        let mut fields = structs.all[of.0].fields.iter();
        let index = fields.position(|it| it.name == name)?;
        if is_nullable {
            return None;
        }
        let outer = self.own.replace(id);
        let instance = self.evaluated(object).owned();
        self.own = outer;
        let base = self.temporary("object");
        let function = self.field_access(of, index).get(&base).handed().owned();
        Some(format!(
            "{{ let {base} = {instance}; js::Callee {{ function: {function}, this: js::handed(&{base}) }} }}"
        ))
    }

    /// Says how the objects that stand for a struct's instances use its fields.
    pub(super) fn faced_struct(&mut self, id: StructId) {
        let (structure, _) = self.structure(id);
        if !structure.is_opened {
            return;
        }
        let is_family = structure.is_family();
        let name = self.type_name(id);
        let mut all = [(); 4].map(|()| String::new());
        let [classes, reads, writes, assigned] = &mut all;
        let used = structure.classes.iter().enumerate();
        for (number, class) in used.filter(|(_, class)| class.is_constructed) {
            let case = if is_family {
                number.to_string()
            } else {
                "_".to_owned()
            };
            let _ = write!(classes, "{case} => &{},", self.objects(id, number));
            for (place, index) in class.fields_shown().enumerate() {
                let access = self.field_access(id, index);
                let value = access.get("this").handed().owned();
                let _ = write!(reads, "({case}, {place}) => {value},");
                let fitting = format!(
                    "js::fitting::<{}>(&value, {})?",
                    self.representation(access.ty),
                    access.key
                );
                let value = super::expression::returned(access.ty, fitting);
                let set = access.set("this", &value);
                let _ = write!(writes, "({case}, {place}) => {{ {set} }}");
                if structure.reassigned.contains(&index) {
                    let _ = write!(assigned, "({case}, {place}) => true,");
                }
            }
        }
        let own = |instance: &str| {
            if is_family {
                format!("{instance}.class")
            } else {
                "()".to_owned()
            }
        };
        let (own, this) = (own("self"), own("this"));
        let _ = write!(
            self.items,
            "\nimpl js::Faced for {name} {{
                fn face(&self) -> &js::Face {{ &self.face }}
                fn class(&self) -> &'static ::std::thread::LocalKey<js::FacedClass> {{
                    match {own} {{ {classes} {rest} }}
                }}
                fn read(this: &js::Instance<Self>, field: usize) -> js::Value {{
                    match ({this}, field) {{ {reads} _ => js::Value::Undefined }}
                }}
                fn write(this: &js::Instance<Self>, field: usize, value: js::Value) -> js::Completion<()> {{
                    match ({this}, field) {{ {writes} _ => {{}} }}
                    Ok(())
                }}
                fn is_assigned(&self, field: usize) -> bool {{
                    match ({own}, field) {{ {assigned} _ => false }}
                }}
                {late}
            }}\n",
            late = if structure.has_late_fields() {
                "fn late(&self) -> ::std::option::Option<&js::Late> { Some(&self.late) }"
            } else {
                ""
            },
            rest = if is_family {
                "_ => unreachable!(\"nothing makes instances of other classes\"),"
            } else {
                ""
            }
        );
    }

    /// Declares what the objects that stand for the instances of a class have in common, if
    /// untyped code gets any. `number` is the class's among those of the struct.
    pub(super) fn faced_class(&mut self, it: &Class<'a>, id: StructId, number: usize) {
        let structure = &self.module.analysis.structs.all[id.0];
        if !structure.is_opened {
            return;
        }
        let class = &structure.classes[number];
        let class_name = quote(&class.name);
        let length = it.body.body.iter().find_map(|element| match element {
            ClassElement::MethodDefinition(it)
                if it.kind.is_constructor() && it.value.body.is_some() =>
            {
                Some(super::function::length(&it.value.params))
            }
            _ => None,
        });
        let mut keys = String::new();
        for index in class.fields_shown() {
            let _ = write!(keys, "js::key!({}), ", self.field_access(id, index).key);
        }
        let parent = class.parent.map_or_else(
            || "None".to_owned(),
            |parent| format!("Some(&{})", self.objects(id, parent)),
        );
        let (name, path) = (self.type_name(id), self.objects(id, number));
        let variable = path.rsplit("::").next().unwrap_or(&path).to_owned();
        let methods = self.faced_methods(it, (id, number), &name, &class_name);
        let construct = self.constructing(id, number);
        let structure = &self.module.analysis.structs.all[id.0];
        let mut late = String::new();
        if structure.has_late_fields() {
            for it in &structure.classes[number].shown {
                let (field, class, is_bound) = (it.field, it.class, it.is_bound);
                let own = structure.fields[field].name.as_str();
                let name = own.strip_prefix("bound ").unwrap_or(own);
                let _ = write!(
                    late,
                    "js::Given {{ key: js::key!({}), field: {field}, class: {class:?}, is_bound: {is_bound} }}, ",
                    quote(name)
                );
            }
            late = format!(".with_late(::std::vec![{late}])");
        }
        let replaceable = &structure.classes[number].replaceable;
        if !replaceable.is_empty() {
            let keys = replaceable.iter();
            let keys: Vec<String> = keys.map(|it| format!("js::key!({})", quote(it))).collect();
            let _ = write!(late, ".with_replaceable(::std::vec![{}])", keys.join(", "));
        }
        let _ = write!(
            self.items,
            "\n::std::thread_local! {{
                pub static {variable}: js::FacedClass = js::FacedClass::of_struct(
                    {class_name}, {}, {parent},
                    ::std::vec![{keys}], {construct},
                    |prototype| {{ {methods} Ok(()) }},
                ){late};
            }}\n",
            length.unwrap_or(0)
        );
    }

    /// What constructing the object of a class does, as a `js::Code`.
    fn constructing(&self, id: StructId, number: usize) -> String {
        let class = &self.module.analysis.structs.all[id.0].classes[number];
        if !class.is_value {
            return "js::FacedClass::construct_nothing".to_owned();
        }
        let runs = class.runs.and_then(|(place, function)| {
            let direct = self.graph.0[place].analysis.direct.get(&function)?;
            Some((place, direct))
        });
        let mut arguments = String::new();
        if let Some((place, direct)) = runs {
            for index in 0..direct.count() {
                let argument = self.passed_from_call(place, direct, index);
                let _ = write!(arguments, "{argument},");
            }
        }
        let new = self.class_maker(id, number);
        format!("|call| {{ js::check_constructed(call)?; Ok(js::handed(&{new}({arguments})?)) }}")
    }

    /// The object of a class that is used as a value.
    pub(super) fn class_value(&self, node: NodeId) -> Option<Ex> {
        let &(of, class) = self.module.analysis.structs.class_values.get(&node)?;
        let check = self.check_early(node).unwrap_or_default();
        let objects = self.objects(of, class);
        Some(Ex::value(format!(
            "{{ {check} {objects}.with(js::FacedClass::class)}}"
        )))
    }

    /// Defines the methods and accessors of the prototype.
    /// They throw for a `this` that isn't an instance of their class, but of another one that shares
    /// the struct, as that can lack fields.
    fn faced_methods(
        &mut self,
        it: &Class<'a>,
        (id, number): (StructId, usize),
        name: &str,
        class_name: &str,
    ) -> String {
        let mut out = String::new();
        let classes = &self.module.analysis.structs.all[id.0].classes;
        let above =
            |class| std::iter::successors(Some(class), |class: &usize| classes[*class].parent);
        let mut below = Vec::new();
        for (class, it) in classes.iter().enumerate() {
            if it.is_constructed && above(class).any(|it| it == number) {
                below.push(class);
            }
        }
        let is_all = classes.iter().filter(|it| it.is_constructed).count() == below.len();
        let is_own = if is_all {
            "|_| true".to_owned()
        } else if below.is_empty() {
            "|_| false".to_owned()
        } else {
            format!(
                "|it| matches!(it.class, {})",
                super::structs::numbers(&below)
            )
        };
        for element in &it.body.body {
            let ClassElement::MethodDefinition(method) = element else {
                continue;
            };
            let function = method.value.node_id.get();
            let key = match &method.key {
                PropertyKey::StaticIdentifier(key) => format!("js::key!({})", quote(&key.name)),
                key => match symbol_key(key, &self.module.scoping) {
                    Some((name, _)) => {
                        let symbol = symbol_function(name);
                        format!("js::PropertyKey::from(js::Symbol::{symbol}())")
                    }
                    None => continue,
                },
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
            let own = super::function::function_kind(&method.value, true);
            let this =
                format!("&js::known_instance::<{name}>(&call.this, {class_name}, {is_own})?");
            let code = self.direct_object_code(function, direct, &this);
            let object = self.create(
                self.module.analysis.frame_of[&function],
                own,
                &accessor_name(kind, &key),
                &method.value.params,
                &format!("|call| {code}"),
            );
            let _ = writeln!(out, "js::{define}(prototype, &{key}, &{object}, false)?;");
        }
        out
    }
}

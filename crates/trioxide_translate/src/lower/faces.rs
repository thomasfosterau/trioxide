//! Structs whose instances can be in any value, as the objects that stand for them.

use std::fmt::Write as _;

use oxc_ast::ast::{
    Class, ClassElement, Expression, MethodDefinitionKind, ObjectMethodKind, PropertyKey,
};

use oxc_syntax::node::NodeId;

use super::{
    Ex, Lowerer,
    expression::accessor_name,
    quote,
    structs::{VARIANT, stored_element},
};
use crate::{
    analysis::Type,
    structs::{Form, StructId, symbol_function, symbol_key},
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

    /// The same for a union, where something else already is as any value if it has to be.
    pub(super) fn mixed_handed(self) -> Self {
        match self.ty {
            Type::Mixed(_) if self.boxed.is_none() => self.handed(),
            _ => self,
        }
    }
}

impl<'a> Lowerer<'_, 'a> {
    /// Lowers an expression whose value is an instance, but goes where any value can be.
    pub(super) fn faced(&mut self, expression: &Expression<'a>) -> Option<Ex> {
        self.unfaced(expression).map(Ex::handed)
    }

    /// The instance itself of such an expression.
    pub(super) fn unfaced(&mut self, expression: &Expression<'a>) -> Option<Ex> {
        let id = expression.node_id();
        let structs = &self.module.analysis.structs;
        // What a private name needs an instance of another class to be gets the object.
        if !structs.faced.contains_key(&id) || structs.types.claim(id).is_some() {
            return None;
        }
        let outer = self.own.replace(id);
        let value = self.evaluated(expression);
        self.own = outer;
        Some(value)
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
    pub(super) fn faced_struct(&self, id: StructId) -> String {
        let (structure, _) = self.structure(id);
        if !structure.is_opened {
            return String::new();
        }
        let is_family = structure.is_family();
        let is_literal = structure.form == Form::Object;
        // Which of these an instance is, what those have in common, and their fields in order.
        let mut cases: Vec<(String, String, Vec<usize>)> = if is_literal {
            self.literal_objects(id)
        } else {
            let used = structure.classes.iter().enumerate();
            let used = used.filter(|(_, class)| class.is_constructed);
            let cases = used.map(|(number, class)| {
                let case = if is_family {
                    number.to_string()
                } else {
                    "_".to_owned()
                };
                let fields = class.fields_shown().collect();
                (case, self.objects(id, number), fields)
            });
            cases.collect()
        };
        let name = self.type_name(id);
        let mut all = [(); 5].map(|()| String::new());
        let [classes, reads, writes, assigned, positions] = &mut all;
        for (case, objects, fields) in &mut cases {
            let _ = write!(classes, "{case} => &{objects},");
            fields.extend(structure.late.filter(|it| !fields.contains(it)));
            for (place, &index) in fields.iter().enumerate() {
                let access = self.field_access(id, index);
                let value = access.get("this").handed().owned();
                let _ = write!(reads, "({case}, {place}) => {value},");
                let key = &access.key;
                if key.starts_with('"') && key.is_ascii() && !key.contains('\\') {
                    let _ = write!(positions, "({case}, b{key}) => {place},");
                }
                if access.is_fixed {
                    // The analysis found no code that could.
                    let _ = write!(
                        writes,
                        "({case}, {place}) => return Err(js::unwritable({key})),"
                    );
                    continue;
                }
                let value = self.fitting_field(id, index, "&value");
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
            } else if structure.variants.is_empty() {
                "()".to_owned()
            } else {
                format!("&{instance}.{VARIANT}")
            }
        };
        let (own, this) = (own("self"), own("this"));
        format!(
            "\nimpl js::Standing for {name} {{
                fn object(this: &js::Instance<Self>) -> js::Object {{ js::face(this) }}
                fn behind(value: &js::Value) -> ::std::option::Option<js::Instance<Self>> {{
                    js::instance_behind(value)
                }}
            }}
            impl js::Faced for {name} {{
                fn face(&self) -> &js::Face {{ &self.face }}
                fn class(&self) -> &'static ::std::thread::LocalKey<js::FacedClass> {{
                    match {own} {{ {classes} {rest} }}
                }}
                fn read(this: &js::Instance<Self>, field: usize) -> js::Value {{
                    match ({this}, field) {{ {reads} _ => js::Value::Undefined }}
                }}
                fn position(&self, name: &[u8]) -> ::std::option::Option<usize> {{
                    Some(match ({own}, name) {{ {positions} _ => return None }})
                }}
                fn write(this: &js::Instance<Self>, field: usize, value: js::Value) -> js::Completion<()> {{
                    match ({this}, field) {{ {writes} _ => {{}} }}
                    Ok(())
                }}
                fn is_assigned(&self, field: usize) -> bool {{
                    match ({own}, field) {{ {assigned} _ => false }}
                }}
                {late}
            }}\n{adopting}",
            adopting = if is_literal { self.adopting(id) } else { String::new() },
            late = if structure.has_late_fields() {
                "fn late(&self) -> ::std::option::Option<&js::Steps> { Some(self.late.steps()) }"
            } else {
                ""
            },
            rest = if is_family {
                "_ => unreachable!(\"nothing makes instances of other classes\"),"
            } else {
                ""
            }
        )
    }

    /// Says how the arrays that stand for a kind of list use its elements.
    pub(super) fn faced_list(&self, id: StructId) -> String {
        let (structure, _) = self.structure(id);
        let field = &structure.fields[0];
        let (name, stored) = (self.type_name(id), stored_element(field.ty));
        let shown = super::expression::returned(stored, "element.clone()".to_owned());
        let fit = if field.is_fixed || matches!(field.ty, Type::Tag | Type::OptionalTag) {
            // The analysis found no code that could. Such code would have made it any String.
            "Err(js::unwritable(\"element\"))".to_owned()
        } else {
            let fitting = format!(
                "js::fitting::<{}>(value, \"element\")?",
                self.representation(field.ty)
            );
            let value = super::expression::returned(field.ty, fitting);
            format!("Ok({})", value.represented_as(stored))
        };
        format!(
            "\nimpl js::Standing for {name} {{
                fn object(this: &js::Instance<Self>) -> js::Object {{ js::list_face(this) }}
                fn behind(value: &js::Value) -> ::std::option::Option<js::Instance<Self>> {{
                    js::list_behind(value)
                }}
            }}
            impl js::FacedList for {name} {{
                fn face(&self) -> &js::Face {{ &self.face }}
                fn shown(element: &Self::Element) -> js::Value {{ {shown} }}
                fn fit(value: &js::Value) -> js::Completion<Self::Element> {{ {fit} }}
            }}\n",
            shown = shown.handed().owned(),
        )
    }

    /// Says how an object that untyped code copied the properties of a literal's object to becomes
    /// such an object, if functions of the kind can be called on others.
    fn adopting(&self, id: StructId) -> String {
        let (structure, _) = self.structure(id);
        if !structure.is_adopting {
            return String::new();
        }
        let variants = structure.variants.iter().enumerate();
        let variants = variants.map(|(index, it)| (Some(index), it.given.clone()));
        let mut makers: Vec<_> = variants.collect();
        if makers.is_empty() {
            makers.push((None, structure.given.clone()));
        }
        // An object with the properties of several has more than the smaller ones need.
        makers.sort_by_key(|(_, given)| std::cmp::Reverse(given.len()));
        let mut cases = String::new();
        for (variant, given) in makers {
            if given.is_empty() {
                continue;
            }
            let late = structure.late.filter(|it| !given.contains(it));
            let (mut values, mut later) = (String::new(), String::new());
            for &index in &given {
                let key = self.field_access(id, index).key;
                let _ = write!(cases, "let value_{index} = own(&js::key!({key})); ");
            }
            let all = given.iter().map(|it| format!("Some(value_{it})"));
            let all: Vec<_> = all.collect();
            let names = given.iter().map(|it| format!("value_{it}"));
            let names: Vec<_> = names.collect();
            for index in self.given_fields(id, variant) {
                let access = self.field_access(id, index);
                if !given.contains(&index) {
                    // Only objects of other literals have it.
                    values.push_str("::std::default::Default::default(), ");
                    continue;
                }
                let value = self.fitting_field(id, index, &format!("&value_{index}"));
                let _ = write!(values, "{}, ", value.represented_as(access.stored()));
            }
            if let Some(index) = late {
                let access = self.field_access(id, index);
                let set = access.set("it", &self.fitting_field(id, index, "&value"));
                let _ = write!(
                    later,
                    "if let Some(value) = own(&js::key!({})) {{ {set} }}",
                    access.key
                );
            }
            let new = self.object_maker(id, variant);
            let _ = write!(
                cases,
                "if let ({},) = ({},) {{
                    let it = {new}({values});
                    {later}
                    return Ok(Some(it));
                }}\n",
                all.join(", "),
                names.join(", "),
            );
        }
        let name = self.type_name(id);
        format!(
            "\nimpl js::Adopting for {name} {{
                fn adopt(
                    own: &dyn Fn(&js::PropertyKey) -> ::std::option::Option<js::Value>,
                ) -> js::Completion<::std::option::Option<js::Instance<Self>>> {{
                    {cases}
                    Ok(None)
                }}
            }}\n"
        )
    }

    /// `value`, code for a reference to any value, as one of the type of a field.
    fn fitting_field(&self, id: StructId, index: usize, value: &str) -> Ex {
        let access = self.field_access(id, index);
        let fitting = format!(
            "js::fitting::<{}>({value}, {})?",
            self.representation(access.ty),
            access.key,
        );
        super::expression::returned(access.ty, fitting)
    }

    /// Declares what the objects that stand for those of a literal have in common, for each of
    /// their variants.
    pub(super) fn faced_literal(&self, id: StructId) -> String {
        let mut out = String::new();
        for (_, path, fields) in self.literal_objects(id) {
            let variable = path.rsplit("::").next().unwrap_or(&path);
            let late = self.structure(id).0.late;
            let later = late.filter(|it| !fields.contains(it));
            let (mut keys, mut given) = (String::new(), String::new());
            for &index in fields.iter().chain(&later) {
                let key = self.field_access(id, index).key;
                let _ = write!(keys, "js::key!({key}), ");
                let class = (later != Some(index)).then_some(0);
                let _ = write!(
                    given,
                    "js::Given {{ key: js::key!({key}), field: {index}, class: {class:?}, is_bound: false }}, "
                );
            }
            let late = late.map(|_| format!(".with_late(::std::vec![{given}])"));
            let late = late.unwrap_or_default();
            let _ = write!(
                out,
                "\n::std::thread_local! {{
                    pub static {variable}: js::FacedClass =
                        js::FacedClass::of_literal(::std::vec![{keys}]){late};
                }}\n"
            );
        }
        out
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
        let parent = class.parent.map(|parent| self.objects(id, parent));
        let (name, path) = (self.type_name(id), self.objects(id, number));
        let variable = path.rsplit("::").next().unwrap_or(&path).to_owned();
        let methods = self.faced_methods(it, (id, number), &name, &class_name);
        let construct = self.constructing(id, number);
        let structure = &self.module.analysis.structs.all[id.0];
        let parent = match (parent, &it.heritage) {
            (Some(parent), _) => format!("js::Extends::Struct(&{parent})"),
            (None, Some(heritage)) if structure.classes[number].is_emitter => {
                let value = self.expression(&heritage.expression).owned();
                format!("js::Extends::Emitter({value})")
            }
            _ => "js::Extends::Nothing".to_owned(),
        };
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
        let structure = &self.module.analysis.structs.all[id.0];
        if runs.is_none() && structure.is_emitter_class(number) {
            arguments.push_str("call.argument(0).clone()");
        }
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

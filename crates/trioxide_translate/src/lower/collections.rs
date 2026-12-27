//! `Map`s and `Set`s whose keys and values have Rust types, and what goes through them or through
//! lists.

use std::fmt::Write as _;

use oxc_ast::ast::{
    Argument, CallExpression, Expression, ForOfStatement, NewExpression, StaticMemberExpression,
};
use oxc_span::GetSpan as _;
use oxc_syntax::node::NodeId;

use super::{
    Ex, Kind, Lowerer,
    expression::returned,
    quote,
    structs::{FieldAccess, method_receiver, stored_element},
};
use crate::{
    analysis::Type,
    structs::{
        self, Callback, Form, InstanceType, Items, LoopVariables, MapMethod, Struct, StructId,
        array_from, first_call, iterator_call, map_entries,
    },
};

/// Code for an iterator.
pub(super) struct Iteration {
    pub code: String,
    /// The representation of the items, or of the keys and values, which are pairs then.
    pub items: Vec<Type>,
}

/// The function that says where the literals of a dictionary put these names, if there are any.
fn places(names: &[String]) -> String {
    if names.is_empty() {
        return String::new();
    }
    let mut constants = String::new();
    let mut arms = String::new();
    for (place, name) in names.iter().enumerate() {
        let name = quote(name);
        let _ = write!(
            constants,
            "const NAME_{place}: u32 = js::Tag::of(&crate::TAGS, {name}).number();"
        );
        let _ = write!(arms, "NAME_{place} => {place},");
    }
    format!(
        "#[inline]
        fn place(name: js::Tag) -> usize {{
            {constants}
            match name.number() {{ {arms} _ => usize::MAX }}
        }}"
    )
}

impl<'a> Lowerer<'_, 'a> {
    /// Declares the struct for a kind of `Map` or `Set`.
    pub(super) fn collection_struct(&self, it: &Struct, public: &str, name: &str) -> String {
        let mut types: Vec<_> = it
            .fields
            .iter()
            .map(|field| self.representation(stored_element(field.ty)))
            .collect();
        if it.is_numbered {
            "js::IndexKey".clone_into(&mut types[0]);
        }
        let (key, value) = (&types[0], types.get(1).map_or("()", |it| it));
        let mut out = String::new();
        let (header, header_value) = if it.is_cyclic {
            ("header: js::Header,", "header: js::Header::new(),")
        } else {
            ("", "")
        };
        // The collector follows only what can lead back to the collection.
        let links: Vec<_> = it.fields.iter().zip(["key", "value"]).collect();
        let links = links.into_iter().filter(|(field, _)| field.is_link);
        let notes = if it.is_cyclic {
            let is_newer = links.clone().map(|(field, name)| {
                let is_newer = match field.ty {
                    Type::Instance(_) => "is_newer",
                    Type::Mixed(_) => "is_newer_mixed",
                    _ => "is_newer_value",
                };
                format!("js::{is_newer}(self, {name})")
            });
            format!(
                "fn is_older_than(&self, key: &{key}, value: &{value}) -> bool {{ {} }}
                fn has_added(it: &js::Instance<Self>, is_newer: bool) {{ js::added(it, is_newer); }}",
                is_newer.collect::<Vec<_>>().join(" || ")
            )
        } else {
            String::new()
        };
        let places = places(&it.first_names);
        let _ = write!(
            out,
            "\n{public}struct {name} {{ {header} table: js::Table<{key}, {value}> }}

            impl js::Collection for {name} {{
                type Key = {key};
                type Value = {value};
                fn holding(table: js::Table<{key}, {value}>) -> Self {{
                    {name} {{ {header_value} table }}
                }}
                fn table(&self) -> &js::Table<{key}, {value}> {{ &self.table }}
                {notes}
                {places}
            }}\n"
        );
        if it.is_cyclic {
            let links = links.map(|(field, name)| {
                let method = match field.ty {
                    Type::Instance(_) => "instance",
                    Type::Mixed(_) => "mixed",
                    _ => "any",
                };
                format!("links.{method}({name});")
            });
            let _ = write!(
                out,
                "\nimpl js::Cyclic for {name} {{
                    fn header(&self) -> &js::Header {{ &self.header }}
                    fn trace(&self, links: &mut js::Links<'_, '_>) {{
                        links.table(&self.table, |links, key, value| {{ {} }});
                    }}
                }}\n",
                links.collect::<Vec<_>>().join(" ")
            );
        }
        out
    }

    /// An iterator over what `it` evaluates to, if that is a list or collection, or an iterator of
    /// a collection.
    pub(super) fn iteration(&mut self, it: &Expression<'a>) -> Option<Iteration> {
        let (ty, object, items) = self.module.analysis.iterated(it)?;
        if self.module.analysis.record(object).is_some() {
            return Some(self.iterated_record(object, ty, items));
        }
        let fields = &self.structure(ty.of).0.fields;
        let types: Vec<_> = fields.iter().map(|it| stored_element(it.ty)).collect();
        if items == Items::Elements {
            if let Some((code, element)) = self.texts(object) {
                let items = vec![element];
                return Some(Iteration { code, items });
            }
            let list = self.expression(object);
            let iterate = self.iterate_list(object, &list);
            return Some(Iteration {
                code: format!("{}.{iterate}", Ex::value(list.owned()).operand()),
                items: types,
            });
        }
        let collection = self.keeper(object, false);
        let iterator = iterator_call(it).filter(|_| !std::ptr::eq(it, object));
        let collection = if let Some((_, name)) = iterator {
            format!("{}.clone()", self.collection_in(object, &collection, name))
        } else {
            let owned = Ex::value(collection.owned()).operand();
            let owned = match collection.ty {
                Type::Instance(ty) if ty.is_nullable => {
                    format!("{owned}.iterated({})?", quote(&self.describe(it)))
                }
                _ => owned,
            };
            self.kept_in(object, &collection, &owned)
                .map_or(owned, |it| Ex::value(it.owned()).operand())
        };
        let (read, items) = match items {
            Items::Entries => ("|key, value| (key.clone(), value.clone())", types),
            Items::Values => ("|_, value| value.clone()", vec![types[1]]),
            _ => ("|key, _| key.clone()", vec![types[0]]),
        };
        Some(Iteration {
            code: format!("{collection}.entries({read})"),
            items,
        })
    }

    /// An iterator over the indexes of a list, with its elements unless the loop has no variables
    /// for those.
    pub(super) fn numbered_iteration(
        &mut self,
        object: &Expression<'a>,
        variables: LoopVariables,
    ) -> Option<Iteration> {
        let (_, element) = self.module.analysis.list(object)?;
        let list = self.object_of(object, false);
        let (name, pair) = match variables {
            LoopVariables::Item(_) => ("keys", "|(_, index)| f64::from(index)"),
            LoopVariables::Entry(_) => ("entries", "|(it, index)| (f64::from(index), it)"),
        };
        let list = method_receiver(&list, name);
        Some(Iteration {
            code: format!("{list}.clone().iterate().zip(0_u32..).map({pair})"),
            items: match variables {
                LoopVariables::Item(_) => vec![Type::Number],
                LoopVariables::Entry(_) => vec![Type::Number, stored_element(element)],
            },
        })
    }

    /// The list that a loop goes through, if it can use the elements where they are, and how to
    /// check that there is one.
    pub(super) fn lent_list(&mut self, it: &ForOfStatement<'a>) -> Option<(Iteration, String)> {
        let analysis = &self.module.analysis;
        let numbered = analysis.numbered_loop(it);
        if matches!(numbered, Some((.., LoopVariables::Item(_)))) {
            return None;
        }
        let of = numbered.map_or(&it.right, |(_, _, object, _)| object);
        if numbered.is_none() && self.has_texts(of) {
            return None;
        }
        let (_, element) = analysis.list(of)?;
        let element = stored_element(element);
        if !analysis.unchanged.contains(&it.node_id.get()) {
            return None;
        }
        let list = self.expression(of);
        let code = match list.kind {
            Kind::Variable(Some(symbol)) if !self.module.scoping.symbol_is_mutated(symbol) => {
                list.by_ref()
            }
            _ if self.is_lasting(&list) => list.code.clone(),
            _ => list.owned(),
        };
        let check = match list.ty {
            Type::Instance(ty) if ty.is_nullable && numbered.is_some() => {
                format!(".reading({})?", quote("entries"))
            }
            Type::Instance(ty) if ty.is_nullable => {
                format!(".iterated_list({})?", quote(&self.describe(&it.right)))
            }
            _ => String::new(),
        };
        let items = vec![element];
        Some((Iteration { code, items }, check))
    }

    /// An iterator over what `it` evaluates to, with items of type `ty`.
    pub(super) fn iteration_of(&mut self, it: &Expression<'a>, ty: Type) -> Option<String> {
        if let Some(characters) = self.characters(it, ty) {
            return Some(characters);
        }
        match self.iteration(it) {
            Some(iteration) => Some(self.converted(iteration, ty)),
            None => self.generated_items(it, ty),
        }
    }

    /// An iterator over any values for the items of a `Map` or `Set`, or of an iterator of one.
    pub(super) fn given_items(&mut self, it: &Expression<'a>) -> Option<String> {
        let (ty, ..) = self.module.analysis.iterated(it)?;
        if !matches!(self.structure(ty.of).0.form, Form::Map | Form::Set) {
            return None;
        }
        let Iteration { code, items } = self.iteration(it)?;
        let any = |ty: Type, name: &str| returned(ty, name.to_owned()).handed().owned();
        Some(match items[..] {
            [key, value] => format!(
                "{code}.map(|(key, value)| js::Value::Object(js::create_array_from_list([{}, {}])))",
                any(key, "key"),
                any(value, "value")
            ),
            _ => format!("{code}.map(|item| {})", any(items[0], "item")),
        })
    }

    /// The same for the characters of a String that go to a list or `Set`.
    pub(super) fn characters(&mut self, it: &Expression<'a>, ty: Type) -> Option<String> {
        let is_text = self
            .module
            .analysis
            .structs
            .characters
            .contains(&it.node_id());
        is_text.then(|| {
            let text = self.expression(it).string_owned();
            let code = format!("js::Characters::new({text})");
            let items = vec![Type::String];
            self.converted(Iteration { code, items }, ty)
        })
    }

    /// The same for an iterator that there is already.
    pub(super) fn converted(&self, iteration: Iteration, ty: Type) -> String {
        let Iteration { mut code, items } = iteration;
        if let Some(entry) = self.entry_tuple(&items, ty) {
            let _ = write!(code, ".map(|(key, value)| {entry})");
        } else if self.representation(items[0]) != self.representation(ty) {
            let item = returned(items[0], "item".to_owned()).represented_as(ty);
            let _ = write!(code, ".map(|item| {item})");
        }
        code
    }

    /// Goes through the first two elements of the arrays that a list holds, for a `Map` with keys
    /// and values of these types.
    pub(super) fn pairs(&mut self, it: &Expression<'a>, key: Type, value: Type) -> Option<String> {
        Some(self.pairs_named(it, &|_| key, value)?.0)
    }

    /// The same with the type of the keys that `key` gives for what they are, and that type.
    pub(super) fn pairs_named(
        &mut self,
        it: &Expression<'a>,
        key: &dyn Fn(Type) -> Type,
        value: Type,
    ) -> Option<(String, Type)> {
        let Iteration { mut code, items } = self.iteration(it)?;
        if let [own_key, own_value] = items[..] {
            let key = key(own_key);
            if self.representation(own_key) != self.representation(key)
                || self.representation(own_value) != self.representation(value)
            {
                let own_key = returned(own_key, "key".to_owned()).represented_as(key);
                let value = returned(own_value, "value".to_owned()).represented_as(value);
                let _ = write!(code, ".map(|(key, value)| ({own_key}, {value}))");
            }
            return Some((code, key));
        }
        let Type::Instance(entry) = items[0] else {
            return None;
        };
        let [first, second] = [0, 1].map(|index| self.element_of(entry, "entry", index));
        let key = key(first.ty);
        let parts = [first.represented_as(key), second.represented_as(value)];
        let _ = write!(
            code,
            ".map(|entry| {{ let entry = entry.known(); ({}, {}) }})",
            parts[0], parts[1]
        );
        Some((code, key))
    }

    /// The element of a tuple or list that isn't nullish, which `object` is.
    pub(super) fn element_of(&self, of: InstanceType, object: &str, index: usize) -> Ex {
        if self.structure(of.of).0.form == Form::Tuple {
            return self.field_access(of.of, index).get(object);
        }
        let element = stored_element(self.element_type(of).unwrap_or(Type::Any));
        returned(element, format!("{object}.at({index}_f64)"))
    }

    /// `new Map` or `new Set`, if that makes a struct.
    pub(super) fn new_collection(&mut self, it: &NewExpression<'a>) -> Option<Ex> {
        let ty = *self.module.analysis.structs.types.get(&it.node_id.get())?;
        self.filled(ty, it.arguments.first().and_then(|it| it.as_expression()))
    }

    /// A new collection of a type with the entries that something gives.
    pub(super) fn filled(&mut self, ty: InstanceType, from: Option<&Expression<'a>>) -> Option<Ex> {
        let (key, value) = self.structure(ty.of).0.entry()?;
        let (key, value) = (stored_element(key), value.map(stored_element));
        let entries = match (from, value) {
            (None, _) => "[]".to_owned(),
            // `super(entries)` where nothing passes any.
            (Some(from), _)
                if structs::is_plain(from)
                    && self.module.analysis.iterated(from).is_none()
                    && !self
                        .module
                        .analysis
                        .structs
                        .characters
                        .contains(&from.node_id()) =>
            {
                "[]".to_owned()
            }
            (Some(from), None) => format!("{}.map(|key| (key, ()))", self.iteration_of(from, key)?),
            (Some(from), Some(value)) => match map_entries(from) {
                Some(entries) => {
                    let entries: Vec<_> = entries.into_iter().flatten().collect();
                    let values = self.operands(&entries);
                    let pairs = values.as_chunks::<2>().0.iter().map(|pair| {
                        let (one, other) =
                            (pair[0].represented_as(key), pair[1].represented_as(value));
                        format!("({one}, {other})")
                    });
                    format!("[{}]", pairs.collect::<Vec<_>>().join(", "))
                }
                None => self.pairs(from, key, value)?,
            },
        };
        let name = self.type_name(ty.of);
        let mut code = format!("js::Instance::<{name}>::with_entries({entries})");
        if let Some(from) = from.filter(|_| entries != "[]")
            && let Some(of) = self.module.analysis.structs.types.get(&from.node_id())
            && of.is_nullable
        {
            let given = self.expression(from).operand();
            code = format!(
                "if {given}.is_nullish() {{ js::Instance::<{name}>::with_entries([]) }} else {{ {code} }}"
            );
            code = format!("{{ {code} }}");
        }
        Some(Ex::instance(code, ty))
    }

    /// `Array.from(iterable)`, if that makes a list.
    pub(super) fn list_from(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let iterable = array_from(it)?;
        let ty = *self.module.analysis.structs.types.get(&it.node_id.get())?;
        let element = stored_element(self.element_type(ty)?);
        let items = self.iteration_of(iterable, element)?;
        let name = self.type_name(ty.of);
        let code = format!("js::Instance::<{name}>::collected({items}.collect())");
        Some(Ex::instance(code, ty))
    }

    /// `collection.keys().next()`, if that makes a struct.
    pub(super) fn first_item(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        first_call(it)?;
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let ty = *self.module.analysis.structs.types.get(&it.node_id.get())?;
        let Iteration { code, items } = self.iteration(&member.object)?;
        let item = returned(items[0], "item".to_owned());
        let fields = self.field_names(ty.of).into_iter().enumerate();
        let values = fields.map(|(index, name)| {
            let stored = self.field_access(ty.of, index).stored();
            match name.as_str() {
                "value" => item.represented_as(stored),
                "done" => Ex::boolean("is_done").represented_as(stored),
                _ => "::std::default::Default::default()".to_owned(),
            }
        });
        let values: Vec<_> = values.collect();
        let new = self.maker(ty.of);
        let code = format!(
            "{{ let first = {code}.next(); let is_done = first.is_none(); let item = first.unwrap_or_default(); {new}({}) }}",
            values.join(", ")
        );
        Some(Ex::instance(code, ty))
    }

    /// `collection.size`.
    pub(super) fn collection_size(&mut self, it: &StaticMemberExpression<'a>) -> Option<Ex> {
        self.module.analysis.collection(&it.object)?;
        let object = self.keeper(&it.object, it.optional);
        let collection = self.collection_in(&it.object, &object, &it.property.name);
        Some(Ex::number(format!("{collection}.size()")).simple())
    }

    /// The property that the use of an expression as a list reads, if the expression evaluates to an
    /// instance of a class that extends `Array`.
    fn used_as_list(&self, it: &Expression<'a>) -> Option<&str> {
        let analysis = &self.module.analysis;
        let name = analysis.structs.kept.get(&it.node_id())?;
        analysis.list(it).map(|_| &**name)
    }

    /// The list of such an instance, or `value` itself for any other expression.
    pub(super) fn used_part(&self, it: &Expression<'a>, value: Ex) -> Ex {
        let field = match value.ty {
            Type::Instance(ty) => self.kept_field(ty.of),
            _ => None,
        };
        let (Some(name), Some((_, mut access))) = (self.used_as_list(it), field) else {
            return value;
        };
        // The instance has the same list for good.
        access.is_lent = true;
        access.key = quote(name);
        Ex {
            is_fleeting: value.kind == Kind::Owned || value.is_fleeting,
            ..access.read(&value)
        }
    }

    /// A new list of an instance of a class that extends `Array`, for what that constructor gets.
    pub(super) fn new_elements(
        &mut self,
        ty: InstanceType,
        arguments: &[Argument<'a>],
    ) -> Option<Ex> {
        let element = self.structure(ty.of).0.element()?;
        let name = self.type_name(ty.of);
        if let [argument] = arguments
            && let Some(length) = argument.as_expression()
            && self.type_of(length) == Type::Number
        {
            let length = self.expression(length).represented_as(Type::Number);
            let code = format!("js::Instance::<{name}>::with_length({length})?");
            return Some(Ex::instance(code, ty));
        }
        if !arguments.iter().any(Argument::is_spread) {
            let elements: Vec<_> = arguments
                .iter()
                .filter_map(|it| it.as_expression())
                .collect();
            let elements = self.list_values(&elements, element);
            let code = format!("{}([{elements}])", self.maker(ty.of));
            return Some(Ex::instance(code, ty));
        }
        let elements = arguments.iter().map(|it| match it {
            Argument::SpreadElement(it) => (&it.argument, true),
            it => (it.to_expression(), false),
        });
        let elements = self.spread_values(elements, element, false);
        let code = format!("js::Instance::<{name}>::collected({elements})");
        let stored = stored_element(element);
        if matches!(stored, Type::Instance(_) | Type::String | Type::Boolean) {
            return Some(Ex::instance(code, ty));
        }
        // A Number that is all that there is, is the length.
        let given = self.temporary("given");
        let first = returned(stored, format!("{given}.at(0_f64)")).represented_as(Type::Any);
        let code = format!(
            "{{ let {given} = {code}; if {given}.length() == 1 {{ {given}.constructed(&{first})? }} else {{ {given} }} }}"
        );
        Some(Ex::instance(code, ty))
    }

    /// The object of a use of a collection, or of an instance of a class that extends one.
    fn keeper(&mut self, object: &Expression<'a>, optional: bool) -> Ex {
        match object {
            Expression::Super(_) => self.this(),
            _ => self.object_of(object, optional),
        }
    }

    /// The type of the collection that an instance is, and where the struct has it.
    pub(super) fn kept_field(&self, of: StructId) -> Option<(InstanceType, FieldAccess)> {
        let access = self.field_access(of, self.structure(of).0.kept()?);
        match access.ty {
            Type::Instance(ty) => Some((ty, access)),
            _ => None,
        }
    }

    /// The collection of an instance that `receiver` is, if this is what something uses of
    /// `object`, which was lowered to `value`.
    pub(super) fn kept_in(
        &self,
        object: &Expression<'a>,
        value: &Ex,
        receiver: &str,
    ) -> Option<Ex> {
        let kept = &self.module.analysis.structs.kept;
        let is_kept = kept.contains_key(&object.node_id());
        let Type::Instance(ty) = value.ty else {
            return None;
        };
        let (_, mut access) = self.kept_field(ty.of).filter(|_| is_kept)?;
        // The instance has the same collection for good.
        access.is_lent = true;
        Some(access.get(receiver))
    }

    /// Code that can be the receiver of a method of the collection that `value` is or has.
    fn collection_in(&self, object: &Expression<'a>, value: &Ex, name: &str) -> String {
        let receiver = method_receiver(value, name);
        self.kept_in(object, value, &receiver)
            .map_or(receiver, |it| it.operand())
    }

    /// A call of a method of a `Map` or `Set`.
    pub(super) fn map_call(&mut self, it: &CallExpression<'a>, is_discarded: bool) -> Option<Ex> {
        let ((key, value), method) = self.module.analysis.map_call(it)?;
        let (key, value) = (stored_element(key), stored_element(value));
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let arguments = it.arguments.iter().filter_map(|it| it.as_expression());
        let arguments: Vec<_> = arguments.collect();
        let mut object = self.keeper(&member.object, member.optional);
        self.keep(&mut object, &arguments);
        let name = &member.property.name;
        if method == MapMethod::ForEach {
            let function = Callback::of(it)?.function;
            let mut code = "{ ".to_owned();
            // The closure can change what the collection is read from.
            let collection = self.temporary("collection");
            let _ = write!(
                code,
                "let {collection} = {}.clone(); ",
                self.collection_in(&member.object, &object, name)
            );
            let is_set = self
                .module
                .analysis
                .collection(&member.object)
                .is_some_and(|(_, _, value)| value.is_none());
            let closure = self.closure(
                function,
                &[value, key],
                &|_| false,
                None,
                (Type::Any, false),
            );
            let visit = if is_set {
                "visit_elements"
            } else {
                "visit_entries"
            };
            let _ = write!(
                code,
                "{collection}.{visit}({closure})?; js::Value::Undefined }}"
            );
            return Some(Ex::value(code));
        }
        let map = self.collection_in(&member.object, &object, name);
        if let [sought, stored] = arguments[..]
            && is_discarded
            && method == MapMethod::Set
            && let Some(get) = self.updated(member, sought, stored)
        {
            return Some(self.map_update(get, &map, (sought, stored), (key, value)));
        }
        if let Some((_, name)) = self
            .looked_up
            .take_if(|(call, _)| *call == it.node_id.get())
        {
            return Some(returned(value, name));
        }
        let values = self.operands(&arguments);
        let given = values.first().map(|it| match method {
            MapMethod::Set | MapMethod::Add => it.represented_as(key),
            _ => it.sought_as(key),
        });
        let given = given.unwrap_or_default();
        Some(match method {
            MapMethod::Get => returned(value, format!("{map}.look_up({given})")),
            MapMethod::Has => Ex::boolean(format!("{map}.holds({given})")).simple(),
            MapMethod::Delete => Ex::boolean(format!("{map}.remove({given})")).simple(),
            MapMethod::Clear => {
                Ex::value(format!("{{ {map}.remove_all(); js::Value::Undefined }}"))
            }
            MapMethod::Set | MapMethod::Add => {
                let stored = match values.get(1) {
                    Some(it) => it.represented_as(value),
                    None => "()".to_owned(),
                };
                // Both return the collection. A call in an optional chain has no type of its own.
                let (ty, ..) = self.module.analysis.collection(&member.object)?;
                let store = format!("{map}.store({given}, {stored})");
                if let Type::Instance(of) = object.ty
                    && of.of != ty.of
                    && !is_discarded
                {
                    // The instance, not its collection.
                    let this = self.temporary("keeper");
                    let receiver = method_receiver(&object, name);
                    let map = self.kept_in(&member.object, &object, &this)?.operand();
                    let ty = InstanceType {
                        is_nullable: false,
                        ..of
                    };
                    return Some(Ex::instance(
                        format!(
                            "{{ let {this} = {receiver}.clone(); {map}.store({given}, {stored}); {this} }}"
                        ),
                        ty,
                    ));
                }
                let ty = InstanceType {
                    is_nullable: false,
                    ..ty
                };
                Ex::instance(store, ty)
            }
            MapMethod::ForEach => return None,
        })
    }

    /// The call `map.get(key)` in `map.set(key, map.get(key) + 1)`, if that runs right after
    /// `key`, so that both can find the entry once.
    fn updated(
        &self,
        set: &StaticMemberExpression<'a>,
        key: &Expression<'a>,
        stored: &Expression<'a>,
    ) -> Option<NodeId> {
        if set.optional || !self.is_steady(key) || self.assigns(stored, None) {
            return None;
        }
        let mut first = stored.get_inner_expression();
        let get = loop {
            first = match first {
                Expression::BinaryExpression(it) if self.is_steady(&it.left) => &it.right,
                Expression::BinaryExpression(it) => &it.left,
                Expression::LogicalExpression(it) => &it.left,
                Expression::CallExpression(it) => break it,
                _ => return None,
            }
            .get_inner_expression();
        };
        let Expression::StaticMemberExpression(member) = &get.callee else {
            return None;
        };
        let source = self.module.source;
        let is_same = |one: &Expression<'a>, other: &Expression<'a>| {
            one.span().source_text(source) == other.span().source_text(source)
        };
        let [
            Argument::Identifier(_)
            | Argument::StringLiteral(_)
            | Argument::StaticMemberExpression(_),
        ] = &get.arguments[..]
        else {
            return None;
        };
        let sought = get.arguments[0].as_expression()?;
        let (_, method) = self.module.analysis.map_call(get)?;
        let is_known = method == MapMethod::Get
            && !member.optional
            && !get.optional
            && self.is_steady(&set.object)
            && is_same(&set.object, &member.object)
            && is_same(key, sought);
        is_known.then(|| get.node_id.get())
    }

    /// Whether reading this again gives the same, as nothing runs that could change it.
    fn is_steady(&self, it: &Expression<'a>) -> bool {
        match it {
            Expression::Identifier(_)
            | Expression::ThisExpression(_)
            | Expression::StringLiteral(_)
            | Expression::NumericLiteral(_) => true,
            Expression::StaticMemberExpression(it) => {
                let analysis = &self.module.analysis;
                !it.optional
                    && self.is_steady(&it.object)
                    && analysis
                        .field_place(&it.object, &it.property.name)
                        .is_some()
            }
            Expression::PrivateFieldExpression(it) => !it.optional && self.is_steady(&it.object),
            _ => false,
        }
    }

    /// Code for such a call of `set`.
    fn map_update(
        &mut self,
        get: NodeId,
        map: &str,
        (sought, stored): (&Expression<'a>, &Expression<'a>),
        (key, value): (Type, Type),
    ) -> Ex {
        let names = ["map", "key", "place", "value"].map(|it| self.temporary(it));
        let [object, name, place, held] = &names;
        let sought = self.operands(&[sought])[0].sought_as(key);
        self.looked_up = Some((get, held.clone()));
        let stored = self.expression(stored).represented_as(value);
        self.looked_up = None;
        Ex::value(format!(
            "match (&{map}, {sought}) {{ ({object}, {name}) => {{
                let {place} = {object}.place_of({name});
                let {held} = {object}.value_at({place});
                {object}.store_at({place}, {name}, {stored});
            }} }}"
        ))
    }
}

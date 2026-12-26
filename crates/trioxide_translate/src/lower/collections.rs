//! `Map`s and `Set`s whose keys and values have Rust types, and what goes through them or through
//! lists.

use std::fmt::Write as _;

use oxc_ast::ast::{
    CallExpression, Expression, ForOfStatement, NewExpression, StaticMemberExpression,
};

use super::{
    Ex, Kind, Lowerer,
    expression::returned,
    quote,
    structs::{method_receiver, stored_element},
};
use crate::{
    analysis::Type,
    structs::{
        Callback, Form, InstanceType, Items, MapMethod, Struct, array_from, first_call,
        iterator_call, map_entries,
    },
};

/// Code for an iterator.
pub(super) struct Iteration {
    pub code: String,
    /// The representation of the items, or of the keys and values, which are pairs then.
    pub items: Vec<Type>,
}

impl<'a> Lowerer<'_, 'a> {
    /// Declares the struct for a kind of `Map` or `Set`.
    pub(super) fn collection_struct(&self, it: &Struct, public: &str, name: &str) -> String {
        let types: Vec<_> = it
            .fields
            .iter()
            .map(|field| self.representation(stored_element(field.ty)))
            .collect();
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
            let list = self.expression(object);
            let iterate = self.iterate_list(object, &list);
            return Some(Iteration {
                code: format!("{}.{iterate}", Ex::value(list.owned()).operand()),
                items: types,
            });
        }
        let collection = self.object_of(object, false);
        let iterator = iterator_call(it).filter(|_| !std::ptr::eq(it, object));
        let collection = if let Some((_, name)) = iterator {
            format!("{}.clone()", method_receiver(&collection, name))
        } else {
            let owned = Ex::value(collection.owned()).operand();
            match collection.ty {
                Type::Instance(ty) if ty.is_nullable => {
                    format!("{owned}.iterated({})?", quote(&self.describe(it)))
                }
                _ => owned,
            }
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

    /// The list that a loop goes through, if it can use the elements where they are, and how to
    /// check that there is one.
    pub(super) fn lent_list(&mut self, it: &ForOfStatement<'a>) -> Option<(Iteration, String)> {
        let analysis = &self.module.analysis;
        let (_, element) = analysis.list(&it.right)?;
        let element = stored_element(element);
        if element.is_copied() || !analysis.unchanged.contains(&it.node_id.get()) {
            return None;
        }
        let list = self.expression(&it.right);
        let code = match list.kind {
            Kind::Variable(Some(symbol)) if !self.module.scoping.symbol_is_mutated(symbol) => {
                list.by_ref()
            }
            _ if self.is_lasting(&list) => list.code.clone(),
            _ => list.owned(),
        };
        let check = match list.ty {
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
        match self.iteration(it) {
            Some(iteration) => Some(self.converted(iteration, ty)),
            None => self.generated_items(it, ty),
        }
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
    fn pairs(&mut self, it: &Expression<'a>, key: Type, value: Type) -> Option<String> {
        let Iteration { mut code, items } = self.iteration(it)?;
        if let [own_key, own_value] = items[..] {
            if self.representation(own_key) != self.representation(key)
                || self.representation(own_value) != self.representation(value)
            {
                let key = returned(own_key, "key".to_owned()).represented_as(key);
                let value = returned(own_value, "value".to_owned()).represented_as(value);
                let _ = write!(code, ".map(|(key, value)| ({key}, {value}))");
            }
            return Some(code);
        }
        let Type::Instance(entry) = items[0] else {
            return None;
        };
        let parts = [(0, key), (1, value)].map(|(index, ty)| {
            let part = self.element_of(entry, "entry", index);
            part.represented_as(ty)
        });
        let _ = write!(
            code,
            ".map(|entry| {{ let entry = entry.known(); ({}, {}) }})",
            parts[0], parts[1]
        );
        Some(code)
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
        let (key, value) = self.structure(ty.of).0.entry()?;
        let (key, value) = (stored_element(key), value.map(stored_element));
        let from = it.arguments.first().and_then(|it| it.as_expression());
        let entries = match (from, value) {
            (None, _) => "[]".to_owned(),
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
        let code = format!("js::Instance::<{name}>::with_entries({entries})");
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
        let object = self.object_of(&it.object, it.optional);
        let collection = method_receiver(&object, &it.property.name);
        Some(Ex::number(format!("{collection}.size()")).simple())
    }

    /// A call of a method of a `Map` or `Set`.
    pub(super) fn map_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let ((key, value), method) = self.module.analysis.map_call(it)?;
        let (key, value) = (stored_element(key), stored_element(value));
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let arguments = it.arguments.iter().filter_map(|it| it.as_expression());
        let arguments: Vec<_> = arguments.collect();
        let mut object = self.object_of(&member.object, member.optional);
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
                method_receiver(&object, name)
            );
            let is_set = self
                .module
                .analysis
                .collection(&member.object)
                .is_some_and(|(_, _, value)| value.is_none());
            let closure = self.closure(function, &[value, key], &|_| false, Type::Any);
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
        let map = method_receiver(&object, name);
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
                let ty = InstanceType {
                    is_nullable: false,
                    ..ty
                };
                Ex::instance(store, ty)
            }
            MapMethod::ForEach => return None,
        })
    }
}

//! Objects that are dictionaries, tuples, and what makes lists of Strings.

use std::fmt::Write as _;

use oxc_ast::ast::{
    Argument, BinaryExpression, CallExpression, ComputedMemberExpression, Expression,
    ForInStatement, IdentifierReference, ObjectExpression, StaticMemberExpression,
};
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};

use super::{
    Ex, Kind, Lowerer,
    collections::Iteration,
    expression::returned,
    quote,
    structs::{ElementAccess, method_receiver, stored_element, tag_as},
};
use crate::{
    analysis::Type,
    globals::Pattern,
    structs::{
        InstanceType, Items, ListMethod, MatchMethod, Part, Separator, StructId, from_entries,
        is_bare_object, match_call, name_variable, object_items, parts, plain_name, split_call,
    },
};

impl<'a> Lowerer<'_, 'a> {
    /// Whether the names of a dictionary's properties are all literals of the program.
    fn has_tags(&self, record: InstanceType) -> bool {
        let key = self.structure(record.of).0.entry().map(|(key, _)| key);
        matches!(key, Some(Type::Tag | Type::OptionalTag))
    }

    /// Whether its names are `js::IndexKey`s.
    fn is_numbered(&self, record: InstanceType) -> bool {
        self.structure(record.of).0.is_numbered
    }

    /// A name of a property of `record`, as a reference to what that takes for one.
    pub(super) fn record_key(&mut self, record: InstanceType, name: &Expression<'a>) -> String {
        let name = self.expression(name);
        if self.has_tags(record) {
            let tag = name.represented_as(Type::Tag);
            return if name.ty == Type::String {
                format!("&{tag}")
            } else {
                format!("&{tag}.or_name({})", super::tag_of("\"undefined\""))
            };
        }
        let is_numbered = self.is_numbered(record);
        match name.ty {
            Type::Number | Type::OptionalNumber if is_numbered => {
                format!("&js::IndexKey::from({})", name.code)
            }
            _ if is_numbered => format!("&js::IndexKey::from({})", text_key(&name)),
            _ => text_key(&name),
        }
    }

    /// `object[name]` for a struct whose fields have several types.
    pub(super) fn property_by_name(&mut self, it: &ComputedMemberExpression<'a>) -> Option<Ex> {
        let (mut of, _) = self.module.analysis.looked_up(it)?;
        let ty = self.type_by_name(of.of)?;
        of.is_nullable &= !it.optional;
        let mut object = self.object_of(&it.object, it.optional);
        self.keep(&mut object, &[&it.expression]);
        let (key, is_tag) = self.chosen_name(&it.expression);
        let reader = self.reader_by_name(of.of, is_tag, ty);
        let object = object.by_ref();
        if !of.is_nullable {
            return Some(returned(ty, format!("{reader}({object}, {key})?")));
        }
        let (place, chosen) = (self.temporary("object"), self.temporary("key"));
        let text = if is_tag {
            format!("{chosen}.text(&crate::TAGS).name()")
        } else {
            chosen.clone()
        };
        Some(returned(
            ty,
            format!(
                "{{ let ({place}, {chosen}) = ({object}, {key}); \
                 if {place}.is_nullish() {{ {place}.reading(&{text}.to_string())?; }} \
                 {reader}({place}.reading(\"\")?, {chosen})? }}"
            ),
        ))
    }

    /// `a[name] < b[name]` and so on for two such structs, which compares the fields as what they
    /// are.
    pub(super) fn compare_by_name(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        let is_order = it.operator.is_compare();
        let is_strict = matches!(
            it.operator,
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
        );
        let both = [&it.left, &it.right].map(|side| match side.get_inner_expression() {
            Expression::ComputedMemberExpression(it) if !it.optional => Some(&**it),
            _ => None,
        });
        let [Some(left), Some(right)] = both else {
            return None;
        };
        let (Expression::Identifier(name), Expression::Identifier(other)) =
            (&left.expression, &right.expression)
        else {
            return None;
        };
        let scoping = &self.module.scoping;
        let symbol = |id: &IdentifierReference<'_>| {
            let reference = scoping.get_reference(id.reference_id.get()?);
            reference.symbol_id()
        };
        let is_same = symbol(name).is_some() && symbol(name) == symbol(other);
        let analysis = &self.module.analysis;
        let (of, _) = analysis.looked_up(left)?;
        let is_known = is_same && analysis.looked_up(right)?.0 == of && !of.is_nullable;
        let is_plain = matches!(
            (&left.object, &right.object),
            (Expression::Identifier(_), Expression::Identifier(_))
        );
        if !is_known || !is_plain || !is_order && !is_strict {
            return None;
        }
        // Objects are compared by what they are, not by what they hold.
        let mut fields = self.structure(of.of).0.fields.iter();
        let holds_objects = |ty| matches!(ty, Type::Instance(_) | Type::Mixed(_));
        if is_strict && fields.any(|field| holds_objects(field.ty)) {
            return None;
        }
        let objects = [left, right].map(|it| self.expression(&it.object).by_ref());
        let (key, is_tag) = self.chosen_name(&left.expression);
        let compare = self.comparison_by_name(of.of, is_tag, it.operator);
        let [left, right] = objects;
        Some(Ex::boolean(format!("{compare}({left}, {right}, {key})?")))
    }

    /// The path of the function that does that.
    fn comparison_by_name(&mut self, of: StructId, is_tag: bool, by: BinaryOperator) -> String {
        if let Some(name) = self.by_name.get(&(of, is_tag, Some(by))) {
            return name.clone();
        }
        let ty = Type::Instance(InstanceType {
            of,
            is_nullable: false,
        });
        let mut code = String::new();
        let fields = self.structure(of).0.fields.iter();
        let fields: Vec<String> = fields.map(|it| it.name.clone()).collect();
        for (index, field) in fields.iter().enumerate() {
            let [left, right] = ["left", "right"].map(|name| {
                let object = Ex {
                    ty,
                    ..Ex::reference(name.to_owned())
                };
                self.field_access(of, index).read(&object)
            });
            let test = name_test(field, is_tag);
            let result = self.binary_operator(by, &left, &right).condition();
            let _ = write!(code, "if {test} {{ return Ok({result}); }} ");
        }
        let kind = self.representation(ty);
        // Neither has the property.
        let result = by == BinaryOperator::StrictEquality;
        let parameters = format!("left: &{kind}, right: &{kind}");
        self.add_by_name(
            (of, is_tag, Some(by)),
            &parameters,
            "bool",
            &code,
            &result.to_string(),
        )
    }

    /// Declares a function that does something with the fields that a name chooses, and returns its
    /// path.
    fn add_by_name(
        &mut self,
        key: (StructId, bool, Option<BinaryOperator>),
        parameters: &str,
        result: &str,
        code: &str,
        otherwise: &str,
    ) -> String {
        let (given, text) = if key.1 {
            ("js::Tag", "&name.text(&crate::TAGS).name()")
        } else {
            ("&js::JsString", "name")
        };
        let start = if key.2.is_some() {
            "compare_by_name"
        } else {
            "property_by_name"
        };
        let name = self.item_names.unique(start.to_owned());
        let _ = writeln!(
            self.items,
            "\n#[inline]\nfn {name}({parameters}, name: {given}) -> js::Completion<{result}> {{ \
             {code} js::missing({text})?; Ok({otherwise}) }}",
        );
        let name = format!("self::{name}");
        self.by_name.insert(key, name.clone());
        name
    }

    /// The code for such a name, and whether that is a tag or a reference to a String.
    fn chosen_name(&mut self, name: &Expression<'a>) -> (String, bool) {
        let name = self.expression(name);
        if name.tag.is_none() {
            return (text_key(&name), false);
        }
        let tag = name.represented_as(Type::Tag);
        let key = match name.ty {
            Type::String => tag,
            _ => format!("{tag}.or_name({})", super::tag_of("\"undefined\"")),
        };
        (key, true)
    }

    /// What a field that such a name chooses evaluates to.
    fn type_by_name(&self, of: StructId) -> Option<Type> {
        Some(super::structs::stored(
            self.structure(of).0.by_name?.or_undefined(),
        ))
    }

    /// The path of the function that reads it, given a tag or a reference to a String.
    fn reader_by_name(&mut self, of: StructId, is_tag: bool, ty: Type) -> String {
        if let Some(name) = self.by_name.get(&(of, is_tag, None)) {
            return name.clone();
        }
        let object = Type::Instance(InstanceType {
            of,
            is_nullable: false,
        });
        let object = Ex {
            ty: object,
            ..Ex::reference("object".to_owned())
        };
        let mut code = String::new();
        for (index, field) in self.structure(of).0.fields.iter().enumerate() {
            let test = name_test(&field.name, is_tag);
            let value = self.field_access(of, index).read(&object);
            let value = value.represented_as(ty);
            let _ = write!(code, "if {test} {{ return Ok({value}); }} ");
        }
        let (kind, result) = (self.representation(object.ty), self.representation(ty));
        let parameters = format!("object: &{kind}");
        let key = (of, is_tag, None);
        self.add_by_name(key, &parameters, &result, &code, super::undefined(ty))
    }

    /// The same for a name that is in the program.
    pub(super) fn plain_key(&self, record: InstanceType, name: &str) -> String {
        if self.has_tags(record) {
            return format!("&{}", super::tag_of(&quote(name)));
        }
        let text = format!("&js::text!({})", quote(name));
        if self.is_numbered(record) {
            return format!("&js::IndexKey::from({text})");
        }
        text
    }

    /// The same as code that can be used more than once, before `later` is evaluated.
    pub(super) fn record_place(
        &mut self,
        record: InstanceType,
        name: &Expression<'a>,
        later: &[&Expression<'a>],
        out: &mut String,
    ) -> String {
        let is_made = self.has_tags(record) || self.is_numbered(record);
        if self.type_of(name) == Type::String && !is_made {
            let mut value = self.expression(name);
            self.keep(&mut value, later);
            if matches!(value.kind, Kind::Variable(_) | Kind::Reference) {
                return value.string_ref();
            }
        }
        let code = self.record_key(record, name);
        let key = self.temporary("key");
        let copy = if is_made { "" } else { ".clone()" };
        let _ = write!(out, "let {key} = {}{copy};", code.trim_start_matches('&'));
        format!("&{key}")
    }

    /// What a loop over the names of a dictionary's properties gives its variable.
    pub(super) fn name_bound(&self, it: &ForInStatement<'a>, name: &str) -> Ex {
        let record = self.module.analysis.record(&it.right);
        if record.is_some_and(|(record, _)| self.has_tags(record)) {
            return tag_as(Type::String, name.to_owned());
        }
        if record.is_some_and(|(record, _)| self.is_numbered(record)) {
            return Ex::string(format!("{name}.text()")).pure();
        }
        Ex::string(format!("{name}.known_string()")).pure()
    }

    /// `record.name`.
    pub(super) fn named_entry(&mut self, it: &StaticMemberExpression<'a>) -> Option<Ex> {
        let access = self.named_access(it)?;
        let object = self.object_of(&it.object, it.optional);
        Some(access.read_from(&object))
    }

    /// How that names a property.
    pub(super) fn named_access(&self, it: &StaticMemberExpression<'a>) -> Option<ElementAccess> {
        let name = plain_name(it)?;
        let (mut list, element) = self.module.analysis.record(&it.object)?;
        list.is_nullable &= !it.optional;
        Some(ElementAccess {
            list,
            element,
            index: self.plain_key(list, name),
            is_record: true,
            view: None,
        })
    }

    /// The property of a dictionary that a pattern names.
    pub(super) fn entry_named(&self, record: &Ex, name: &str) -> Ex {
        let Type::Instance(list) = record.ty else {
            unreachable!("it is a dictionary");
        };
        let value = self
            .structure(list.of)
            .0
            .entry()
            .and_then(|(_, value)| value);
        let access = ElementAccess {
            list,
            element: value.unwrap_or(Type::Any),
            index: self.plain_key(list, name),
            is_record: true,
            view: None,
        };
        access.read_from(record)
    }

    /// `name in record`.
    pub(super) fn record_has(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        if it.operator != BinaryOperator::In {
            return None;
        }
        let (record, _) = self.module.analysis.record(&it.right)?;
        let mut code = "{ ".to_owned();
        let name = self.record_place(record, &it.left, &[&it.right], &mut code);
        let right = self.expression(&it.right).operand();
        let check = if record.is_nullable { "?" } else { "" };
        let _ = write!(code, "{right}.has_property({name}){check} }}");
        Some(Ex::boolean(code))
    }

    /// `Object.hasOwn(record, name)` or `record.hasOwnProperty(name)`.
    pub(super) fn own_test(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let (object, name) = self.module.analysis.own_test(it)?;
        let (ty, _) = self.module.analysis.record(object)?;
        let mut record = self.expression(object);
        self.keep(&mut record, &[name]);
        let is_method = it.arguments.len() == 1;
        let is_nullable = matches!(record.ty, Type::Instance(ty) if ty.is_nullable);
        let record = if is_method {
            method_receiver(&record, "hasOwnProperty")
        } else {
            record.operand()
        };
        let name = self.record_key(ty, name);
        if is_method {
            let callee = quote(&self.describe(&it.callee));
            let code = format!("{record}.calls_has_own({name}, {callee})?");
            return Some(Ex::boolean(code).simple());
        }
        let check = if is_nullable { "?" } else { "" };
        Some(Ex::boolean(format!("{record}.has_own({name}){check}")).simple())
    }

    /// `delete record[name]` or `delete record.name`.
    pub(super) fn delete_entry(&mut self, argument: &Expression<'a>) -> Option<Ex> {
        let (object, is_optional) = match argument {
            Expression::StaticMemberExpression(it) => {
                plain_name(it)?;
                (&it.object, it.optional)
            }
            Expression::ComputedMemberExpression(it) => (&it.object, it.optional),
            _ => return None,
        };
        let (mut ty, _) = self.module.analysis.record(object)?;
        ty.is_nullable &= !is_optional;
        let mut record = self.object_of(object, is_optional);
        let name = match argument {
            Expression::ComputedMemberExpression(it) => {
                self.keep(&mut record, &[&it.expression]);
                self.record_key(ty, &it.expression)
            }
            Expression::StaticMemberExpression(it) => self.plain_key(ty, &it.property.name),
            _ => return None,
        };
        let check = if ty.is_nullable { "?" } else { "" };
        let record = record.operand();
        Some(Ex::boolean(format!("{record}.delete_property({name}){check}")).simple())
    }

    /// An object literal that makes a dictionary.
    pub(super) fn record_literal(&mut self, it: &ObjectExpression<'a>, ty: InstanceType) -> Ex {
        let name = self.type_name(ty.of);
        let element = self.structure(ty.of).0.entry().and_then(|(_, value)| value);
        let stored = stored_element(element.unwrap_or(Type::Any));
        if let Some(record) = self.renewed_record(it, ty, stored) {
            return record;
        }
        let record = self.temporary("record");
        let empty = format!("js::Instance::<{name}>::with_properties([])?");
        let mut all = parts(it).unwrap_or_default().into_iter().peekable();
        // Copying a dictionary is faster than adding each of its entries.
        let copied = all.next_if(|it| {
            matches!(it, Part::Spread(from)
                if matches!(self.type_of(from), Type::Instance(from) if from.of == ty.of))
        });
        let first = match copied {
            Some(Part::Spread(from)) => {
                let from = self.expression(from);
                let object = from.operand();
                match from.ty {
                    Type::Instance(from) if from.is_nullable => format!(
                        "match {object}.object() {{ Some(it) => it.spread(), None => {empty} }}"
                    ),
                    _ => format!("{object}.spread()"),
                }
            }
            _ => empty.clone(),
        };
        let mut code = format!("{{ let {record} = {first}; ");
        for part in all {
            let (key, value) = match part {
                Part::Property(name, value) => (self.plain_key(ty, name), value),
                Part::Computed(name, value) => {
                    (self.record_place(ty, name, &[value], &mut code), value)
                }
                Part::Spread(from) => {
                    let from = self.expression(from);
                    let read = if self.has_tags(ty) {
                        "|key, value| (*key, value.clone())"
                    } else if self.is_numbered(ty) {
                        "|key, value| (key.clone(), value.clone())"
                    } else {
                        "|key, value| (key.known_text().clone(), value.clone())"
                    };
                    let properties = record_properties(read, &from);
                    let _ = write!(
                        code,
                        "for (key, value) in {properties} {{ {record}.set_property(&key, value)?; }} "
                    );
                    continue;
                }
            };
            let value = self.expression(value).represented_as(stored);
            let _ = write!(code, "{record}.set_property({key}, {value})?; ");
        }
        let _ = write!(code, "{record} }}");
        if it.properties.is_empty() {
            code = empty;
        }
        Ex::instance(code, ty)
    }

    /// `Object.create(null)`, if that makes a dictionary.
    pub(super) fn bare_record(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        if !is_bare_object(it) {
            return None;
        }
        let ty = *self.module.analysis.structs.types.get(&it.node_id.get())?;
        let name = self.type_name(ty.of);
        Some(Ex::instance(format!("js::Instance::<{name}>::bare()"), ty))
    }

    /// `Object.fromEntries(entries)`, if that makes a dictionary.
    pub(super) fn record_from(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let from = from_entries(it)?;
        let Some(&ty) = self.module.analysis.structs.types.get(&it.node_id.get()) else {
            // This leaves lists alone, so nothing else would do.
            self.module.analysis.list(from)?;
            let pairs = self.pairs(from, Type::OptionalString, Type::Any)?;
            return Some(Ex::value(format!("js::object_from_pairs({pairs})?")));
        };
        let (key, value) = self.structure(ty.of).0.entry()?;
        let named = |given| match given {
            Type::Number | Type::Integer => Type::Number,
            Type::OptionalNumber | Type::OptionalInteger => Type::OptionalNumber,
            _ => stored_element(key),
        };
        let (entries, given) = self.pairs_named(from, &named, stored_element(value?))?;
        let is_number = matches!(given, Type::Number | Type::OptionalNumber);
        let name = if is_number && self.is_numbered(ty) {
            "js::IndexKey::from(key)".to_owned()
        } else if is_number {
            "js::IndexKey::from(key).text()".to_owned()
        } else if self.has_tags(ty) {
            format!("key.or_name({})", super::tag_of("\"undefined\""))
        } else if self.is_numbered(ty) {
            "js::IndexKey::from(&key.or_undefined())".to_owned()
        } else {
            "key.or_undefined()".to_owned()
        };
        let struct_name = self.type_name(ty.of);
        let code = format!(
            "js::Instance::<{struct_name}>::with_properties({entries}.map(|(key, value)| ({name}, value)))?"
        );
        Some(Ex::instance(code, ty))
    }

    /// What JSON and `console.log` need of a dictionary.
    pub(super) fn record_uses(&self, id: StructId) -> String {
        let structure = self.structure(id).0;
        let name = self.type_name(id);
        let mut out = String::new();
        if structure.is_written {
            let _ = write!(
                out,
                "\nimpl js::ToJsonStruct for {name} {{
                    fn write_instance(&self, out: &mut js::JsonWriter) -> js::Completion<()> {{
                        self.table.write_to(out)
                    }}
                }}\n"
            );
        }
        if structure.is_shown {
            let _ = write!(
                out,
                "\nimpl js::CopyStruct for {name} {{
                    fn empty(&self) -> js::Object {{
                        self.table.empty_object()
                    }}
                    fn fill(&self, object: &js::Object, copies: &mut js::Copies) {{
                        self.table.copy_to(object, copies);
                    }}
                }}\n"
            );
        }
        out
    }

    /// Code that makes a tuple of a key and a value, which `items` are, for a list of those.
    pub(super) fn entry_tuple(&self, items: &[Type], ty: Type) -> Option<String> {
        let (Type::Instance(tuple), [key, value]) = (ty, items) else {
            return None;
        };
        let fields = 0..self.structure(tuple.of).0.fields.len();
        let values = fields.map(|index| {
            let stored = self.field_access(tuple.of, index).stored();
            match index {
                0 => returned(*key, "key".to_owned()).represented_as(stored),
                1 => returned(*value, "value".to_owned()).represented_as(stored),
                _ => "::std::default::Default::default()".to_owned(),
            }
        });
        let values = values.collect::<Vec<_>>().join(", ");
        let tuple = InstanceType {
            is_nullable: false,
            ..tuple
        };
        let new = self.maker(tuple.of);
        Some(Ex::instance(format!("{new}({values})"), tuple).represented_as(ty))
    }

    /// `Object.entries(record)` and the like as a list.
    pub(super) fn items_list(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let (object, items) = object_items(it)?;
        let ty = *self.module.analysis.structs.types.get(&it.node_id.get())?;
        let element = stored_element(self.element_type(ty)?);
        if let Some(of) = self.module.analysis.listed_object(object) {
            return self.listed(object, items, of, (ty, element));
        }
        let record = match self.module.analysis.record(object) {
            Some((record, _)) => self.iterated_record(object, record, items),
            None if items == Items::Entries => Iteration {
                code: format!("js::object_pairs({})?", self.expression(object).by_ref()),
                items: vec![Type::String, Type::Any],
            },
            None => Iteration {
                code: format!(
                    "js::object_names({})?.into_iter()",
                    self.expression(object).by_ref()
                ),
                items: vec![Type::String],
            },
        };
        let items = self.converted(record, element);
        let name = self.type_name(ty.of);
        let code = format!("js::Instance::<{name}>::collected({items}.collect())");
        Some(Ex::instance(code, ty))
    }

    /// The same for an object with fields.
    fn listed(
        &mut self,
        object: &Expression<'a>,
        items: Items,
        of: StructId,
        (list, element): (InstanceType, Type),
    ) -> Option<Ex> {
        let object = self.expression(object);
        let name = self.temporary("object");
        let inside = Ex {
            ty: object.ty,
            ..Ex::reference(name.clone())
        };
        let mut listed = Vec::new();
        for (index, field) in self.structure(of).0.fields.iter().enumerate() {
            let key = Ex {
                text: field.name.is_ascii().then(|| quote(&field.name)),
                ..Ex::string(format!("js::text!({})", quote(&field.name))).pure()
            };
            let value = self.field_access(of, index).read(&inside);
            listed.push(match items {
                Items::Keys => key.represented_as(element),
                Items::Entries => {
                    let Type::Instance(tuple) = element else {
                        return None;
                    };
                    let part = |index, it: &Ex| {
                        it.represented_as(self.field_access(tuple.of, index).stored())
                    };
                    let count = self.structure(tuple.of).0.fields.len();
                    let parts = (0..count).map(|index| match index {
                        0 => part(0, &key),
                        1 => part(1, &value),
                        _ => "::std::default::Default::default()".to_owned(),
                    });
                    let parts = parts.collect::<Vec<_>>().join(", ");
                    let tuple = InstanceType {
                        is_nullable: false,
                        ..tuple
                    };
                    let new = self.maker(tuple.of);
                    Ex::instance(format!("{new}({parts})"), tuple).represented_as(element)
                }
                _ => value.represented_as(element),
            });
        }
        let (object, new) = (object.by_ref(), self.maker(list.of));
        let listed = listed.join(", ");
        let code = format!("{{ let {name} = {object}; {new}([{listed}]) }}");
        Some(Ex::instance(code, list))
    }

    /// `text.split(separator)`, if that makes a list of Strings.
    pub(super) fn split(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let (text, separator) = split_call(it)?;
        let ty = *self.module.analysis.structs.types.get(&it.node_id.get())?;
        self.element_type(ty)?;
        let parts = match separator {
            Separator::Text(separator) => {
                let operands = self.operands(&[text, separator]);
                if operands[1].ty == Type::Any {
                    let is_remembered = self.module.analysis.changes.last_match;
                    let (text, separator) = (split_ref(&operands[0]), operands[1].by_ref());
                    format!("js::regexp_split_in({separator}, {text}, {is_remembered})?")
                } else {
                    let text = split_text(&operands[0]);
                    let separator = match operands[1].ty {
                        Type::String => operands[1].string_ref(),
                        _ => format!("&{}", operands[1].represented_as(Type::String)),
                    };
                    format!("{text}.split({separator})")
                }
            }
            Separator::Pattern(pattern) => {
                let is_remembered = self.module.analysis.changes.last_match;
                let text = split_ref(&self.expression(text));
                let pattern = self.regexp(&pattern.source, &pattern.flags);
                format!("js::regexp_split!({pattern}, {text}, {is_remembered})?")
            }
        };
        let name = self.type_name(ty.of);
        let code = format!("js::Instance::<{name}>::collected({parts})");
        Some(Ex::instance(code, ty))
    }

    /// The Strings that `text.split(separator)` or `Object.keys(object)` gives as an iterator,
    /// where nothing else needs the list, with the type of its elements.
    pub(super) fn texts(&mut self, it: &Expression<'a>) -> Option<(String, Type)> {
        if let Some((object, element)) = self.names_of(it) {
            let object = self.expression(object).by_ref();
            return Some((format!("js::names_of({object})?"), element));
        }
        let (text, separator, element) = self.split_of(it)?;
        let operands = self.operands(&[text, separator]);
        let (text, separator) = (split_text(&operands[0]), operands[1].string_ref());
        Some((format!("{text}.parts({separator})"), element))
    }

    /// Whether [`Self::texts`] can give the elements of an expression.
    pub(super) fn has_texts(&self, it: &Expression<'a>) -> bool {
        self.names_of(it).is_some() || self.split_of(it).is_some()
    }

    /// The object of `Object.keys(object)` with names that are only known when the program runs,
    /// and the type of the elements.
    fn names_of<'e>(&self, it: &'e Expression<'a>) -> Option<(&'e Expression<'a>, Type)> {
        let Expression::CallExpression(call) = it.get_inner_expression() else {
            return None;
        };
        let (object, Items::Keys) = object_items(call)? else {
            return None;
        };
        let analysis = &self.module.analysis;
        let ty = *analysis.structs.types.get(&call.node_id.get())?;
        let element = stored_element(self.element_type(ty)?);
        let is_dynamic =
            analysis.record(object).is_none() && analysis.listed_object(object).is_none();
        (is_dynamic && element == Type::OptionalString).then_some((object, element))
    }

    /// The text and separator of `text.split(separator)` with Strings, and the type of the
    /// elements.
    fn split_of<'e>(
        &self,
        it: &'e Expression<'a>,
    ) -> Option<(&'e Expression<'a>, &'e Expression<'a>, Type)> {
        let Expression::CallExpression(call) = it.get_inner_expression() else {
            return None;
        };
        let (text, Separator::Text(separator)) = split_call(call)? else {
            return None;
        };
        let ty = *self
            .module
            .analysis
            .structs
            .types
            .get(&call.node_id.get())?;
        let element = stored_element(self.element_type(ty)?);
        (element == Type::OptionalString && self.type_of(separator) == Type::String)
            .then_some((text, separator, element))
    }

    /// A call of a method of `text.split(separator)` or `Object.keys(object)` that needs no list.
    pub(super) fn parts_call(
        &mut self,
        it: &CallExpression<'a>,
        method: ListMethod,
        (ty, element): (InstanceType, Type),
    ) -> Option<Ex> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        if it.optional || member.optional {
            return None;
        }
        let read = match (method, &it.arguments[..]) {
            (ListMethod::At, [Argument::NumericLiteral(index)]) => {
                format!("part_at({})", whole_index(index.value)?)
            }
            (ListMethod::At, [Argument::UnaryExpression(index)])
                if index.operator == UnaryOperator::UnaryNegation
                    && matches!(&index.argument, Expression::NumericLiteral(it) if whole_index(it.value) == Some(1)) =>
            {
                "last_part()".to_owned()
            }
            (ListMethod::Pop, []) => "last_part()".to_owned(),
            (ListMethod::Shift, []) => "part_at(0)".to_owned(),
            (ListMethod::Map | ListMethod::Filter | ListMethod::ForEach, [function])
                if takes_two(function)
                    // Not to an array, which `map` of a list can also make.
                    && (method != ListMethod::Map
                        || self.module.analysis.structs.types.contains_key(&it.node_id.get()))
                    && self.module.analysis.given_function(it).is_none()
                    && !self.module.analysis.gives_tasks(function.to_expression()) =>
            {
                let (parts, _) = self.texts(&member.object)?;
                return self.callback_call(it, &Ex::value(parts), ty, element, true);
            }
            _ => return None,
        };
        let (parts, element) = self.texts(&member.object)?;
        Some(returned(element, format!("{parts}.{read}")))
    }

    /// `text.split(separator)[index]` and the like, which need no list.
    pub(super) fn part_at(&mut self, it: &ComputedMemberExpression<'a>) -> Option<Ex> {
        let Expression::NumericLiteral(index) = &it.expression else {
            return None;
        };
        let index = whole_index(index.value).filter(|_| !it.optional)?;
        let (parts, element) = self.texts(&it.object)?;
        Some(returned(element, format!("{parts}.part_at({index})")))
    }

    /// The pattern, the flags and the matcher of a regular expression, as the macros take them.
    pub(super) fn regexp(&mut self, source: &str, flags: &str) -> String {
        let key = (source.to_owned(), flags.to_owned());
        if let Some(known) = self.regexps.get(&key) {
            return known.clone();
        }
        let name = self
            .item_names
            .unique(format!("matches_{}", self.regexps.len() + 1));
        let matcher = crate::regexps::matcher(&name, source, flags);
        let mut code = format!("{}, {}, ", quote(source), quote(flags));
        if let Some(matcher) = matcher {
            let shown = format!("/{source}/{flags}").replace(['\n', '\r'], " ");
            let _ = write!(self.items, "\n#[doc = {}]\n{}", quote(&shown), matcher.item);
            let _ = write!(code, "Some({})", matcher.value);
        } else {
            code.push_str("None");
        }
        self.regexps.insert(key, code.clone());
        code
    }

    /// `text.match(pattern)` or `pattern.exec(text)`, if that makes a list of Strings or `null`,
    /// or `text.matchAll(pattern)` as a list of such lists.
    pub(super) fn matched(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let call = match_call(it)?;
        let ty = *self.module.analysis.structs.types.get(&it.node_id.get())?;
        let element = stored_element(self.element_type(ty)?);
        let is_exec = call.method == MatchMethod::Exec;
        let (function, name) = match call.method {
            MatchMethod::Exec => ("exec", "exec"),
            MatchMethod::Match => ("match", "match"),
            MatchMethod::MatchAll => ("match_all", "matchAll"),
        };
        let as_text = |text: &Ex| match text.ty {
            Type::String => text.string_ref(),
            Type::OptionalString if !is_exec => {
                format!("{}.reading({})?", text.operand(), quote(name))
            }
            _ => format!("&{}", text.converted("to_string")),
        };
        let is_remembered = self.module.analysis.changes.last_match;
        let last = match call.method {
            MatchMethod::MatchAll => String::new(),
            _ => format!(", {is_remembered}"),
        };
        let found = if let Expression::RegExpLiteral(pattern) = call.pattern {
            let text = self.expression(call.text);
            let text = as_text(&text);
            let pattern = Pattern::new(pattern);
            let pattern = self.regexp(&pattern.source, &pattern.flags);
            format!("js::regexp_{function}!({pattern}, {text}{last})?")
        } else if let Some((symbol, text)) =
            self.module.analysis.held_exec(&self.module.scoping, it)
        {
            let text = self.expression(text);
            let text = as_text(&text);
            let pattern = self.held_pattern(symbol)?;
            format!("{pattern}.exec({text}{last})")
        } else {
            let (pattern, text) = if is_exec {
                let operands = self.operands(&[call.pattern, call.text]);
                (operands[0].by_ref(), as_text(&operands[1]))
            } else {
                let operands = self.operands(&[call.text, call.pattern]);
                (operands[1].by_ref(), as_text(&operands[0]))
            };
            format!("js::regexp_{function}_in({pattern}, {text}{last})?")
        };
        let name = self.type_name(ty.of);
        let code = if call.method == MatchMethod::MatchAll {
            let Type::Instance(of) = element else {
                return None;
            };
            let of = InstanceType {
                is_nullable: false,
                ..of
            };
            let inside = self.type_name(of.of);
            let one = Ex::instance(format!("js::Instance::<{inside}>::collected(found)"), of);
            let one = one.represented_as(element);
            format!(
                "js::Instance::<{name}>::collected({found}.into_iter().map(|found| {one}).collect())"
            )
        } else {
            format!("js::Instance::<{name}>::found({found})")
        };
        Some(Ex::instance(code, ty))
    }

    /// The start of a loop over the names of a dictionary's properties: code before it, the
    /// iterator, and a condition for whether the property called `name` still exists.
    pub(super) fn names_loop(
        &mut self,
        it: &ForInStatement<'a>,
        name: &str,
    ) -> Option<(String, String, String)> {
        name_variable(it)?;
        let (ty, _) = self.module.analysis.record(&it.right)?;
        let object = self.expression(&it.right).owned();
        let record = self.unique("record");
        let start = format!("let {record} = {object};");
        let read = "|key, _| key.clone()";
        let (names, check) = if ty.is_nullable {
            let names =
                format!("{record}.object().map(|it| it.properties({read})).unwrap_or_default()");
            (names, "?")
        } else {
            (format!("{record}.properties({read})"), "")
        };
        let key = if self.has_tags(ty) || self.is_numbered(ty) {
            format!("&{name}")
        } else {
            format!("{name}.known_text()")
        };
        let test = format!("{record}.has_own({key}){check}");
        Some((start, names, test))
    }

    /// Goes through the names, values or both of a dictionary.
    pub(super) fn iterated_record(
        &mut self,
        object: &Expression<'a>,
        record: InstanceType,
        items: Items,
    ) -> Iteration {
        let entry = self.structure(record.of).0.entry();
        let (key, value) = entry.unwrap_or((Type::Any, None));
        let types = vec![
            stored_element(key),
            stored_element(value.unwrap_or(Type::Any)),
        ];
        let is_numbered = self.is_numbered(record);
        let (read, items) = match items {
            Items::Entries if is_numbered => (
                "|key, value| (js::OptionalString::from(key.text()), value.clone())",
                types,
            ),
            Items::Entries => ("|key, value| (key.clone(), value.clone())", types),
            Items::Values => ("|_, value| value.clone()", vec![types[1]]),
            _ if is_numbered => (
                "|key, _| js::OptionalString::from(key.text())",
                vec![types[0]],
            ),
            _ => ("|key, _| key.clone()", vec![types[0]]),
        };
        let object = self.expression(object);
        Iteration {
            code: record_properties(read, &object),
            items,
        }
    }
}

/// A Number that is a small index.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it is checked"
)]
fn whole_index(index: f64) -> Option<u32> {
    (index.fract() == 0.0 && (0.0..1000.0).contains(&index)).then_some(index as u32)
}

/// Whether a function written there can't use a third argument, which is the list.
fn takes_two(function: &Argument<'_>) -> bool {
    matches!(
        function,
        Argument::ArrowFunctionExpression(it)
            if it.params.rest.is_none() && it.params.items.len() <= 2
    )
}

/// The String that `split` is called on, which throws for `undefined`.
fn split_text(text: &Ex) -> String {
    match text.ty {
        Type::String => text.operand(),
        Type::Tag => format!("({})", text.represented_as(Type::String)),
        _ => {
            let place = match text.ty {
                Type::OptionalString => text.operand(),
                _ => format!("({})", text.represented_as(Type::OptionalString)),
            };
            format!("{place}.reading(\"split\")?")
        }
    }
}

/// The same as a reference to it.
fn split_ref(text: &Ex) -> String {
    match text.ty {
        Type::String => text.string_ref(),
        Type::Tag => format!("&{}", split_text(text)),
        _ => split_text(text),
    }
}

/// The properties of a dictionary, as `read` gives them. Spreading one that is `null` or
/// `undefined` gives none.
fn record_properties(read: &str, record: &Ex) -> String {
    let object = record.operand();
    if matches!(record.ty, Type::Instance(ty) if ty.is_nullable) {
        format!("{object}.object().map(|it| it.properties({read})).unwrap_or_default()")
    } else {
        format!("{object}.properties({read})")
    }
}

/// A name of a property as a reference to a String.
fn text_key(name: &Ex) -> String {
    match name.ty {
        Type::String => name.looked_ref(),
        Type::Number => Ex::number_text(&name.code).looked_ref(),
        Type::OptionalString => format!("&{}.name()", name.operand()),
        _ => format!("&{}", name.converted("to_string")),
    }
}

/// Whether `name`, a tag or a reference to a String, is that of a field.
fn name_test(field: &str, is_tag: bool) -> String {
    let text = quote(field);
    if is_tag {
        format!("name == {}", super::tag_of(&text))
    } else {
        format!("name.is({text})")
    }
}

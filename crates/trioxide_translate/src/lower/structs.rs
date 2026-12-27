//! Classes that are Rust structs, and their instances.

use std::fmt::Write as _;

use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, AssignmentTarget, BinaryExpression,
    BindingPattern, BlockStatement, CallExpression, Class, ClassElement, ComputedMemberExpression,
    Expression, IfStatement, LogicalExpression, NewExpression, ObjectExpression, PropertyKey,
    Statement, StaticMemberExpression,
};
use oxc_span::GetSpan as _;
use oxc_syntax::{
    node::NodeId,
    operator::{BinaryOperator, LogicalOperator},
    symbol::SymbolId,
};

use super::{
    Body, Ex, Integer, Kind, Lasts, Lender, Lowerer, Stored, argument_expressions,
    expression::returned, list_views::ElementView, quote, tag_of, undefined,
};
use crate::{
    analysis::{Capture, FrameId, Storage, Type},
    declared::untyped_name,
    integers::Range,
    names::Names,
    older_fields::function_name,
    patterns,
    structs::{
        ErrorStatement, Form, INDEXES, InstanceTest, InstanceType, Items, ListMethod, Others, Part,
        Place, Struct, StructClass, StructId, Taken, element_name, implied_call_at, object_assign,
        object_items, parts, property_name, taken_apart,
    },
};
use trioxide_types::BuiltInClass;

/// The field with the enum.
pub(super) const VARIANT: &str = "variant";

/// Names that generated code or Rust's prelude gives a meaning.
const TAKEN: &[&str] = &["Self", "Box", "Option", "Result", "String", "Vec"];

/// The Rust names of a struct and what belongs to it.
#[derive(Debug)]
pub(super) struct StructNames {
    pub name: String,
    pub fields: Vec<String>,
    /// The function that makes an instance.
    pub new: String,
    /// The variable that says whether its only class is declared, if that is checked.
    declared: Option<String>,
    /// The variable for what the objects that stand for its instances have in common, if it is of
    /// one class.
    objects: String,
    /// Those of the classes, if there are several.
    pub classes: Vec<ClassNames>,
    /// That of the enum with some of the fields.
    pub(super) kinds: String,
    pub(super) variants: Vec<VariantNames>,
}

/// The class that isn't the program's that one extends, directly or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Native {
    Nothing,
    Error,
    Emitter,
    Collection,
}

/// The names for one of the variants of the enum in a struct.
#[derive(Debug)]
pub(super) struct VariantNames {
    pub(super) name: String,
    /// The function that makes an instance.
    pub(super) new: String,
    /// As `StructNames::objects`, for its objects.
    objects: String,
}

/// The names of the functions of one of the classes that share a struct.
#[derive(Debug)]
pub(super) struct ClassNames {
    /// Makes an instance.
    new: String,
    /// Runs the constructor and the fields' initialisers for an instance.
    init: String,
    /// Runs only the fields' initialisers.
    fields: String,
    /// Runs the constructor of `EventEmitter`, for a class that extends that.
    start: String,
    /// The variable that says whether the class is declared, if that is checked.
    declared: Option<String>,
    /// The variable for what the objects that stand for its instances have in common.
    objects: String,
}

/// Chooses the name of that variable.
fn objects_name(class: &str, items: &mut Names) -> String {
    let snake = crate::names::snake_case(class);
    items.unique(format!("{}_OBJECTS", snake.to_uppercase()))
}

/// Chooses the name of the variable that says whether a class is declared, if that is checked.
fn declared_name(class: &StructClass, items: &mut Names) -> Option<String> {
    let snake = crate::names::snake_case(&class.name);
    let name = || items.unique(format!("{}_DECLARED", snake.to_uppercase()));
    class.is_checked.then(name)
}

impl ClassNames {
    /// Chooses names that aren't in `items` yet, and adds them.
    pub fn new(class: &StructClass, items: &mut Names) -> Self {
        let mut name = |suffix: &str| items.variable(&format!("{}_{suffix}", class.name));
        Self {
            new: name("new"),
            init: name("init"),
            fields: name("fields"),
            start: name("start"),
            declared: declared_name(class, items),
            objects: objects_name(&class.name, items),
        }
    }
}

impl StructNames {
    /// Whether one of its Rust fields has this name.
    pub fn has(&self, field: &str) -> bool {
        let own = [
            "header", "face", "late", "class", "carrier", "error", VARIANT,
        ];
        own.contains(&field) || self.fields.iter().any(|it| it == field)
    }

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
        if structure.is_opened {
            fields.unique("face".to_owned());
        }
        if structure.has_late_fields() {
            fields.unique("late".to_owned());
        }
        if structure.is_family() {
            fields.unique("class".to_owned());
        }
        if structure.boxing.is_some() {
            fields.unique("carrier".to_owned());
        }
        if structure.is_error() {
            fields.unique("error".to_owned());
        }
        if !structure.variants.is_empty() {
            fields.unique(VARIANT.to_owned());
        }
        let names = structure.fields.iter();
        let mut own = Names::default();
        let mut variants = Vec::new();
        let mut kinds = String::new();
        if !structure.variants.is_empty() {
            kinds = items.unique(format!("{name}Kind"));
            for variant in &structure.variants {
                let text = variant.tag.as_deref().unwrap_or("variant");
                let snake = crate::names::snake_case(text);
                let name: String = snake.split('_').map(capitalized).collect();
                let name = if name.starts_with(char::is_alphabetic) && name != "Self" {
                    name
                } else {
                    format!("Variant{name}")
                };
                variants.push(VariantNames {
                    name: own.unique(name),
                    new: items.variable(&format!("{}_new_{snake}", structure.name)),
                    objects: objects_name(&structure.name, items),
                });
            }
        }
        Self {
            kinds,
            variants,
            name: items.unique(name),
            fields: names.map(|field| fields.variable(&field.name)).collect(),
            new: if structure.called.is_some() {
                items.variable(&structure.name)
            } else if structure.only.is_some() {
                items.variable(&format!("{}_code", structure.name))
            } else if structure.is_family() {
                String::new()
            } else {
                items.variable(&format!("{}_new", structure.name))
            },
            declared: match &*structure.classes {
                [class] => declared_name(class, items),
                _ => None,
            },
            objects: objects_name(&structure.name, items),
            classes: Vec::new(),
        }
    }
}

fn capitalized(word: &str) -> String {
    let mut characters = word.chars();
    let first = characters.next().into_iter();
    let first = first.flat_map(char::to_uppercase);
    first.chain(characters).collect()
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
    pub is_tag: bool,
    pub is_fixed: bool,
    pub is_nested: bool,
    /// Whether nothing changes it while the program uses the value that is read here.
    pub is_lent: bool,
    pub range: Option<Range>,
    pub place: Place,
    /// Its number, if the object that stands for an instance only has it once it is assigned.
    pub late: Option<usize>,
    /// Whether it is one of the instance whose constructor runs, which nothing may refer to yet.
    pub is_starting: bool,
}

/// The getter and setter of a property of an instance.
pub(super) struct Accessor {
    /// The assignment or update.
    call: NodeId,
    /// The member expression.
    member: NodeId,
    of: InstanceType,
    name: String,
}

impl FieldAccess {
    /// Whether it is a Number that is stored as an integer.
    fn is_integer(&self) -> bool {
        self.ty == Type::Number && self.range.is_some()
    }

    /// The instance that code which can be the receiver of a method evaluates to.
    fn receiver(&self, object: &str) -> String {
        if self.object.is_nullable {
            format!("{object}.reading({})?", self.key)
        } else {
            object.to_owned()
        }
    }

    /// The method that reads it if it isn't in the struct itself.
    fn method(&self) -> String {
        format!("read_{}", self.name)
    }

    /// Code for a Rust field that nothing changes.
    fn fixed(&self, receiver: &str) -> String {
        if self.place != Place::Struct {
            return format!("*{receiver}.{}()", self.method());
        }
        let dereference = if self.is_nested { "*" } else { "" };
        format!("{dereference}{receiver}.{}", self.name)
    }

    /// Reads the field of `object`, code that can be the receiver of a method.
    pub fn get(&self, object: &str) -> Ex {
        let receiver = self.receiver(object);
        if self.is_fixed && !self.is_copied() {
            // Which borrows from the object.
            return Ex {
                ty: self.ty,
                is_pure: false,
                ..Ex::reference(format!("(&{})", self.fixed(&receiver)))
            };
        }
        if self.is_lent {
            return lent(self.ty, format!("{receiver}.{}.peek()", self.name));
        }
        let code = match self.place {
            Place::Struct if self.is_fixed => format!("{receiver}.{}", self.name),
            Place::Struct => format!("{receiver}.{}.get()", self.name),
            _ => format!("{receiver}.{}()", self.method()),
        };
        if self.is_tag {
            return tag_as(self.ty, code);
        }
        if self.is_integer() {
            return Ex::wide(code);
        }
        match self.ty {
            Type::Number => Ex::number(code).simple(),
            Type::Boolean => Ex::boolean(code).simple(),
            ty if ty.is_optional() => Ex::optional(self.ty, code),
            Type::BigInt(width) => Ex::bigint(width, code),
            Type::String => Ex::string(format!("{code}.known_string()")),
            Type::Instance(ty) if !ty.is_nullable => Ex::instance(format!("{code}.known()"), ty),
            Type::Instance(ty) => Ex::instance(code, ty),
            ty => Ex::of(ty, code),
        }
    }

    /// The value of the field of `self`, as the function that makes an instance takes it.
    pub fn given_value(&self) -> String {
        if self.place != Place::Struct && self.is_copied() {
            format!("self.{}()", self.method())
        } else if self.is_fixed {
            format!("({})", self.fixed("self"))
        } else {
            format!("self.{}.get()", self.name)
        }
    }

    /// The same in one of the types that the runtime's traits are for.
    pub fn stored_value(&self) -> String {
        let code = self.given_value();
        if self.is_tag {
            format!("{code}.text(&crate::TAGS)")
        } else if self.is_integer() {
            format!("({code} as f64)")
        } else if matches!(self.ty, Type::BigInt(_)) {
            format!("js::Value::from(js::BigInt::from({code}))")
        } else {
            code
        }
    }

    /// Reads the field of an instance where that is stored.
    pub fn read(mut self, object: &Ex) -> Ex {
        if let Type::Instance(ty) = object.ty {
            self.object.is_nullable = ty.is_nullable;
        }
        let around = object.place();
        let value = self.get(&around.place);
        if value.kind == Kind::Reference {
            if !around.open.is_empty() {
                // Nothing outside can borrow from it.
                return Ex {
                    kind: Kind::Owned,
                    code: around.wrap(&format!("{}.clone()", value.code)),
                    stored: Some(Stored {
                        place: value.code.clone(),
                        ..around
                    }),
                    ..value
                };
            }
            return Ex {
                is_pure: object.is_pure && !self.object.is_nullable && !self.is_lent,
                borrows: object.lender(),
                ..value
            };
        }
        let place = place_of(self.ty).filter(|_| !self.is_tag);
        let stored = place.map(|place| {
            let object = if self.object.is_nullable {
                format!("{}.reading({})?", around.place, self.key)
            } else {
                around.place.clone()
            };
            around.within(&format!("{object}.{}.look(", self.name), place)
        });
        Ex {
            code: around.wrap(&value.code),
            tag: value.tag.as_ref().map(|tag| around.wrap(tag)),
            integer: value.integer.as_ref().and_then(|it| {
                Some(match it {
                    Integer::Proven(code) => Integer::Proven(around.wrap(code)),
                    _ => Integer::Wide(around.wrap(&value.whole()?)),
                })
            }),
            stored,
            ..value
        }
    }

    /// The `js::Field` of `object` that this is, if it holds a String.
    pub fn text_cell(&self, object: &str) -> Option<String> {
        let is_plain = self.place == Place::Struct
            && self.ty == Type::String
            && !(self.is_tag || self.is_fixed || self.is_link || self.object.is_nullable);
        is_plain.then(|| format!("&{object}.{}", self.name))
    }

    /// The field of `object` that this is, if it holds any value and is always there.
    pub fn value_cell(&self, object: &str) -> Option<String> {
        let is_plain = self.place == Place::Struct
            && self.ty == Type::Any
            && self.late.is_none()
            && !(self.is_tag || self.is_fixed)
            && !(self.is_starting || self.object.is_nullable);
        is_plain.then(|| format!("&{object}.{}", self.name))
    }

    /// Assigns the field of `object`, code that can be used twice, as a statement.
    pub fn set(&self, object: &str, value: &Ex) -> String {
        let code = value.represented_as(self.stored());
        let link = match self.ty {
            Type::Instance(_) => "link",
            Type::Mixed(_) => "link_mixed",
            _ => "link_value",
        };
        let start = if self.is_starting { "start_" } else { "" };
        let assign = |receiver: &str, value: &str| {
            let mut code = if self.is_link {
                format!("{receiver}.{start}{link}(|it| &it.{}, {value});", self.name)
            } else {
                format!("{receiver}.{}.set({value});", self.name)
            };
            if let Some(field) = self.late {
                let _ = write!(code, " {receiver}.appear({field});");
            }
            code
        };
        if !self.object.is_nullable {
            return assign(object, &code);
        }
        // The value is evaluated before the object is checked.
        let receiver = format!("{object}.assigning({})?", self.key);
        format!("{{ let value = {code}; {} }}", assign(&receiver, "value"))
    }

    /// Assigns `[]`, which `value` is, as a statement. A list that nothing else has is emptied.
    pub fn empty(&self, object: &str, value: &Ex) -> Option<String> {
        let (Type::Instance(from), Type::Instance(to)) = (value.ty, self.stored()) else {
            return None;
        };
        let is_plain = self.place == Place::Struct
            && from.of == to.of
            && to.is_nullable
            && !to.of.is_small()
            && self.late.is_none()
            && !(self.is_starting || self.is_fixed || self.is_link || self.object.is_nullable);
        is_plain.then(|| {
            let set = self.set(object, value);
            format!("if !js::empties(&{object}.{}) {{ {set} }}", self.name)
        })
    }

    /// The type of what the field stores. It starts without an instance.
    pub(super) fn stored(&self) -> Type {
        if self.is_tag {
            Type::Tag
        } else if self.is_integer() {
            Type::Integer
        } else if self.is_fixed {
            self.ty
        } else {
            stored(self.ty)
        }
    }

    /// Whether reading it makes a copy without counting a reference.
    pub fn is_copied(&self) -> bool {
        self.is_tag || self.range.is_some() || self.ty.is_copied()
    }

    /// The function that makes the Rust field from what [`Self::stored`] says, if there is one.
    fn maker(&self) -> Option<&'static str> {
        Some(match self.ty {
            _ if self.is_nested => "js::Nested::new",
            _ if self.is_fixed => return None,
            _ if self.is_copied() => "::std::cell::Cell::new",
            Type::Instance(_) if self.is_link => "js::Link::new",
            Type::Mixed(_) if self.is_link => "js::MixedLink::new",
            _ if self.is_link => "js::ValueLink::new",
            _ => "js::Field::new",
        })
    }
}

/// The String, or what may be `undefined`, that a `js::Tag` stands for.
pub(super) fn tag_as(ty: Type, tag: String) -> Ex {
    let code = format!("{tag}.text(&crate::TAGS)");
    let value = if ty == Type::String {
        Ex::string(format!("{code}.known_string()"))
    } else {
        Ex::optional(ty, code)
    };
    Ex {
        tag: Some(tag),
        ..value
    }
}

/// The type of what a field or shared variable stores, which can start without an instance.
pub(super) fn stored(ty: Type) -> Type {
    match ty {
        Type::Instance(ty) => Type::Instance(InstanceType {
            is_nullable: true,
            ..ty
        }),
        Type::String => Type::OptionalString,
        ty => ty,
    }
}

/// The code for what is stored in a field of type `ty`, given a reference `it` to that, if
/// looking at it there saves anything.
fn place_of(ty: Type) -> Option<&'static str> {
    match ty {
        Type::Instance(ty) if !ty.is_nullable => Some("it.known_ref()"),
        Type::Instance(_) | Type::OptionalString => Some("it"),
        Type::String => Some("it.known_text()"),
        _ => None,
    }
}

/// The type of what a list stores, which can have holes.
pub(super) fn stored_element(ty: Type) -> Type {
    match ty {
        Type::Number => Type::OptionalNumber,
        Type::Boolean => Type::OptionalBoolean,
        Type::Tag => Type::OptionalTag,
        ty => stored(ty),
    }
}

/// A value that is a reference to where it is stored, in the representation of fields and lists.
pub(super) fn lent(ty: Type, code: String) -> Ex {
    let code = match ty {
        Type::String => format!("{code}.known_text()"),
        Type::Instance(ty) if !ty.is_nullable => format!("{code}.known_ref()"),
        _ => code,
    };
    Ex {
        ty,
        is_pure: false,
        ..Ex::reference(code)
    }
}

/// How a member expression names an element of a list, or a property of a dictionary.
pub(super) struct ElementAccess {
    pub list: InstanceType,
    pub element: Type,
    /// The index, as an `f64` or `js::OptionalNumber`, or the name, as a `&js::JsString`.
    pub index: String,
    pub is_record: bool,
    /// Where the elements are, if a loop has them at hand.
    pub view: Option<ElementView>,
}

impl ElementAccess {
    /// Reads the element of `list`, code that can be the receiver of a method.
    pub fn get(&self, list: &str) -> Ex {
        returned(stored_element(self.element), self.read(list))
    }

    /// The code for that, in the representation that the list stores.
    fn read(&self, list: &str) -> String {
        let index = &self.index;
        if let Some(view) = &self.view {
            return view.get(index);
        }
        if self.is_record {
            return format!("{list}.property({index})?");
        }
        let check = if self.list.is_nullable { "?" } else { "" };
        format!("{list}.at({index}){check}")
    }

    /// The element where it is stored, if it isn't copied and nothing changes the list while the
    /// program uses it.
    fn lend(&self, list: &Ex) -> Option<Ex> {
        let element = stored_element(self.element);
        let around = list.place();
        if self.is_record || element.is_copied() || !around.open.is_empty() {
            return None;
        }
        let check = if self.list.is_nullable { "?" } else { "" };
        let code = format!("{}.peek({}){check}", around.place, self.index);
        Some(Ex {
            borrows: list.lender(),
            ..lent(element, code)
        })
    }

    /// Reads the element of a list where that is stored.
    pub(super) fn read_from(&self, list: &Ex) -> Ex {
        if self.view.is_some() {
            return self.get("");
        }
        let around = list.place();
        let element = stored_element(self.element);
        let look = if self.is_record {
            "look_property"
        } else {
            "read_at"
        };
        let looking = format!("{}.{look}({}, ", around.place, self.index);
        Ex {
            stored: place_of(element).map(|place| around.within(&looking, place)),
            ..returned(element, around.wrap(&self.read(&around.place)))
        }
    }

    /// Assigns the element, as a statement.
    pub fn set(&self, list: &str, value: &Ex) -> String {
        let index = &self.index;
        let check = if self.list.is_nullable { "?" } else { "" };
        let value = value.represented_as(stored_element(self.element));
        if let Some(view) = &self.view {
            return view.set(index, &value);
        }
        if self.is_record {
            return format!("{list}.set_property({index}, {value})?;");
        }
        format!("{list}.set_at({index}, {value}){check};")
    }
}

impl StructId {
    /// The Rust type that holds an instance.
    pub(super) fn instance(self) -> &'static str {
        if self.is_small() {
            "js::Small"
        } else {
            "js::Instance"
        }
    }

    /// The same for one that can be `null` or `undefined`.
    pub(super) fn nullable(self) -> &'static str {
        if self.is_small() {
            "js::NullableSmall"
        } else {
            "js::Nullable"
        }
    }
}

impl<'a> Lowerer<'_, 'a> {
    /// Declares the kinds of lists and of objects that literals make.
    pub(super) fn literal_structs(&self) -> String {
        let mut out = self.object_structs();
        out.push_str(&self.function_structs());
        out.push_str(&self.promise_types());
        let all = self.module.analysis.structs.all.iter();
        for (index, (list, names)) in all.zip(&self.names.structs).enumerate() {
            if list.module == self.place && list.form == Form::Class {
                let id = list.id(index);
                if list.is_written {
                    out.push_str(&self.write_json(id));
                }
                if list.is_shown {
                    out.push_str(&self.copy_object(id));
                }
            }
            if list.module == self.place && list.entry().is_some() {
                out.push_str(&self.collection_struct(list, public(list), &names.name));
                if list.form == Form::Record {
                    out.push_str(&self.record_uses(list.id(index)));
                }
            }
            let is_literal = matches!(list.form, Form::Object | Form::Tuple);
            if list.module == self.place && list.is_cloned && !list.is_small && !is_literal {
                out.push_str(&self.clone_struct(list.id(index)));
            }
            let Some(element) = list.element().filter(|_| list.module == self.place) else {
                continue;
            };
            let public = public(list);
            let (name, elements, new) = (&names.name, &names.fields[0], &names.new);
            let (is_newer, trace) = match element {
                Type::Instance(_) => ("is_newer", "elements"),
                Type::Mixed(_) => ("is_newer_mixed", "mixed_elements"),
                _ => ("is_newer_value", "values"),
            };
            let element = self.representation(stored_element(element));
            let is_cyclic = list.is_cyclic;
            let (header, header_value) = if is_cyclic {
                ("header: js::Header,", "header: js::Header::new(),")
            } else {
                ("", "")
            };
            // The collector follows the elements only if they can lead back to the list.
            let notes = if is_cyclic {
                format!(
                    "fn is_newer(&self, value: &{element}) -> bool {{ js::{is_newer}(self, value) }}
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
                    fn holding({elements}: js::Elements<{element}>) -> Self {{
                        {name} {{ {header_value} {elements} }}
                    }}
                    fn elements(&self) -> &js::Elements<{element}> {{ &self.{elements} }}
                    {notes}
                }}

                {public}fn {new}<const N: usize>(elements: [{element}; N]) -> js::Instance<{name}> {{
                    js::Instance::new(js::List::holding(js::Elements::new(elements)))
                }}\n"
            );
            if list.is_shown {
                let _ = write!(
                    out,
                    "\nimpl js::CopyStruct for {name} {{
                        fn empty(&self) -> js::Object {{ js::create_array_from_list([]) }}
                        fn fill(&self, object: &js::Object, copies: &mut js::Copies) {{
                            js::copy_elements(self, object, copies);
                        }}
                    }}\n"
                );
            }
            if list.is_written {
                let _ = write!(
                    out,
                    "\nimpl js::ToJsonStruct for {name} {{
                        fn write_instance(&self, out: &mut js::JsonWriter) -> js::Completion<()> {{
                            js::write_elements(self, out)
                        }}
                    }}\n"
                );
            }
            if is_cyclic {
                let _ = write!(
                    out,
                    "\nimpl js::Cyclic for {name} {{
                        fn header(&self) -> &js::Header {{ &self.header }}
                        fn trace(&self, links: &mut js::Links<'_, '_>) {{ links.{trace}(&self.{elements}); }}
                    }}\n"
                );
            }
        }
        out
    }

    /// The array of `[...array].map(…)` that a program has as `array.map(…)`, which needs no copy.
    pub(super) fn copied_list<'e>(
        &self,
        it: &'e ArrayExpression<'a>,
    ) -> Option<&'e Expression<'a>> {
        let [ArrayExpressionElement::SpreadElement(it)] = &it.elements[..] else {
            return None;
        };
        let lists = &self.module.said.lists;
        lists.contains(&it.argument.span()).then_some(&it.argument)
    }

    /// An array literal that is a list.
    pub(super) fn list_literal(&mut self, it: &ArrayExpression<'a>) -> Option<Ex> {
        let ty = *self.module.analysis.structs.types.get(&it.node_id.get())?;
        if self.structure(ty.of).0.form == Form::Tuple {
            let elements = it.elements.iter().filter_map(|it| it.as_expression());
            let values = self.operands(&elements.collect::<Vec<_>>());
            return Some(self.list_of(&values, ty));
        }
        let element = self.structure(ty.of).0.element()?;
        if it.elements.iter().any(ArrayExpressionElement::is_spread) {
            if let Some(list) = self.renewed_list(it, ty, element) {
                return Some(list);
            }
            if let Some(list) = self.copied_list(it) {
                let value = self.evaluated(list);
                if value.ty == Type::Instance(ty) {
                    return Some(value);
                }
                if value.ty == Type::Any && stored_element(element) == Type::Any {
                    let (name, value) = (self.type_name(ty.of), value.by_ref());
                    let code = format!("js::declared_elements::<{name}>({value})?");
                    return Some(Ex::instance(code, ty));
                }
            }
            let name = self.type_name(ty.of);
            let elements = it.elements.iter().filter_map(|it| match it {
                ArrayExpressionElement::SpreadElement(it) => Some((&it.argument, true)),
                it => it.as_expression().map(|it| (it, false)),
            });
            let elements = self.spread_values(elements, element, false);
            let code = format!("js::Instance::<{name}>::collected({elements})");
            return Some(Ex::instance(code, ty));
        }
        if stored_element(element) == Type::Any
            && let Some(values) = self.constants(it)
        {
            let name = self.type_name(ty.of);
            let code = format!("js::Instance::<{name}>::collected({values})");
            return Some(Ex::instance(code, ty));
        }
        let new = self.maker(ty.of);
        let elements = it.elements.iter();
        let elements: Vec<_> = elements.filter_map(|it| it.as_expression()).collect();
        let elements = self.list_values(&elements, element);
        Some(Ex::instance(format!("{new}([{elements}])"), ty))
    }

    /// A tuple or list of values.
    pub(super) fn list_of(&self, values: &[Ex], ty: InstanceType) -> Ex {
        let structure = self.structure(ty.of).0;
        let stored = |value: &Ex, to: Type| match (to, value.ty) {
            // What an async function returns.
            (Type::Any, Type::Instance(_) | Type::Mixed(_)) => value.clone().handed().owned(),
            _ => value.represented_as(to),
        };
        let values: Vec<_> = if let Some(element) = structure.element() {
            let to = stored_element(element);
            values.iter().map(|it| stored(it, to)).collect()
        } else {
            let fields = (0..structure.fields.len()).map(|index| match values.get(index) {
                Some(value) => stored(value, self.field_access(ty.of, index).stored()),
                None => "::std::default::Default::default()".to_owned(),
            });
            fields.collect()
        };
        let (new, values) = (self.maker(ty.of), values.join(", "));
        let is_list = structure.form == Form::List;
        let code = if is_list {
            format!("{new}([{values}])")
        } else {
            format!("{new}({values})")
        };
        Ex::instance(code, ty)
    }

    /// `[list[i], list[j]] = [list[j], list[i]]`, which is four statements by now.
    pub(super) fn swapped_elements<'e>(&mut self, it: &'e BlockStatement<'a>) -> Option<String> {
        let [first, second, one, other] = &it.body[..] else {
            return None;
        };
        let value = |it: &Statement<'a>| match it {
            Statement::VariableDeclaration(it) => match &it.declarations[..] {
                [it] if patterns::is_swapped(&it.id) => it
                    .init
                    .as_ref()?
                    .as_member_expression()
                    .map(oxc_span::GetSpan::span),
                _ => None,
            },
            _ => None,
        };
        let assigned = |it: &'e Statement<'a>| match it {
            Statement::ExpressionStatement(it) => match &it.expression {
                Expression::AssignmentExpression(it) => match &it.left {
                    AssignmentTarget::ComputedMemberExpression(it) => Some(&**it),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        let (one, other) = (assigned(one)?, assigned(other)?);
        let is_swap = self.text(value(first)?) == self.text(other.span)
            && self.text(value(second)?) == self.text(one.span)
            && self.text(one.object.span()) == self.text(other.object.span());
        let (list, _) = self.module.analysis.list(&one.object)?;
        if !is_swap
            || list.is_nullable
            || !self.is_quiet(&one.object)
            || !self.is_plain(&one.expression)
            || !self.is_plain(&other.expression)
            || self.is_viewed(&one.object)
        {
            return None;
        }
        let list = self.expression(&one.object);
        let (i, j) = (
            self.list_index(&one.expression).0,
            self.list_index(&other.expression).0,
        );
        let around = list.place();
        let swap = around.wrap(&format!("{}.swap({i}, {j})", around.place));
        Some(format!("{swap};\n"))
    }

    /// The code for an array literal that `variable` holds without a list on the heap.
    pub(super) fn on_stack(&self, variable: SymbolId, ty: Type, literal: &str) -> Option<String> {
        let Type::Instance(ty) = ty else {
            return None;
        };
        let analysis = &self.module.analysis;
        let is_constant = analysis.arrays.contains(&variable);
        if !is_constant && !analysis.local_lists.contains(&variable) {
            return None;
        }
        let element = self.representation(stored_element(self.structure(ty.of).0.element()?));
        let elements = literal.strip_prefix(&self.maker(ty.of))?;
        Some(if is_constant {
            format!("js::Items::<{element}, _>::new{elements}")
        } else {
            format!("js::Local::<{element}>::new{elements}")
        })
    }

    /// Values for a list, in the representation that stores them.
    pub(super) fn list_values(&mut self, values: &[&Expression<'a>], element: Type) -> String {
        let stored = stored_element(element);
        let values = self.operands(values);
        let values: Vec<String> = values.iter().map(|it| it.represented_as(stored)).collect();
        values.join(", ")
    }

    /// A `Vec` of values for a list. Those with `true` are lists whose elements are spread.
    pub(super) fn spread_values<'e>(
        &mut self,
        values: impl Iterator<Item = (&'e Expression<'a>, bool)>,
        element: Type,
        is_call: bool,
    ) -> String
    where
        'a: 'e,
    {
        let stored = stored_element(element);
        let name = self.temporary("values");
        let values: Vec<_> = values.collect();
        let has_spread = values.iter().any(|(_, is_spread)| *is_spread);
        let mut code = if has_spread {
            format!("{{ let mut {name} = ::std::vec::Vec::new(); ")
        } else {
            let count = values.len();
            format!("{{ let mut {name} = ::std::vec::Vec::with_capacity({count}); ")
        };
        for (index, &(value, is_spread)) in values.iter().enumerate() {
            // At least so many follow.
            let more = values[index + 1..].iter().filter(|(_, it)| !it).count();
            let items = match is_spread {
                true if is_call => self
                    .characters(value, stored)
                    .or_else(|| self.generated_items(value, stored)),
                true => self.iteration_of(value, stored),
                false => None,
            };
            if let Some(items) = items {
                let _ = write!(code, "js::spread_into(&mut {name}, {items}, {more}); ");
                continue;
            }
            let lowered = self.expression(value);
            let _ = if is_spread {
                let list = self.spread_list(value, &lowered);
                write!(
                    code,
                    "js::spread_into(&mut {name}, {list}.iterate(), {more}); "
                )
            } else {
                write!(code, "{name}.push({}); ", lowered.represented_as(stored))
            };
        }
        let _ = write!(code, "{name} }}");
        code
    }

    /// A list whose elements are arguments of a call.
    pub(super) fn spread_list(&self, it: &Expression<'a>, list: &Ex) -> String {
        let code = Ex::value(list.owned()).operand();
        match list.ty {
            Type::Instance(ty) if ty.is_nullable => {
                format!("{code}.spread({})?", quote(&self.describe(it)))
            }
            _ => code,
        }
    }

    /// A list that is spread in the arguments of a direct call. Evaluating those after it can
    /// change it, unless it is the last.
    pub(super) fn spread_operand(&mut self, it: &Expression<'a>, is_last: bool) -> Ex {
        let list = self.expression(it);
        let Type::Instance(ty) = list.ty else {
            return list;
        };
        let mut code = self.spread_list(it, &list);
        if !is_last {
            let name = self.type_name(ty.of);
            code = format!("js::Instance::<{name}>::collected({code}.iterate().collect())");
        }
        let ty = InstanceType {
            is_nullable: false,
            ..ty
        };
        Ex {
            is_spread: true,
            ..Ex::instance(code, ty)
        }
    }

    /// The list for a rest parameter. `list` is a name for a temporary.
    pub(super) fn rest_instance(&self, ty: InstanceType, operands: &[Ex], list: &str) -> Ex {
        let stored = stored_element(self.element_type(ty).unwrap_or(Type::Any));
        if !operands.iter().any(|it| it.is_spread) {
            let values = operands.iter().map(|it| it.represented_as(stored));
            let values: Vec<_> = values.collect();
            let code = format!("{}([{}])", self.maker(ty.of), values.join(", "));
            return Ex::instance(code, ty);
        }
        let mut code = format!("{{ let mut {list} = ::std::vec::Vec::new(); ");
        for it in operands {
            let _ = if it.is_spread {
                write!(code, "{list}.extend({}.iterate()); ", it.operand())
            } else {
                write!(code, "{list}.push({}); ", it.represented_as(stored))
            };
        }
        let name = self.type_name(ty.of);
        let code = format!("{code} js::Instance::<{name}>::collected({list}) }}");
        Ex::instance(code, ty)
    }

    /// The same for a call of the function's object.
    pub(super) fn rest_from_call(&self, ty: InstanceType, index: usize) -> Ex {
        let stored = stored_element(self.element_type(ty).unwrap_or(Type::Any));
        let item = Ex::reference("item".to_owned()).represented_as(stored);
        let name = self.type_name(ty.of);
        Ex::instance(
            format!(
                "js::Instance::<{name}>::collected(call.rest_slice({index}).iter().map(|item| Ok({item})).collect::<js::Completion<Vec<_>>>()?)"
            ),
            ty,
        )
    }

    /// The call that starts to go through a list.
    pub(super) fn iterate_list(&self, it: &Expression<'a>, list: &Ex) -> String {
        match list.ty {
            Type::Instance(ty) if ty.is_nullable => {
                format!("iterate({})?", quote(&self.describe(it)))
            }
            _ => "iterate()".to_owned(),
        }
    }

    /// `concat` and those that add elements to a list, except for a simple `push`.
    fn list_change(
        &mut self,
        it: &CallExpression<'a>,
        method: ListMethod,
        list: &str,
        element: Type,
    ) -> String {
        if method == ListMethod::Concat {
            let mut parts = Vec::new();
            for argument in it.arguments.iter().filter_map(|it| it.as_expression()) {
                let is_list = self.module.analysis.list(argument).is_some();
                let value = self.expression(argument);
                let is_nullable = matches!(value.ty, Type::Instance(it) if it.is_nullable);
                parts.push(if is_list && is_nullable {
                    format!("js::ListPart::from({})", value.owned())
                } else if is_list {
                    format!("js::ListPart::List({})", value.owned())
                } else {
                    let value = value.represented_as(stored_element(element));
                    format!("js::ListPart::Element({value})")
                });
            }
            return format!("{list}.concat([{}])?", parts.join(", "));
        }
        if let (ListMethod::Push, [Argument::SpreadElement(spread)]) = (method, &it.arguments[..])
            && self.module.analysis.list(&spread.argument).is_some()
        {
            let lowered = self.expression(&spread.argument);
            let items = self.spread_list(&spread.argument, &lowered);
            return format!("{list}.push_list(&{items})?");
        }
        let items = method.items(&it.arguments);
        let others = it.arguments.len() - items.len();
        let others = it.arguments[..others].iter();
        let others: Vec<_> = others.filter_map(|it| it.as_expression()).collect();
        let others = self.list_indexes(&others);
        let items = if items.is_empty() {
            "::std::vec::Vec::new()".to_owned()
        } else {
            let items = items.iter().filter_map(|it| match it {
                Argument::SpreadElement(it) => Some((&it.argument, true)),
                it => it.as_expression().map(|it| (it, false)),
            });
            self.spread_values(items, element, true)
        };
        match (method, &others[..]) {
            (ListMethod::Splice | ListMethod::ToSpliced, [start, rest @ ..]) => {
                let count = rest.first().map_or_else(
                    || "f64::INFINITY".to_owned(),
                    |count| format!("js::ListKey::number({count})"),
                );
                let name = if method == ListMethod::Splice {
                    "splice"
                } else {
                    "to_spliced"
                };
                format!("{list}.{name}(js::ListKey::number({start}), {count}, {items})?")
            }
            (ListMethod::Unshift, _) => format!("{list}.unshift({items})?"),
            _ => format!("{list}.push_items({items})?"),
        }
    }

    /// `list[index]`.
    pub(super) fn list_element(&mut self, it: &ComputedMemberExpression<'a>) -> Option<Ex> {
        if let Some(name) = element_name(it)
            && let Some(field) = self.instance_field(&it.object, name)
        {
            return Some(self.field_of(it.node_id.get(), &it.object, it.optional, field));
        }
        if let Some(value) = self.property_by_name(it) {
            return Some(value);
        }
        if let Some(part) = self.part_at(it) {
            return Some(part);
        }
        let (object, access) = self.element_access(it)?;
        if self.module.analysis.unchanged.contains(&it.node_id.get())
            && let Some(element) = access.lend(&object)
        {
            return Some(element);
        }
        let is_plain = if access.is_record {
            self.is_quiet(&it.expression)
        } else {
            self.is_plain(&it.expression)
        };
        Some(if is_plain {
            access.read_from(&object)
        } else {
            access.get(&object.operand())
        })
    }

    /// Whether this only reads variables that are Numbers and calculates.
    fn is_plain(&self, it: &Expression<'a>) -> bool {
        is_plain(it) && self.type_of(it) == Type::Number
    }

    /// The list and how to read the element of `list[index]`.
    pub(super) fn element_access(
        &mut self,
        it: &ComputedMemberExpression<'a>,
    ) -> Option<(Ex, ElementAccess)> {
        let analysis = &self.module.analysis;
        let record = analysis.record(&it.object);
        let is_record = record.is_some();
        let (mut list, element) = record.or_else(|| analysis.list(&it.object))?;
        list.is_nullable &= !it.optional;
        let mut object = self.object_of(&it.object, it.optional);
        self.keep(&mut object, &[&it.expression]);
        let (index, is_whole) = if is_record {
            (self.record_key(list, &it.expression), false)
        } else {
            self.list_index(&it.expression)
        };
        let view = if is_record || it.optional {
            None
        } else {
            self.element_view(&it.object, &it.expression, is_whole)
        };
        let access = ElementAccess {
            list,
            element,
            index,
            is_record,
            view,
        };
        Some((object, access))
    }

    /// The index of an element, and whether that is an `i64`.
    pub(super) fn list_index(&mut self, index: &Expression<'a>) -> (String, bool) {
        let index = self.expression(index);
        match index.ty {
            Type::Number => (index.index(), index.is_counted()),
            _ => (index.optional_index(), false),
        }
    }

    /// The indexes that a method is given.
    fn list_indexes(&mut self, arguments: &[&Expression<'a>]) -> Vec<String> {
        let arguments = self.operands(arguments);
        let indexes = arguments.iter().map(|index| match index.ty {
            Type::Number => index.code.clone(),
            _ => index.optional_index(),
        });
        indexes.collect()
    }

    /// `new Array(length)`, which is a list.
    pub(super) fn new_list(&mut self, it: &NewExpression<'a>) -> Option<Ex> {
        let (list, length) = self.new_list_type(it)?;
        let length = self.expression(length).represented_as(Type::Number);
        let name = self.type_name(list.of);
        let code = format!("js::Instance::<{name}>::with_length({length})?");
        Some(Ex::instance(code, list))
    }

    /// `new Array(length).fill(value)`.
    fn filled_list(&mut self, it: &NewExpression<'a>, value: &Expression<'a>) -> Option<Ex> {
        let (list, length) = self.new_list_type(it)?;
        let element = self.structure(list.of).0.element()?;
        let operands = self.operands(&[length, value]);
        let length = operands[0].represented_as(Type::Number);
        let value = operands[1].represented_as(stored_element(element));
        let name = self.type_name(list.of);
        let code = format!(
            "{{ let length = js::array_length({length})?; js::Instance::<{name}>::filled(length, {value}) }}"
        );
        Some(Ex::instance(code, list))
    }

    /// The type of a list that `new Array(length)` makes, and the length.
    fn new_list_type<'e>(
        &self,
        it: &'e NewExpression<'a>,
    ) -> Option<(InstanceType, &'e Expression<'a>)> {
        let list = *self.module.analysis.structs.types.get(&it.node_id.get())?;
        self.structure(list.of).0.element()?;
        Some((list, it.arguments.first()?.as_expression()?))
    }

    /// `index in list`.
    pub(super) fn list_has(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        if it.operator != BinaryOperator::In {
            return None;
        }
        let (list, _) = self.module.analysis.list(&it.right)?;
        let (index, _) = self.list_index(&it.left);
        let right = self.expression(&it.right);
        let check = if list.is_nullable { "?" } else { "" };
        let code = format!(
            "{{ let key = {index}; {}.has(key){check} }}",
            right.operand()
        );
        Some(Ex::boolean(code))
    }

    /// `list.length`, or that of an element of a list of Strings or of `arguments`.
    pub(super) fn list_length(&mut self, it: &StaticMemberExpression<'a>) -> Option<Ex> {
        if self
            .module
            .analysis
            .argument_counts
            .contains(&it.node_id.get())
        {
            return Some(Ex::number("argument_count".to_owned()).simple());
        }
        if it.property.name == "length"
            && let Some(slice) = self.slice(&it.object)
        {
            return Some(Ex::integer(Integer::Unsigned(format!(
                "({slice}.len() as u32)"
            ))));
        }
        if let Some(element) = self.module.analysis.string_length(it) {
            let (object, access) = self.element_access(element)?;
            let element = access.get(&object.operand());
            let length = format!("{}.length()?", element.code);
            return Some(Ex::integer(Integer::Unsigned(length)));
        }
        if let Some(count) = self.names_count(it) {
            return Some(count);
        }
        self.module.analysis.list(&it.object)?;
        if it.property.name == "length"
            && !it.optional
            && let Some(length) = self.viewed_length(&it.object)
        {
            return Some(Ex::integer(Integer::Unsigned(length)));
        }
        if it.property.name == "length"
            && !it.optional
            && let Some((parts, _)) = self.texts(&it.object)
        {
            return Some(Ex::integer(Integer::Unsigned(format!("{parts}.length()"))));
        }
        let object = self.object_of(&it.object, it.optional);
        let around = object.place();
        let list = Ex {
            code: around.place.clone(),
            ..object
        };
        let list = method_receiver(&list, &it.property.name);
        let length = around.wrap(&format!("{list}.length()"));
        Some(Ex::integer(Integer::Unsigned(length)))
    }

    /// `Object.keys(object).length`, which needs no list of the names.
    fn names_count(&mut self, it: &StaticMemberExpression<'a>) -> Option<Ex> {
        let Expression::CallExpression(call) = it.object.without_parentheses() else {
            return None;
        };
        let (object, Items::Keys) = object_items(call)? else {
            return None;
        };
        let analysis = &self.module.analysis;
        let is_known = analysis.list(&it.object).is_some()
            || (analysis.built_in(&self.module.scoping, call))
                .is_some_and(|it| it.rust == "object_keys");
        if it.property.name != "length" || !is_known || analysis.record(object).is_some() {
            return None;
        }
        let listed = analysis.listed_object(object);
        let object = self.expression(object).by_ref();
        let code = match listed {
            Some(of) => {
                let count = self.structure(of).0.fields.len();
                format!("{{ let _ = {object}; {count}_u32 }}")
            }
            None => format!("js::count_object_names({object})?"),
        };
        Some(Ex::integer(Integer::Unsigned(code)))
    }

    /// A call of a list's method.
    pub(super) fn list_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let (ty, method) = self.module.analysis.list_call(it)?;
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let (_, element) = self.module.analysis.list(&member.object)?;
        let arguments = it.arguments.iter();
        let arguments: Vec<_> = arguments
            .map(|it| match it {
                Argument::SpreadElement(it) => &it.argument,
                it => it.to_expression(),
            })
            .collect();
        if method == ListMethod::Fill
            && let Expression::NewExpression(new) = member.object.get_inner_expression()
        {
            return self.filled_list(new, arguments[0]);
        }
        if let Some(value) = self.parts_call(it, method, (ty, element)) {
            return Some(value);
        }
        let returns_it = matches!(
            method,
            ListMethod::Fill | ListMethod::Reverse | ListMethod::Sort
        );
        if returns_it
            && self
                .module
                .analysis
                .structs
                .kept
                .contains_key(&member.object.node_id())
        {
            // The instance, not its list.
            let object = self.whole_object_of(&member.object, member.optional);
            let Type::Instance(of) = object.ty else {
                return None;
            };
            let this = self.temporary("keeper");
            let receiver = method_receiver(&object, &member.property.name);
            let list = self.kept_in(&member.object, &object, &this)?;
            let call = self.call_of_list(it, method, list, (ty, element))?.code;
            let ty = InstanceType {
                is_nullable: false,
                ..of
            };
            let code = format!("{{ let {this} = {receiver}.clone(); let _ = {call}; {this} }}");
            return Some(Ex::instance(code, ty));
        }
        let object = match self.joined_map(it, method, element) {
            Some(joined) if joined.ty == Type::String => return Some(joined),
            Some(list) => list,
            None => self.object_of(&member.object, member.optional),
        };
        self.call_of_list(it, method, object, (ty, element))
    }

    /// The text of `list.map(function).join(separator)`, which needs no list in between. For other
    /// functions than closures it is the list.
    fn joined_map(
        &mut self,
        it: &CallExpression<'a>,
        method: ListMethod,
        element: Type,
    ) -> Option<Ex> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let Expression::CallExpression(map) = member.object.get_inner_expression() else {
            return None;
        };
        let separator = match &it.arguments[..] {
            [] => quote(","),
            [Argument::StringLiteral(it)] => quote(it.value.as_str()?),
            _ => return None,
        };
        let is_primitive = matches!(
            stored_element(element).defined(),
            Type::String | Type::Tag | Type::Number | Type::Boolean
        );
        let (_, inner) = self.module.analysis.list_call(map)?;
        if method != ListMethod::Join
            || inner != ListMethod::Map
            || member.optional
            || !is_primitive
        {
            return None;
        }
        self.joined = Some((map.node_id.get(), separator));
        let made = self.expression(&member.object);
        self.joined = None;
        Some(made)
    }

    /// The same once the list is known.
    fn call_of_list(
        &mut self,
        it: &CallExpression<'a>,
        method: ListMethod,
        mut object: Ex,
        (ty, element): (InstanceType, Type),
    ) -> Option<Ex> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let arguments = it.arguments.iter();
        let arguments: Vec<_> = arguments
            .map(|it| match it {
                Argument::SpreadElement(it) => &it.argument,
                it => it.to_expression(),
            })
            .collect();
        self.keep(&mut object, &arguments);
        if method.callback().is_some() && !arguments.is_empty() {
            return self.callback_call(it, &object, ty, element, false);
        }
        let list = method_receiver(&object, &member.property.name);
        let element = stored_element(element);
        let list_type = InstanceType {
            is_nullable: false,
            ..ty
        };
        let has_spread = it.arguments.iter().any(Argument::is_spread);
        match method {
            ListMethod::Splice | ListMethod::ToSpliced | ListMethod::Concat => {
                let code = self.list_change(it, method, &list, element);
                return Some(Ex::instance(code, list_type));
            }
            ListMethod::Unshift => {
                let code = self.list_change(it, method, &list, element);
                return Some(Ex::number(code).simple());
            }
            ListMethod::Push if has_spread => {
                let code = self.list_change(it, method, &list, element);
                return Some(Ex::number(code).simple());
            }
            _ => {}
        }
        if let (ListMethod::With, [index, value]) = (method, &arguments[..]) {
            // The value can change what the index is read from.
            let index = self.list_indexes(&[*index]).remove(0);
            let name = self.temporary("index");
            let value = self.expression(value).represented_as(element);
            return Some(Ex::instance(
                format!(
                    "{{ let {name} = js::ListKey::number({index}); {list}.with({name}, {value})? }}"
                ),
                list_type,
            ));
        }
        if method.takes_indexes() {
            let arguments = self.list_indexes(&arguments);
            let start = arguments.first().map_or("0.0", |it| it);
            if method == ListMethod::At {
                let code = format!("{list}.relative_at(js::ListKey::number({start}))");
                return Some(returned(element, code));
            }
            let end = arguments.get(1).map_or_else(
                || "::std::option::Option::None".to_owned(),
                |end| format!("js::ListKey::defined({end})"),
            );
            let code = format!("{list}.slice(js::ListKey::number({start}), {end})");
            return Some(Ex::instance(code, list_type));
        }
        let values = if method.takes_elements() {
            match (method, &arguments[..]) {
                (method, [sought]) if method.is_search() => {
                    self.expression(sought).sought_as(element)
                }
                _ => self.list_values(&arguments, element),
            }
        } else {
            String::new()
        };
        Some(match method {
            ListMethod::IndexOf => Ex::number(format!("{list}.index_of({values})")).simple(),
            ListMethod::LastIndexOf => {
                Ex::number(format!("{list}.last_index_of({values})")).simple()
            }
            ListMethod::Includes => Ex::boolean(format!("{list}.includes({values})")).simple(),
            ListMethod::Fill => Ex::instance(format!("{list}.fill(&{values})"), list_type),
            ListMethod::Reverse => Ex::instance(format!("{list}.reverse()"), list_type),
            ListMethod::Sort => Ex::instance(format!("{list}.sort_as_text()?"), list_type),
            ListMethod::ToSorted => {
                Ex::instance(format!("{list}.without_holes().sort_as_text()?"), list_type)
            }
            ListMethod::ToReversed => {
                Ex::instance(format!("{list}.without_holes().reverse()"), list_type)
            }
            ListMethod::Flat => {
                let Type::Instance(inner) = element else {
                    return None;
                };
                let inner = InstanceType {
                    is_nullable: false,
                    ..inner
                };
                Ex::instance(format!("{list}.flat()?"), inner)
            }
            ListMethod::Join => {
                let separator = match arguments.first() {
                    Some(Expression::StringLiteral(it)) if it.value.as_str().is_some() => {
                        it.value.as_str().map(quote)
                    }
                    Some(it) => {
                        let text = self.expression(it).represented_as(Type::String);
                        Some(format!("&{text}"))
                    }
                    None => None,
                };
                let separator = separator.unwrap_or_else(|| "\",\"".to_owned());
                if matches!(element, Type::Instance(_)) {
                    let item = self.temporary("item");
                    let object = Ex {
                        ty: element,
                        ..Ex::reference(item.clone())
                    };
                    let text = self.text_at(implied_call_at(it.node_id.get()), &object)?;
                    let code = format!("{list}.join_with({separator}, |{item}| {text})?");
                    return Some(Ex::string(code));
                }
                Ex::string(format!("{list}.join({separator})?"))
            }
            ListMethod::Push => {
                let push = if arguments.len() == 1 {
                    format!("push({values})")
                } else {
                    format!("push_all([{values}])")
                };
                Ex::number(format!("{list}.{push}?")).simple()
            }
            ListMethod::Pop => returned(element, format!("{list}.pop()")),
            ListMethod::Shift => returned(element, format!("{list}.shift()")),
            _ => unreachable!("they are given indexes or a function"),
        })
    }

    /// Finds the functions of the module whose `this` is an instance.
    pub(super) fn find_struct_frames(&mut self) {
        let analysis = &self.module.analysis;
        for (index, it) in analysis.structs.all.iter().enumerate() {
            for class in it.classes.iter().filter(|it| it.module == self.place) {
                let frames = class.frames.iter();
                let frames = frames.map(|node| (analysis.frame_of[node], it.id(index)));
                self.struct_frames.extend(frames);
            }
        }
        let receivers = analysis.structs.receivers.iter();
        let frames = receivers.map(|(node, of)| (analysis.frame_of[node], *of));
        self.struct_frames.extend(frames);
    }

    /// The path of a struct's type.
    pub(super) fn type_name(&self, id: StructId) -> String {
        let (structure, names) = self.structure(id);
        if structure.is_primitives() {
            return "js::Primitives".to_owned();
        }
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

    /// The path of the function that makes an instance of one of a struct's classes.
    pub(super) fn class_maker(&self, id: StructId, class: usize) -> String {
        let (structure, names) = self.structure(id);
        match names.classes.get(class) {
            Some(names) => self.item(structure.classes[class].module, &names.new),
            None => self.maker(id),
        }
    }

    /// The path of the variable that says whether one of a struct's classes is declared, if making
    /// an instance checks that.
    pub(super) fn declared(&self, id: StructId, class: usize) -> Option<String> {
        let (structure, names) = self.structure(id);
        let own = names.classes.get(class).map(|it| &it.declared);
        let name = own.unwrap_or(&names.declared).as_ref()?;
        Some(self.item(structure.classes.get(class)?.module, name))
    }

    /// A statement that throws if one of a struct's classes isn't declared yet, if that is checked.
    pub(super) fn check_declared(&self, id: StructId, class: usize) -> Option<String> {
        let declared = self.declared(id, class)?;
        let name = quote(&self.structure(id).0.classes[class].name);
        Some(format!("js::check_declared({declared}.get(), {name})?;"))
    }

    /// [`Self::check_declared`] for the class that an expression in [`Structs::early`] names.
    pub(super) fn check_early(&self, node: NodeId) -> Option<String> {
        let &(of, class) = self.module.analysis.structs.early.get(&node)?;
        self.check_declared(of, class)
    }

    /// The path of the variable for what the objects that stand for instances of one of a struct's
    /// classes have in common.
    pub(super) fn objects(&self, id: StructId, class: usize) -> String {
        let (structure, names) = self.structure(id);
        let own = names.classes.get(class).map(|it| &it.objects);
        self.item(
            structure.classes[class].module,
            own.unwrap_or(&names.objects),
        )
    }

    /// The same for the objects that literals make: the pattern that `kind` matches, the path of
    /// that variable and the fields they have, for each of the variants or for all.
    pub(super) fn literal_objects(&self, id: StructId) -> Vec<(String, String, Vec<usize>)> {
        let (structure, names) = self.structure(id);
        let item = |name: &str| self.item(structure.module, name);
        if structure.variants.is_empty() {
            return vec![(
                "_".to_owned(),
                item(&names.objects),
                structure.given.clone(),
            )];
        }
        let variants = structure.variants.iter().zip(&names.variants);
        let variants = variants.map(|(variant, own)| {
            let pattern = format!("{}::{} {{ .. }}", item(&names.kinds), own.name);
            (pattern, item(&own.objects), variant.given.clone())
        });
        variants.collect()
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
            .filter_map(|(symbol, ty)| {
                let name = self.name(Capture::Symbol(*symbol));
                let of = ty.structure()?;
                let environment = match ty {
                    Type::Mixed(_) => "mixed",
                    _ if of.is_small() => "small",
                    _ => "instance",
                };
                Some((environment, name, self.type_name(of)))
            })
            .collect();
        if all.is_empty() {
            return String::new();
        }
        all.sort_unstable();
        let mut out = String::new();
        for environment in ["instance", "small", "mixed"] {
            let mut own = String::new();
            for (_, name, of) in all.iter().filter(|it| it.0 == environment) {
                let _ = write!(own, "{name}: {of},");
            }
            if !own.is_empty() {
                let _ = writeln!(out, "\njs::{environment}_environment! {{{own}}}");
            }
        }
        out
    }

    /// The module's variables that are in static `Cell`s, which hold what a `var` starts with.
    pub(super) fn cell_variables(&self) -> String {
        let analysis = &self.module.analysis;
        let mut all: Vec<_> = analysis
            .variables
            .iter()
            .filter(|(_, variable)| variable.storage == Storage::StaticCell)
            .map(|(symbol, variable)| {
                let ty = variable.stored();
                (self.name(Capture::Symbol(*symbol)), ty)
            })
            .collect();
        all.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        all.iter().fold(String::new(), |mut out, (name, ty)| {
            let initial = super::blank(*ty);
            let ty = self.representation(*ty);
            let _ = write!(
                out,
                "\n::std::thread_local! {{
                    static {name}: ::std::cell::Cell<{ty}> = const {{ ::std::cell::Cell::new({initial}) }};
                }}\n",
            );
            out
        })
    }

    /// The method of a binding that is called `name` for instances that can't be in a cycle.
    pub(super) fn holding(&self, of: StructId, name: &str) -> String {
        let structure = self.structure(of).0;
        let suffix = if structure.is_cyclic { "_cyclic" } else { "" };
        format!("{name}{suffix}::<{}>", self.type_name(of))
    }

    /// Reads a variable that functions use and that holds instances. `lasts` says whether code can
    /// refer to the instance where the variable has it.
    pub(super) fn read_instance(
        &self,
        name: &str,
        js_name: &str,
        storage: Storage,
        ty: InstanceType,
        lasts: Lasts,
    ) -> Ex {
        let of = self.type_name(ty.of);
        let key = quote(js_name);
        if !ty.is_nullable && lasts != Lasts::Changes {
            let code = match (storage, lasts) {
                (Storage::Static, _) => format!("{name}.with(|it| it.lasting({key}))?"),
                (_, Lasts::Initialized) => format!("{name}.lasting_instance::<{of}>()"),
                _ => format!("{name}.lasting_instance_of::<{of}>({key})?"),
            };
            return Ex {
                ty: Type::Instance(ty),
                is_pure: storage != Storage::Static && lasts == Lasts::Initialized,
                ..Ex::reference(code)
            };
        }
        let code = match (storage, ty.is_nullable) {
            (Storage::Static, true) => format!("{name}.with(|it| it.get())"),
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
            format!("{name}.{}({value});", self.holding(ty.of, "hold"))
        }
    }

    /// The class of `this` in a frame, if that is a struct's.
    pub(super) fn receiver_of(&self, frame: FrameId) -> Option<InstanceType> {
        self.struct_frames.get(&frame).map(|&of| InstanceType {
            of,
            is_nullable: false,
        })
    }

    /// The type of a list's elements.
    pub(super) fn element_type(&self, list: InstanceType) -> Option<Type> {
        self.structure(list.of).0.element()
    }

    pub(super) fn structure(&self, id: StructId) -> (&'_ Struct, &'_ StructNames) {
        (
            &self.module.analysis.structs.all[id.0],
            &self.names.structs[id.0],
        )
    }

    /// The Rust type of values of type `ty`.
    pub(super) fn representation(&self, ty: Type) -> String {
        match ty {
            Type::Number => "f64".to_owned(),
            Type::Integer => "i64".to_owned(),
            Type::OptionalInteger => "js::OptionalInteger".to_owned(),
            Type::Boolean => "bool".to_owned(),
            Type::BigInt(width) => width.representation().to_owned(),
            Type::OptionalBigInt(width) => {
                format!("js::OptionalBigInt<{}>", width.representation())
            }
            Type::String => "js::JsString".to_owned(),
            Type::OptionalNumber => "js::OptionalNumber".to_owned(),
            Type::OptionalBoolean => "js::OptionalBoolean".to_owned(),
            Type::OptionalString => "js::OptionalString".to_owned(),
            Type::Instance(ty) => {
                let holder = if ty.is_nullable {
                    ty.of.nullable()
                } else {
                    ty.of.instance()
                };
                format!("{holder}<{}>", self.type_name(ty.of))
            }
            Type::Mixed(of) => format!("js::Mixed<{}>", self.type_name(of)),
            Type::Tag | Type::OptionalTag => "js::Tag".to_owned(),
            Type::BuiltIn(BuiltInClass::Date) => "js::OwnDate".to_owned(),
            Type::Any
            | Type::Numbers(_)
            | Type::BuiltIn(BuiltInClass::DataView)
            | Type::Unknown
            | Type::Undefined => "js::Value".to_owned(),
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
            key: quote(untyped_name(property_name(&field.name))),
            object,
            ty: field.ty,
            is_link: field.is_link,
            is_tag: field.is_tag,
            is_fixed: field.is_fixed,
            is_nested: field.is_nested && field.is_fixed,
            is_lent: false,
            range: field.range,
            place: field.place,
            late: structure.is_late(index).then_some(index),
            is_starting: false,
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
            let _ = write!(fields, "{public}header: js::Header,");
            initial.push_str("header: js::Header::new(),");
        }
        if structure.is_opened {
            let _ = write!(fields, "{public}face: js::Face,");
            initial.push_str("face: ::std::default::Default::default(),");
            links.push_str("links.face(&self.face);");
        }
        let mut held_links = String::new();
        for held in self.held.get(&id).into_iter().flatten() {
            let _ = write!(fields, "{}: {},", held.field, held.rust);
            held_links.push_str(&held.links);
        }
        if !held_links.is_empty() {
            // Nothing changes these, so any cycle through them also goes through something else.
            let _ = write!(links, "if links.is_visiting() {{ {held_links} }}");
        }
        if structure.has_late_fields() {
            let _ = write!(
                fields,
                "{public}late: js::Late<{}>,",
                structure.late_words()
            );
            initial.push_str("late: ::std::default::Default::default(),");
        }
        if structure.is_family() {
            let _ = write!(fields, "{public}class: u32,");
        }
        if structure.boxing.is_some() {
            let _ = write!(fields, "{public}carrier: js::Carrier,");
            initial.push_str("carrier: ::std::default::Default::default(),");
        }
        if structure.is_error() {
            let _ = write!(fields, "{public}error: js::ErrorPart,");
            initial.push_str("error: ::std::default::Default::default(),");
        }
        for (index, (field, rust)) in structure.fields.iter().zip(&names.fields).enumerate() {
            if field.place != Place::Struct {
                continue;
            }
            let ty = match field.ty {
                _ if field.is_fixed => self.fixed_type(&self.field_access(id, index)),
                _ if field.is_tag => "::std::cell::Cell<js::Tag>".to_owned(),
                Type::Number if field.range.is_some() => "::std::cell::Cell<i64>".to_owned(),
                ty if ty.is_copied() => {
                    format!("::std::cell::Cell<{}>", self.representation(field.ty))
                }
                Type::Instance(ty) if field.is_link => {
                    let _ = write!(links, "links.link(&self.{rust});");
                    format!("js::Link<{}>", self.type_name(ty.of))
                }
                Type::Mixed(of) if field.is_link => {
                    let _ = write!(links, "links.mixed_link(&self.{rust});");
                    format!("js::MixedLink<{}>", self.type_name(of))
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
        let mut enumeration = String::new();
        if !structure.variants.is_empty() {
            let _ = write!(fields, "{public}{VARIANT}: {},", names.kinds);
            enumeration = self.enumeration(id);
        }
        let copied = if structure.is_small {
            "#[derive(Clone)] "
        } else {
            ""
        };
        let mut out = format!("\n{copied}{public}struct {name} {{ {fields} }}\n{enumeration}");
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

    /// The Rust type of a field that nothing changes.
    fn fixed_type(&self, access: &FieldAccess) -> String {
        let ty = self.representation(access.stored());
        if access.is_nested {
            format!("js::Nested<{ty}>")
        } else {
            ty
        }
    }

    /// Declares the enum with some of a struct's fields, and the methods that read them.
    fn enumeration(&self, id: StructId) -> String {
        let (structure, names) = self.structure(id);
        let (kinds, public) = (&names.kinds, public(structure));
        let mut variants = String::new();
        for (variant, own) in structure.variants.iter().zip(&names.variants) {
            variants.push_str(&own.name);
            if !variant.fields.is_empty() {
                let fields = variant.fields.iter().map(|&index| {
                    let ty = self.fixed_type(&self.field_access(id, index));
                    format!("{}: {ty}", names.fields[index])
                });
                let fields: Vec<_> = fields.collect();
                let _ = write!(variants, " {{ {} }}", fields.join(", "));
            }
            variants.push_str(", ");
        }
        let mut methods = String::new();
        for (index, rust) in names.fields.iter().enumerate() {
            let access = self.field_access(id, index);
            let mut arms = String::new();
            let mut has_all = true;
            for (variant, own) in structure.variants.iter().zip(&names.variants) {
                let name = &own.name;
                let _ = match access.place {
                    Place::Struct | Place::Bound | Place::Called => continue,
                    Place::Discriminant => {
                        let tag = tag_of(&quote(variant.tag.as_deref().unwrap_or_default()));
                        write!(arms, "{kinds}::{name} {{ .. }} => {tag}, ")
                    }
                    Place::Variant if variant.fields.contains(&index) => {
                        let value = match (access.is_copied(), access.is_nested) {
                            (true, _) => "*it",
                            (_, true) => "&**it",
                            _ => "it",
                        };
                        write!(arms, "{kinds}::{name} {{ {rust}: it, .. }} => {value}, ")
                    }
                    Place::Variant => {
                        has_all = false;
                        continue;
                    }
                };
            }
            if arms.is_empty() {
                continue;
            }
            let ty = self.representation(access.stored());
            if !has_all {
                let nothing = match access.stored() {
                    _ if access.is_copied() => "::std::default::Default::default()".to_owned(),
                    Type::Instance(_) | Type::OptionalString | Type::BuiltIn(_) => {
                        format!("const {{ &<{ty}>::UNDEFINED }}")
                    }
                    Type::Mixed(_) => format!("const {{ &<{ty}>::Undefined }}"),
                    _ => "&js::Value::Undefined".to_owned(),
                };
                let _ = write!(arms, "_ => {nothing}, ");
            }
            let reference = if access.is_copied() { "" } else { "&" };
            let _ = writeln!(
                methods,
                "#[inline] {public}fn {}(&self) -> {reference}{ty} {{ match &self.{VARIANT} {{ {arms} }} }}",
                access.method()
            );
        }
        format!(
            "\n{public}enum {kinds} {{ {variants} }}\n\nimpl {} {{ {methods} }}\n",
            names.name
        )
    }

    /// Code that does something with each field that `self` has, given the name and the value.
    pub(super) fn each_field(&self, id: StructId, code: impl Fn(&str, &str) -> String) -> String {
        let (structure, names) = self.structure(id);
        let each = |fields: &mut dyn Iterator<Item = usize>| {
            let fields = fields.map(|index| {
                let value = self.field_access(id, index).stored_value();
                code(property_name(&structure.fields[index].name), &value)
            });
            fields.collect::<String>()
        };
        if structure.form == Form::Class {
            let made = structure.classes.iter().enumerate();
            let made = made.filter(|(_, it)| it.is_constructed);
            let mut arms = made.map(|(class, it)| {
                let own = it.properties.iter().flatten();
                (class, each(&mut own.copied()))
            });
            if !structure.is_family() {
                return arms.next().map(|(_, code)| code).unwrap_or_default();
            }
            let arms = arms.map(|(class, code)| format!("{class} => {{ {code} }}"));
            let arms: String = arms.collect();
            return format!("match self.class {{ {arms} _ => {{}} }}");
        }
        if structure.variants.is_empty() {
            return each(&mut (0..structure.fields.len()));
        }
        let arms = structure.variants.iter().zip(&names.variants);
        let arms = arms.map(|(variant, own)| {
            let code = each(&mut variant.given.iter().copied());
            format!("{}::{} {{ .. }} => {{ {code} }}", names.kinds, own.name)
        });
        let arms: String = arms.collect();
        format!("match &self.{VARIANT} {{ {arms} }}")
    }

    /// The fields that the function which makes an object, of one of the variants if there are
    /// any, takes the values of.
    pub(super) fn given_fields(&self, of: StructId, variant: Option<usize>) -> Vec<usize> {
        let structure = self.structure(of).0;
        let own = variant.map_or(&[][..], |it| &structure.variants[it].fields);
        let is_given =
            |index: &usize| structure.fields[*index].place == Place::Struct || own.contains(index);
        (0..structure.fields.len()).filter(is_given).collect()
    }

    /// Declares the structs for objects that literals make.
    fn object_structs(&self) -> String {
        let mut out = String::new();
        for (index, structure) in self.module.analysis.structs.all.iter().enumerate() {
            let is_object = matches!(structure.form, Form::Object | Form::Tuple);
            if structure.module != self.place || !is_object {
                continue;
            }
            let id = structure.id(index);
            let (declaration, _) = self.declare_struct(id);
            let (names, public) = (&self.names.structs[index], public(structure));
            let _ = writeln!(out, "{declaration}");
            let variants = names.variants.iter().enumerate();
            let variants = variants.map(|(index, it)| (Some(index), &it.new));
            let mut makers: Vec<_> = variants.collect();
            if makers.is_empty() {
                makers.push((None, &names.new));
            }
            let name = &names.name;
            for (variant, new) in makers {
                let mut parameters = String::new();
                let mut values = String::new();
                let mut own = String::new();
                if structure.is_cyclic {
                    values.push_str("header: js::Header::new(),");
                }
                if structure.is_opened {
                    values.push_str("face: ::std::default::Default::default(),");
                }
                if structure.has_late_fields() {
                    values.push_str("late: ::std::default::Default::default(),");
                }
                let held = self.held.get(&id).into_iter().flatten();
                for (index, held) in held.enumerate() {
                    let _ = write!(parameters, "held_{index}: {},", held.rust);
                    let _ = write!(values, "{}: held_{index},", held.field);
                }
                // The object is newer than all it refers to, so the collector needs no note of that.
                for index in self.given_fields(id, variant) {
                    let access = self.field_access(id, index);
                    let ty = self.representation(access.stored());
                    let _ = write!(parameters, "argument_{index}: {ty},");
                    let values = if access.place == Place::Variant {
                        &mut own
                    } else {
                        &mut values
                    };
                    let rust = &access.name;
                    let _ = match access.maker() {
                        Some(maker) => write!(values, "{rust}: {maker}(argument_{index}),"),
                        None => write!(values, "{rust}: argument_{index},"),
                    };
                }
                if let Some(variant) = variant {
                    let (kinds, variant) = (&names.kinds, &names.variants[variant].name);
                    let _ = write!(values, "{VARIANT}: {kinds}::{variant} {{ {own} }},");
                }
                let _ = write!(
                    out,
                    "{public}fn {new}({parameters}) -> {instance}<{name}> {{
                        {instance}::new({name} {{ {values} }})
                    }}\n",
                    instance = id.instance(),
                );
            }
            if structure.is_opened {
                out.push_str(&self.faced_struct(id));
                out.push_str(&self.faced_literal(id));
            }
            if structure.is_written {
                out.push_str(&self.write_json(id));
            }
            if structure.is_shown {
                out.push_str(&self.copy_object(id));
            }
            if structure.is_cloned && !structure.is_small {
                out.push_str(&self.clone_struct(id));
            }
        }
        out
    }

    /// The field of an instance that isn't nullish.
    pub(super) fn field_access(&self, of: StructId, index: usize) -> FieldAccess {
        let (structure, names) = self.structure(of);
        let field = &structure.fields[index];
        FieldAccess {
            name: names.fields[index].clone(),
            key: quote(untyped_name(property_name(&field.name))),
            object: InstanceType {
                of,
                is_nullable: false,
            },
            ty: field.ty,
            is_link: field.is_link,
            is_tag: field.is_tag,
            is_fixed: field.is_fixed,
            is_nested: field.is_nested && field.is_fixed,
            is_lent: false,
            range: field.range,
            place: field.place,
            late: structure.is_late(index).then_some(index),
            is_starting: false,
        }
    }

    /// The same for an instance whose constructor runs.
    fn starting_field(&self, of: StructId, index: usize) -> FieldAccess {
        FieldAccess {
            is_starting: true,
            ..self.field_access(of, index)
        }
    }

    /// Whether `object` is the instance whose constructor this code is directly in.
    pub(super) fn is_starting(&self, object: &Expression<'a>) -> bool {
        matches!(object.without_parentheses(), Expression::ThisExpression(_))
            && self
                .receiver_of(self.frame)
                .is_some_and(|this| self.is_constructor_of(this.of, |_| true))
    }

    /// Whether this code is directly in the constructor of one of a struct's classes for which `test`
    /// holds.
    fn is_constructor_of(&self, of: StructId, test: impl Fn(usize) -> bool) -> bool {
        let analysis = &self.module.analysis;
        let mut classes = self.structure(of).0.classes.iter().enumerate();
        classes.any(|(index, class)| {
            class.module == self.place
                && test(index)
                && class
                    .constructor
                    .is_some_and(|it| analysis.frame_of[&it] == self.frame)
        })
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
        let is_array = matches!(pattern, BindingPattern::ArrayPattern(_));
        if is_array && !matches!(self.structure(ty.of).0.form, Form::List | Form::Tuple) {
            return false;
        }
        if is_array && let Some((parts, _)) = self.texts(object) {
            self.take_parts(&taken, ty, &parts, out);
            return true;
        }
        let value = self.expression(object);
        let source = self.unique("source");
        // A variable that nothing changes still has it for as long as these are in scope.
        let is_kept = value.ty == Type::Instance(ty)
            && matches!(value.kind, Kind::Variable(Some(symbol)) if !self.module.scoping.symbol_is_mutated(symbol));
        if is_kept {
            self.lend(&value);
        }
        let (kept, known) = if is_kept {
            (value.by_ref(), "known_ref")
        } else {
            (value.represented_as(Type::Instance(ty)), "known")
        };
        let _ = writeln!(out, "let {source} = {kept};");
        if is_array {
            if ty.is_nullable {
                // V8 names what isn't iterable only if that is simple.
                let name = self.describe(object);
                let name = if name.contains(['.', '(', '[']) {
                    ""
                } else {
                    &*name
                };
                let _ = writeln!(
                    out,
                    "if {source}.is_nullish() {{ js::iterate(&{source}.nullish(), {})?; }}
                    let {source} = {source}.{known}();",
                    quote(name)
                );
            }
            self.take_elements(&taken, ty, &source, out);
            return true;
        }
        if ty.is_nullable {
            let _ = writeln!(
                out,
                "if {source}.is_nullish() {{
                    js::require_object_coercible(&{source}.nullish(), {}, {})?;
                }}
                let {source} = {source}.{known}();",
                quote(&self.describe(object)),
                quote(taken[0].name)
            );
        }
        if self.structure(ty.of).0.form == Form::Record {
            let known = InstanceType {
                is_nullable: false,
                ..ty
            };
            let record = Ex::instance(source, known);
            for it in &taken {
                let value = self.entry_named(&record, it.name);
                let value = self.or_default(value, it);
                self.declare(it.symbol, &value, out);
            }
            return true;
        }
        for it in taken {
            let holds = self.variable(it.symbol).map(|it| it.ty);
            let fields = &self.structure(ty.of).0.fields;
            let name = self.module.analysis.field_name(object.node_id(), it.name);
            let Some(index) = fields.iter().position(|field| field.name == name) else {
                let accessor = Accessor {
                    call: it.node,
                    member: it.node,
                    of: InstanceType {
                        is_nullable: false,
                        ..ty
                    },
                    name: it.name.to_owned(),
                };
                let instance = if is_kept {
                    source.clone()
                } else {
                    format!("&{source}")
                };
                let value = self.get_accessor(&accessor, &instance);
                self.declare(it.symbol, &value, out);
                continue;
            };
            let is_lasting = fields[index].is_lasting;
            let mut access = self.field_access(ty.of, index);
            access.is_lent = is_lasting && !access.is_fixed && !access.is_copied();
            let mut value = access.get(&source);
            // The instance stays in its variable for as long as these are in scope.
            value.borrows = is_lasting.then_some(Lender::Scope);
            if let Some(default) = it.default {
                let key = format!("js::key!({})", quote(self.js_name(it.symbol)));
                value = match access.ty {
                    _ if let Some(ty @ Type::Mixed(_)) = holds => {
                        self.mixed_or(&value, default, &key, ty)
                    }
                    // Never `undefined`.
                    Type::Number | Type::Boolean | Type::String => value,
                    Type::Instance(field) if !field.is_nullable => value,
                    Type::Instance(_) => self.instance_or(&value, default, &key, it.symbol),
                    // Always `undefined`, as no object has the property.
                    _ if matches!(holds, Some(Type::Instance(_))) => {
                        self.instance_or(&value, default, &key, it.symbol)
                    }
                    _ => self.with_default(&value, default, &key),
                };
            }
            self.declare(it.symbol, &value, out);
        }
        true
    }

    /// Declares the variables that an array pattern gives elements of a tuple or list.
    pub(super) fn take_elements(
        &mut self,
        taken: &[Taken<'_, 'a>],
        ty: InstanceType,
        source: &str,
        out: &mut String,
    ) {
        for it in taken {
            if let Some(start) = it.rest {
                let list = InstanceType {
                    is_nullable: false,
                    ..ty
                };
                let value = Ex::instance(format!("{source}.rest({start}.0)"), list);
                self.declare(it.symbol, &value, out);
                continue;
            }
            let index = INDEXES.iter().position(|name| *name == it.name);
            let value = self.element_of(ty, source, index.unwrap_or_default());
            let value = self.or_default(value, it);
            self.declare(it.symbol, &value, out);
        }
    }

    /// Declares the variables that an array pattern gives parts of a text.
    fn take_parts(
        &mut self,
        taken: &[Taken<'_, 'a>],
        ty: InstanceType,
        parts: &str,
        out: &mut String,
    ) {
        let name = self.unique("parts");
        let _ = writeln!(out, "let mut {name} = {parts};");
        let element = stored_element(self.element_type(ty).unwrap_or(Type::Any));
        let mut next = 0;
        for it in taken {
            let index = it
                .rest
                .map_or_else(|| INDEXES.iter().position(|name| *name == it.name), Some);
            let index = index.unwrap_or_default();
            for _ in next..index {
                let _ = writeln!(out, "{name}.skip_part();");
            }
            next = index + 1;
            let value = if it.rest.is_some() {
                let list = self.type_name(ty.of);
                let ty = InstanceType {
                    is_nullable: false,
                    ..ty
                };
                Ex::instance(
                    format!("js::Instance::<{list}>::collected({name}.collect())"),
                    ty,
                )
            } else {
                let value = returned(element, format!("{name}.take_part()"));
                self.or_default(value, it)
            };
            self.declare(it.symbol, &value, out);
        }
    }

    /// What a pattern takes from an array or a dictionary, or its default if that is `undefined`.
    fn or_default(&mut self, value: Ex, it: &Taken<'_, 'a>) -> Ex {
        let Some(default) = it.default else {
            return value;
        };
        let holds = self.variable(it.symbol).map(|it| it.ty);
        let key = format!("js::key!({})", quote(self.js_name(it.symbol)));
        match value.ty {
            _ if let Some(ty @ Type::Mixed(_)) = holds => self.mixed_or(&value, default, &key, ty),
            Type::Number | Type::Boolean | Type::String => value,
            Type::Instance(field) if !field.is_nullable => value,
            Type::Instance(_) => self.instance_or(&value, default, &key, it.symbol),
            _ => self.with_default(&value, default, &key),
        }
    }

    /// A union with instances, or `default` if it is `undefined`, for a variable of type `ty`.
    fn mixed_or(&mut self, value: &Ex, default: &Expression<'a>, key: &str, ty: Type) -> Ex {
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
        let node = it.node_id.get();
        let ty = match self.module.analysis.structs.types.get(&node) {
            Some(ty) => *ty,
            None => match self.module.analysis.structs.faced.get(&node)? {
                Type::Instance(ty) if self.own == Some(node) => *ty,
                _ => return None,
            },
        };
        if self.structure(ty.of).0.form == Form::Record {
            return Some(self.record_literal(it, ty));
        }
        let parts = parts(it)?;
        let fields = self.field_names(ty.of);
        let variants = &self.module.analysis.structs.variants;
        let variant = variants.get(&it.node_id.get()).copied();
        let new = self.object_maker(ty.of, variant);
        let own = self.given_fields(ty.of, variant);
        let mut told = self.structure(ty.of).0.fields.iter();
        let told = told.position(|field| field.place == Place::Discriminant);
        // Nor does the object have the fields with functions that calls only go through.
        let functions = self.structure(ty.of).0.fields.iter();
        let is_function: Vec<bool> = functions.map(|it| it.place == Place::Called).collect();
        let is_told = |index: &usize| told == Some(*index) || is_function[*index];
        let held = self.called_functions(&parts, ty.of);
        let analysis = &self.module.analysis;
        let place = |name: &str| {
            let name = analysis.field_name(it.node_id.get(), name);
            fields.iter().position(|field| field == name)
        };
        let places: Option<Vec<_>> = parts
            .iter()
            .map(|part| match part {
                Part::Property(name, _) => place(name),
                Part::Computed(..) | Part::Spread(_) => None,
            })
            .collect();
        if places.is_some_and(|places| {
            let places = places.into_iter().filter(|it| !is_told(it));
            places.eq(own.iter().copied())
        }) {
            let mut values = Vec::new();
            for part in parts {
                if let Part::Property(name, value) = part
                    && let Some(field) = place(name)
                    && !is_told(&field)
                {
                    values.push(self.given_value(ty.of, field, name, value));
                }
            }
            values.splice(0..0, held);
            return Some(Ex::instance(format!("{new}({})", values.join(", ")), ty));
        }
        // The values are evaluated in the literal's order.
        let mut code = "{ ".to_owned();
        let mut given = vec![None; fields.len()];
        // Properties that other code gave the object of the same kind that is spread first.
        let mut added = None;
        // A literal's own property hides what is spread before it.
        let is_replaced = |field: &String, from: usize| {
            let mut later = parts[from..].iter();
            later.any(|part| matches!(part, Part::Property(name, _) if field == name))
        };
        for (index, part) in parts.iter().copied().enumerate() {
            match part {
                Part::Property(name, value) => {
                    let Some(field) = place(name) else {
                        continue;
                    };
                    if self.is_called(value) {
                        continue;
                    }
                    let value = self.given_value(ty.of, field, name, value);
                    let name = self.temporary(&format!("value_{index}"));
                    let _ = write!(code, "let {name} = {value}; ");
                    given[field] = Some(name);
                }
                // These are dictionaries.
                Part::Computed(..) => {}
                Part::Spread(object) => {
                    let Type::Instance(from) = self.type_of(object) else {
                        continue;
                    };
                    let value = self.expression(object);
                    let source = self.temporary(&format!("source_{index}"));
                    let _ = write!(code, "let {source} = {}; ", value.by_ref());
                    if index == 0 && from == ty && self.structure(ty.of).0.is_opened {
                        let name = self.temporary("added");
                        let _ = write!(
                            code,
                            "let {name} = js::AddedProperties::of({source})?; "
                        );
                        added = Some(name);
                    }
                    let own = self.field_names(from.of);
                    for (position, property) in own.iter().enumerate() {
                        let Some(field) = fields.iter().position(|it| it == property) else {
                            continue;
                        };
                        if is_replaced(property, index) {
                            continue;
                        }
                        let stored = self.field_access(ty.of, field).stored();
                        let access = self.field_access(from.of, position);
                        let value = if from.is_nullable {
                            let value = access.get("it").represented_as(stored);
                            format!("{source}.object().map(|it| {value}).unwrap_or_default()")
                        } else {
                            access.get(&source).represented_as(stored)
                        };
                        let name = self.temporary(&format!("value_{index}_{position}"));
                        let _ = write!(code, "let {name} = {value}; ");
                        given[field] = Some(name);
                    }
                }
            }
        }
        let given = own.iter().map(|index| {
            given[*index]
                .take()
                .unwrap_or_else(|| "::std::default::Default::default()".to_owned())
        });
        let arguments: Vec<_> = held.into_iter().chain(given).collect();
        let _ = match added {
            Some(added) => write!(
                code,
                "{added}.add_to({new}({}))? }}",
                arguments.join(", ")
            ),
            None => write!(code, "{new}({}) }}", arguments.join(", ")),
        };
        Some(Ex::instance(code, ty))
    }

    /// `Object.assign(target, source)`, if that assigns fields.
    pub(super) fn assigned(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let Type::Instance(ty) = self.type_of(object_assign(it)?.0) else {
            return None;
        };
        let result = self.temporary("assigned");
        let sets = self.assign_fields(it, Some(&result))?;
        Some(Ex::instance(sets, ty))
    }

    /// The same as a statement, or as a block that has the target, for which it uses the variable
    /// `result`.
    pub(super) fn assign_fields(
        &mut self,
        it: &CallExpression<'a>,
        result: Option<&str>,
    ) -> Option<String> {
        let lacked = self.module.analysis.structs.assigns.get(&it.node_id.get());
        let lacked = lacked.cloned()?;
        let (target, source) = object_assign(it)?;
        let (Type::Instance(to), Type::Instance(from)) =
            (self.type_of(target), self.type_of(source))
        else {
            return None;
        };
        let (to_name, from_name) = (self.temporary("target"), self.temporary("source"));
        let target = self.expression(target);
        let source = self.expression(source);
        let target = match result {
            Some(result) => format!(
                "let {result} = {}; let {to_name} = &{result};",
                target.owned()
            ),
            None => format!("let {to_name} = {};", target.by_ref()),
        };
        let start = format!("{target} let {from_name} = {};", source.by_ref());
        let mut sets = String::new();
        let fields = self.field_names(to.of);
        for (index, name) in self.field_names(from.of).iter().enumerate() {
            let Some(field) = fields.iter().position(|field| field == name) else {
                continue;
            };
            let value = self.field_access(from.of, index).get(&from_name);
            let access = self.field_access(to.of, field);
            if lacked.contains(name) {
                let value = Ex {
                    ty: value.ty,
                    ..Ex::value(value.represented_as(value.ty))
                };
                let set = access.set(
                    &to_name,
                    &Ex {
                        code: "value".to_owned(),
                        ..value.clone()
                    },
                );
                let _ = write!(
                    sets,
                    "{{ let value = {}; if !value.is_undefined() {{ {set} }} }}",
                    value.code
                );
            } else {
                sets.push_str(&access.set(&to_name, &value));
            }
        }
        let sets = if from.is_nullable {
            format!("if let Some({from_name}) = {from_name}.object() {{ {sets} }}")
        } else {
            sets
        };
        Some(match result {
            Some(result) => format!("{{ {start} {sets} {result} }}"),
            None => format!("{{ {start} {sets} }}\n"),
        })
    }

    /// The function that makes objects of a kind, of one of its variants if there are any.
    pub(super) fn object_maker(&self, id: StructId, variant: Option<usize>) -> String {
        let Some(variant) = variant else {
            return self.maker(id);
        };
        let (structure, names) = self.structure(id);
        self.item(structure.module, &names.variants[variant].new)
    }

    pub(super) fn field_names(&self, of: StructId) -> Vec<String> {
        let fields = self.structure(of).0.fields.iter();
        fields.map(|field| field.name.clone()).collect()
    }

    /// The value that a literal gives a field.
    fn given_value(
        &mut self,
        of: StructId,
        field: usize,
        name: &str,
        value: &Expression<'a>,
    ) -> String {
        let stored = self.field_access(of, field).stored();
        let key = format!("js::key!({})", quote(name));
        self.named(value, &key).represented_as(stored)
    }

    /// Lowers a class to a struct with functions for what the program calls of it. Nothing needs
    /// an object for the class. `class` is its number among those of the struct.
    pub(super) fn struct_class(
        &mut self,
        it: &Class<'a>,
        id: StructId,
        class: usize,
        out: &mut String,
    ) {
        let parent = self.module.analysis.structs.all[id.0].classes[class].parent;
        if let Some(check) = parent.and_then(|it| self.check_declared(id, it)) {
            let _ = writeln!(out, "{check}");
        }
        if let Some(declared) = self.declared(id, class) {
            let _ = writeln!(out, "{declared}.set(true);");
            let name = declared.rsplit("::").next().unwrap_or(&declared);
            let _ = write!(
                self.items,
                "\n::std::thread_local! {{
                    pub static {name}: ::std::cell::Cell<bool> = const {{ ::std::cell::Cell::new(false) }};
                }}\n",
            );
        }
        let structure = &self.module.analysis.structs.all[id.0];
        let class = &structure.classes[class];
        if structure.is_family() {
            self.family_class(it, id, class);
            return;
        }
        let names = &self.names.structs[id.0];
        let (name, new) = (&names.name, &names.new);
        let (declaration, initial) = self.declare_struct(id);
        self.items.push_str(&declaration);
        let mut start = self.instance_fields(it, id, class);
        // What the fields call takes `this` by reference, as it is in methods.
        if ["(this,", "(this)", " this,", " this)"]
            .iter()
            .any(|passed| start.contains(passed))
        {
            start = format!("{{ let this = &this; {start} }}\n");
        }
        self.struct_methods(it, id, class);
        let faced = self.faced_struct(id);
        self.items.push_str(&faced);
        self.faced_class(it, id, 0);
        let (signature, arguments) = self.passed_on(id, class, Native::Nothing);
        if let Some(constructor) = &class.constructor {
            let _ = writeln!(
                start,
                "self::{}(&this{arguments})?;",
                self.names.direct[self.place][constructor]
            );
        }
        let _ = write!(
            self.items,
            "\n{}fn {new}({signature}) -> js::Completion<{instance}<{name}>> {{
                let this = {instance}::new({name} {{ {initial} }}); {start} Ok(this)
            }}\n",
            public(structure),
            instance = id.instance(),
        );
    }

    /// Lowers a class that shares its struct with those it extends or that extend it.
    fn family_class(&mut self, it: &Class<'a>, id: StructId, class: &StructClass) {
        let structure = &self.module.analysis.structs.all[id.0];
        let public = public(structure);
        let (declaration, initial) = self.declare_struct(id);
        let Some(number) = structure
            .classes
            .iter()
            .position(|it| std::ptr::eq(it, class))
        else {
            return;
        };
        if number == 0 {
            self.items.push_str(&declaration);
            let faced = self.faced_struct(id);
            self.items.push_str(&faced);
        }
        if !class.is_used {
            return;
        }
        let fields = self.instance_fields(it, id, class);
        self.struct_methods(it, id, class);
        self.faced_class(it, id, number);
        let name = self.type_name(id);
        let names = &self.names.structs[id.0].classes[number];
        let native = if structure.is_error_class(number) {
            Native::Error
        } else if structure.is_emitter_class(number) {
            Native::Emitter
        } else if structure.is_kept_class(number) {
            Native::Collection
        } else {
            Native::Nothing
        };
        let (signature, arguments) = self.passed_on(id, class, native);
        let constructor = class.constructor.map(|constructor| {
            let name = &self.names.direct[self.place][&constructor];
            format!("self::{name}(this{arguments})?;")
        });
        if class.is_emitter
            && let Some(heritage) = &it.heritage
        {
            let start = names.start.clone();
            let emitter = self.expression(&heritage.expression);
            // The default for all emitters is the one at this time.
            let mut own = self.graph.0.iter().filter(|it| !it.is_library);
            let now = if own.any(|it| it.source.contains("captureRejections")) {
                "let _face = js::face(this);"
            } else {
                ""
            };
            let _ = write!(
                self.items,
                "\nfn {start}(this: &js::Instance<{name}>, options: js::Value) -> js::Completion<()> {{
                    {now} js::start_emitter({}, this, options)
                }}\n",
                emitter.by_ref()
            );
        }
        let names = &self.names.structs[id.0].classes[number];
        let code = match (class.parent, constructor) {
            (None, None) if class.native.is_some() => {
                let start = self.start_error(id, "this", "argument_0", "&argument_1");
                start + &fields
            }
            (None, None) if class.is_emitter => {
                format!("self::{}(this, argument_0)?; {fields}", names.start)
            }
            (None, None) if class.is_kept => {
                self.start_collection(id, "this", Some("argument_0".to_owned())) + &fields
            }
            // It starts with `super(…)`, which runs the initialisers too.
            (parent, Some(constructor))
                if parent.is_some()
                    || class.native.is_some()
                    || class.is_emitter
                    || class.is_kept =>
            {
                if !fields.is_empty() {
                    let _ = write!(
                        self.items,
                        "\nfn {}(this: &js::Instance<{name}>) -> js::Completion<()> {{ {fields} Ok(()) }}\n",
                        names.fields
                    );
                }
                constructor
            }
            (Some(parent), None) => {
                let parent = self.class_init(id, parent);
                format!("{parent}(this{arguments})?; {fields}")
            }
            (_, constructor) => fields + &constructor.unwrap_or_default(),
        };
        let _ = write!(
            self.items,
            "\n{public}fn {}(this: &js::Instance<{name}>, {signature}) -> js::Completion<()> {{ {code} Ok(()) }}\n",
            names.init
        );
        if class.is_constructed {
            let _ = write!(
                self.items,
                "\n{public}fn {}({signature}) -> js::Completion<js::Instance<{name}>> {{
                    let this = js::Instance::new({name} {{ class: {number}, {initial} }});
                    self::{}(&this{arguments})?; Ok(this)
                }}\n",
                names.new, names.init
            );
        }
    }

    /// Code that gives an instance the collection that it is.
    fn start_collection(&self, id: StructId, this: &str, filled: Option<String>) -> String {
        let start = self
            .kept_field(id)
            .zip(filled)
            .map(|((ty, access), it)| access.set(this, &Ex::instance(it, ty)));
        start.unwrap_or_default()
    }

    /// The collection that such an instance gets, for the arguments of a `new` or `super(…)`.
    pub(super) fn given_collection(
        &mut self,
        id: StructId,
        arguments: &[Argument<'a>],
    ) -> Option<String> {
        let (ty, _) = self.kept_field(id)?;
        if self.structure(ty.of).0.form == Form::List {
            return Some(self.new_elements(ty, arguments)?.owned());
        }
        let from = arguments.first().and_then(Argument::as_expression);
        Some(self.filled(ty, from)?.owned())
    }

    /// Code that does what the constructor of `Error` does with a message, which is a
    /// `js::OptionalString`, and options.
    fn start_error(&self, id: StructId, this: &str, message: &str, options: &str) -> String {
        let Some(index) = self.structure(id).0.message() else {
            return String::new();
        };
        let text = Ex::string(format!("{this}.error.start({message}, {options})?"));
        self.field_access(id, index).set(this, &text)
    }

    /// The arguments for that.
    pub(super) fn error_arguments(operands: &[Ex]) -> (String, String) {
        let message = operands.first().map_or_else(
            || undefined(Type::OptionalString).to_owned(),
            |it| match it.ty {
                Type::String | Type::OptionalString => it.represented_as(Type::OptionalString),
                _ => format!("js::error_message({})?", it.by_ref()),
            },
        );
        let options = operands.get(1).cloned().unwrap_or_else(Ex::undefined);
        (message, options.owned())
    }

    /// Whether this is one of the statements in the constructor of an error that say what it is
    /// for the language, which nothing has to run.
    pub(super) fn is_error_statement(&self, it: &Statement<'a>) -> bool {
        let Some(this) = self.receiver_of(self.frame) else {
            return false;
        };
        let structure = self.structure(this.of).0;
        let is_constructor =
            self.is_constructor_of(this.of, |index| structure.is_error_class(index));
        if !is_constructor {
            return false;
        }
        ErrorStatement::of(&self.module.scoping, it).is_some()
    }

    /// The path of the function that runs the constructor of one of the classes of a struct.
    fn class_init(&self, id: StructId, class: usize) -> String {
        let (structure, names) = self.structure(id);
        self.item(structure.classes[class].module, &names.classes[class].init)
    }

    /// Parameters like those of the constructor that `new` of a class runs, and code that passes
    /// them on after another argument.
    fn passed_on(&self, id: StructId, class: &StructClass, native: Native) -> (String, String) {
        if class.runs.is_none() {
            let (signature, arguments) = match native {
                Native::Collection => {
                    let kept = self.kept_field(id).map(|(ty, _)| Type::Instance(ty));
                    let ty = kept.map_or_else(String::new, |ty| self.representation(ty));
                    return (format!("argument_0: {ty},"), ", argument_0".to_owned());
                }
                Native::Nothing => ("", ""),
                Native::Error => (
                    "argument_0: js::OptionalString, argument_1: js::Value,",
                    ", argument_0, argument_1",
                ),
                Native::Emitter => ("argument_0: js::Value,", ", argument_0"),
            };
            return (signature.to_owned(), arguments.to_owned());
        }
        let (mut signature, mut arguments) = (String::new(), String::new());
        let runs = class.runs.and_then(|(place, function)| {
            let direct = self.graph.0[place].analysis.direct.get(&function)?;
            Some(self.parameter_types_of(place, direct))
        });
        for (index, parameter) in runs.into_iter().flatten().enumerate() {
            let _ = write!(signature, "argument_{index}: {parameter},");
            let _ = write!(arguments, ", argument_{index}");
        }
        (signature, arguments)
    }

    /// Code that gives the fields of `this` the values that a class's declarations have.
    fn instance_fields(&mut self, it: &Class<'a>, id: StructId, class: &StructClass) -> String {
        let analysis = &self.module.analysis;
        let structure = &analysis.structs.all[id.0];
        let this = InstanceType {
            of: id,
            is_nullable: false,
        };
        let mut out = String::new();
        if let Some(above) = class.begins(structure) {
            let _ = writeln!(out, "this.late.begin({above});");
        }
        for element in &it.body.body {
            if let ClassElement::PropertyDefinition(property) = element
                && let Some((field, key)) = match &property.key {
                    PropertyKey::StaticIdentifier(key) => {
                        Some((key.name.to_string(), key.name.to_string()))
                    }
                    PropertyKey::PrivateIdentifier(key) => {
                        let name = format!("#{}", untyped_name(&key.name));
                        Some((analysis.private_field(key), name))
                    }
                    _ => None,
                }
                && let Some(index) = structure.fields.iter().position(|it| it.name == field)
            {
                let Some(initializer) = &property.value else {
                    // A method that `super(…)` called could have assigned it.
                    if class.resets.contains(&index) {
                        let code = self.starting_field(id, index).set("this", &Ex::undefined());
                        let _ = writeln!(out, "{code}");
                    }
                    continue;
                };
                let access = self.starting_field(id, index);
                let frame = analysis.frame_of[&property.node_id.get()];
                let body = Body {
                    receiver: Some(Type::Instance(this)),
                    ..Body::PLAIN
                };
                let key = function_name(property).unwrap_or(&key);
                let key = format!("js::key!({})", quote(key));
                if self.is_called(initializer) {
                    self.in_function(frame, body, |this| this.typed_function(initializer, &key));
                    continue;
                }
                let value = self.in_function(frame, body, |this| this.named(initializer, &key));
                let _ = writeln!(out, "{}", access.set("this", &value));
            }
        }
        // An initialiser that calls something could make another instance, and so on.
        if out.contains('?') {
            out.insert_str(0, "let _depth = js::Depth::enter()?;");
        }
        out
    }

    /// Lowers the constructor of a class and its methods that are called.
    fn struct_methods(&mut self, it: &Class<'a>, id: StructId, class: &StructClass) {
        let this = Type::Instance(InstanceType {
            of: id,
            is_nullable: false,
        });
        for element in &it.body.body {
            let ClassElement::MethodDefinition(method) = element else {
                continue;
            };
            let function = method.value.node_id.get();
            if class.constructor != Some(function) && !class.methods.contains(&function) {
                continue;
            }
            if let Some(direct) = self.module.analysis.direct.get(&function) {
                self.direct_function(&method.value, direct, this);
            }
        }
    }

    /// `super(…)` in a constructor of a struct's class.
    pub(super) fn parent_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let call = it.node_id.get();
        let analysis = &self.module.analysis;
        let &(id, number) = analysis.structs.super_calls.get(&call)?;
        let class = &analysis.structs.all[id.0].classes[number];
        let expressions = it.arguments.iter();
        let expressions: Vec<_> = expressions.filter_map(|it| it.as_expression()).collect();
        let kept = class
            .is_kept
            .then(|| self.given_collection(id, &it.arguments));
        let frame = &analysis.frames[self.frame.0];
        let is_held = frame.shared.contains(&Capture::This);
        let own = if is_held {
            "own_this".to_owned()
        } else {
            self.this().by_ref()
        };
        let mut arguments = vec![own];
        let mut code = if class.native.is_some() {
            let (message, options) = Self::error_arguments(&self.operands(&expressions));
            let start = self.start_error(id, &arguments[0], &message, &format!("&{options}"));
            format!("{{ {start}")
        } else if let Some(kept) = kept {
            format!("{{ {}", self.start_collection(id, &arguments[0], kept))
        } else if class.is_emitter {
            let options = self.operands(&expressions).into_iter().next();
            let options = options.map_or_else(|| undefined(Type::Any).to_owned(), |it| it.owned());
            let start = &self.names.structs[id.0].classes[number].start;
            format!("{{ self::{start}({}, {options})?;", arguments[0])
        } else {
            let of = (id, class.parent?);
            arguments.extend(self.constructor_arguments(call, Some(of), &it.arguments));
            format!(
                "{{ {}({})?;",
                self.class_init(of.0, of.1),
                arguments.join(", ")
            )
        };
        if is_held {
            let hold = self.holding(id, "hold");
            let _ = write!(code, "this.{hold}(js::Nullable::of(own_this.clone()));");
        }
        if class.has_initializers
            || !class.resets.is_empty()
            || class.begins(self.structure(id).0).is_some()
        {
            let _ = write!(
                code,
                "self::{}({})?;",
                self.names.structs[id.0].classes[number].fields, arguments[0]
            );
        }
        code.push_str("js::Value::Undefined }");
        Some(Ex::value(code))
    }

    /// A call of a method that classes sharing a struct have several of, or only some have.
    pub(super) fn dispatched_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let call = it.node_id.get();
        self.module.analysis.dispatches.get(&call)?;
        let error = format!("{} is not a function", self.describe(&it.callee));
        match &it.callee {
            Expression::StaticMemberExpression(member) => {
                let name = member.property.name.as_str();
                self.dispatched(
                    call,
                    &member.object,
                    member.optional,
                    name,
                    &it.arguments,
                    &error,
                )
            }
            Expression::PrivateFieldExpression(member) => {
                let name = member.field.name.as_str();
                self.dispatched(
                    call,
                    &member.object,
                    member.optional,
                    name,
                    &it.arguments,
                    &error,
                )
            }
            Expression::ComputedMemberExpression(member) => {
                let targets = self.module.analysis.dispatches.get(&call)?;
                let (_, target) = targets.first()?;
                let function = &self.graph.0[target.module].analysis.direct[&target.function];
                self.dispatched(
                    call,
                    &member.object,
                    member.optional,
                    function.symbol_name(),
                    &it.arguments,
                    &error,
                )
            }
            _ => None,
        }
    }

    /// Calls the getter that reading `object.name` runs, if the object is an instance with one.
    /// `node` is the member expression.
    pub(super) fn getter_call(
        &mut self,
        node: NodeId,
        object: &Expression<'a>,
        is_optional: bool,
        name: &str,
    ) -> Option<Ex> {
        let analysis = &self.module.analysis;
        if analysis.dispatches.contains_key(&node) {
            return self.dispatched(node, object, is_optional, name, &[], "");
        }
        let (place, function) = self.called(node)?;
        let instance = if matches!(object, Expression::Super(_)) {
            self.this()
        } else {
            self.object_of(object, is_optional)
        };
        let receiver = receiver(&instance, name);
        let path = self.item(place.0, &self.names.direct[place.0][&place.1]);
        Some(returned(function.result(), format!("{path}({receiver})?")))
    }

    /// The accessors that an assignment or update `call` of `object.name` calls, if the object is
    /// an instance with some. `member` is the member expression.
    pub(super) fn accessor(
        &self,
        call: NodeId,
        member: NodeId,
        object: &Expression<'a>,
        name: &str,
    ) -> Option<Accessor> {
        let is_dispatched = self.module.analysis.dispatches.contains_key(&call);
        if !is_dispatched && self.called(call).is_none() {
            return None;
        }
        let Type::Instance(of) = self.type_of(object) else {
            return None;
        };
        Some(Accessor {
            call,
            member,
            of,
            name: name.to_owned(),
        })
    }

    /// Calls the getter for `object`, a reference to the instance.
    pub(super) fn get_accessor(&mut self, it: &Accessor, object: &str) -> Ex {
        let receiver = if it.of.is_nullable {
            format!("{object}.reading({})?", quote(&it.name))
        } else {
            object.to_owned()
        };
        if let Some(value) = self.dispatch(it.member, it.of.of, &receiver, &[], "") {
            return value;
        }
        let Some((place, function)) = self.called(it.member) else {
            return Ex::undefined();
        };
        let path = self.item(place.0, &self.names.direct[place.0][&place.1]);
        returned(function.result(), format!("{path}({receiver})?"))
    }

    /// Calls the setter for `object`, a reference to the instance, as a statement.
    pub(super) fn set_accessor(&mut self, it: &Accessor, object: &str, value: &Ex) -> String {
        let receiver = if it.of.is_nullable {
            format!("{object}.assigning({})?", quote(&it.name))
        } else {
            object.to_owned()
        };
        // The value is evaluated before the object is checked.
        let name = self.temporary("value");
        let held = value.represented_as(value.ty);
        let bound = Ex {
            ty: value.ty,
            ..Ex::value(name.clone())
        };
        if let Some(code) = self.dispatch(
            it.call,
            it.of.of,
            &receiver,
            std::slice::from_ref(&bound),
            "",
        ) {
            return format!("{{ let {name} = {held}; let _ = {}; }}", code.code);
        }
        let Some((place, function)) = self.called(it.call) else {
            return String::new();
        };
        let path = self.item(place.0, &self.names.direct[place.0][&place.1]);
        let is_kept = !it.of.is_nullable;
        let argument = self.passed_to(place.0, function, 0, if is_kept { value } else { &bound });
        if is_kept {
            format!("{path}({receiver}, {argument})?;")
        } else {
            format!("{{ let {name} = {held}; {path}({receiver}, {argument})?; }}")
        }
    }

    /// Calls the method of an instance's class. `error` is thrown if it has none, unless
    /// something else is known of what it has.
    fn dispatched(
        &mut self,
        call: NodeId,
        object: &Expression<'a>,
        is_optional: bool,
        name: &str,
        arguments: &[Argument<'a>],
        error: &str,
    ) -> Option<Ex> {
        self.module.analysis.dispatches.get(&call)?;
        let Type::Instance(of) = self.type_of(object) else {
            return None;
        };
        let mut object = self.object_of(object, is_optional);
        self.keep(&mut object, &argument_expressions(arguments));
        // Temporary values live as long as what is matched.
        let instance = receiver(&object, name);
        let operands = self.passed_operands(arguments);
        self.dispatch(call, of.of, &instance, &operands, error)
    }

    /// Calls the method of the class of `instance`, which is a reference to that, with the values
    /// of the arguments. The rest is as for [`dispatched`](Self::dispatched).
    pub(super) fn dispatch(
        &mut self,
        call: NodeId,
        of: StructId,
        instance: &str,
        arguments: &[Ex],
        error: &str,
    ) -> Option<Ex> {
        let analysis = &self.module.analysis;
        let targets = analysis.dispatches.get(&call)?;
        let error = quote(error);
        let others = analysis.structs.others.get(&call).copied();
        let receiver = self.temporary("receiver");
        let (mut values, mut names) = (receiver.clone(), receiver.clone());
        let mut operands = Vec::new();
        for (index, operand) in arguments.iter().enumerate() {
            let argument = self.temporary(&format!("argument_{index}"));
            let _ = write!(values, ", {}", operand.represented_as(operand.ty));
            let _ = write!(names, ", {argument}");
            operands.push(Ex {
                ty: operand.ty,
                is_spread: operand.is_spread,
                is_slice: operand.is_slice,
                ..Ex::value(argument)
            });
        }
        let is_awaited = self.awaited.contains(&call);
        let results = targets.iter().map(|(_, target)| {
            if target.is_async && !is_awaited {
                Type::Any
            } else {
                target.returns
            }
        });
        let own = analysis.structs.own(call).map(Type::Instance);
        let mixed = || match analysis.structs.mixed.get(&call) {
            Some(ty @ Type::Mixed(_)) => Some(*ty),
            _ => None,
        };
        let ty = match own.or_else(mixed) {
            Some(ty) => ty,
            None => analysis.with_others(call, results.fold(Type::Unknown, Type::join)),
        };
        if targets.is_empty() && others.is_none() {
            return Some(Ex::value(format!(
                "{{ let _ = ({instance}{}); Err::<js::Value, _>(js::type_error({error}))? }}",
                &values[receiver.len()..]
            )));
        }
        // An optional call only evaluates arguments if there is a method.
        let is_lazy = others == Some(Others::Undefined) && !operands.is_empty();
        let mut code = if is_lazy {
            let classes = targets
                .iter()
                .flat_map(|(classes, _)| classes.iter().copied());
            let classes: Vec<_> = classes.collect();
            format!(
                "match ({instance}) {{ {receiver} => if !matches!({receiver}.class, {}) {{ {} }} else {{ match ({values}) {{ ({names}) => match {receiver}.class {{",
                numbers(&classes),
                Ex::undefined().represented_as(ty)
            )
        } else {
            let values = &values[receiver.len()..];
            format!("match ({instance}{values}) {{ ({names}) => match {receiver}.class {{")
        };
        for (classes, target) in targets {
            let function = self.graph.0[target.module]
                .analysis
                .direct
                .get(&target.function)?;
            let mut arguments = vec![receiver.clone()];
            arguments.extend(self.all_passed(target.module, function, &operands));
            let path = &self.names.direct[target.module][&target.function];
            let path = self.item(target.module, path);
            let place = (target.module, target.function);
            let result = self.called_result(call, place, function, &path, &arguments);
            let result = match (ty, result.ty) {
                (Type::Any, Type::Instance(_) | Type::Mixed(_)) => result.handed(),
                _ => result,
            };
            let result = result.represented_as(ty);
            let _ = write!(code, "{} => {result},", numbers(classes));
        }
        // Those without the method, and those that nothing makes instances of.
        let mut classes = self.structure(of).0.classes.iter().enumerate();
        let may_lack_method = classes.any(|(class, it)| {
            it.is_constructed && !targets.iter().any(|(classes, _)| classes.contains(&class))
        });
        match others {
            Some(Others::Field(of, field)) => {
                let field = self
                    .field_access(of, field)
                    .read(&Ex::value(receiver.clone()));
                let _ = write!(code, "_ => {},", field.represented_as(ty));
            }
            Some(Others::Undefined) => {
                let _ = write!(code, "_ => {},", Ex::undefined().represented_as(ty));
            }
            None if may_lack_method => {
                let _ = write!(code, "_ => Err(js::type_error({error}))?,");
            }
            None => code.push_str("_ => unreachable!(),"),
        }
        code.push_str(if is_lazy { "} } } }" } else { "} }" });
        Some(returned(ty, code))
    }

    /// `instanceof` a class that is a struct, or whether an instance of one has a property with a constant name.
    pub(super) fn instance_test(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        let test = self.module.analysis.structs.tests.get(&it.node_id.get())?;
        if it.operator == BinaryOperator::In {
            return self.name_test(it, test);
        }
        let found = self.tested(it, test)?;
        let Some(check) = self.check_early(it.node_id.get()) else {
            return Some(found);
        };
        // What is on the left runs first.
        Some(Ex::boolean(format!(
            "{{ let is_one = {}; {check} is_one }}",
            found.code
        )))
    }

    /// The condition of `if (x instanceof C) { const it = x; … }`, which finds the instance behind
    /// `x` only once. The variable then holds a reference to it.
    pub(super) fn lent_instance(&mut self, it: &IfStatement<'a>) -> Option<String> {
        let Expression::BinaryExpression(test) = &it.test else {
            return None;
        };
        let Statement::BlockStatement(block) = &it.consequent else {
            return None;
        };
        let Some(Statement::VariableDeclaration(first)) = block.body.first() else {
            return None;
        };
        let [declarator] = first.declarations.as_slice() else {
            return None;
        };
        let BindingPattern::BindingIdentifier(id) = &declarator.id else {
            return None;
        };
        let (Expression::Identifier(left), Some(Expression::Identifier(init))) =
            (&test.left, &declarator.init)
        else {
            return None;
        };
        let node = test.node_id.get();
        let structs = &self.module.analysis.structs;
        let Some(InstanceTest::Faced(of, classes)) = structs.tests.get(&node) else {
            return None;
        };
        let symbol = id.symbol_id.get()?;
        let ty = self.variable(symbol)?.ty;
        if self.symbol(left)? != self.symbol(init)?
            || !matches!(ty, Type::Instance(ty) if ty.of == *of && !ty.is_nullable)
            || test.operator != BinaryOperator::Instanceof
            || structs.early.contains_key(&node)
        {
            return None;
        }
        let filter = classes.as_ref().map_or_else(String::new, |it| {
            format!(".filter(|it| matches!(it.class, {}))", numbers(it))
        });
        let name = self.type_name(*of);
        let instance = self.temporary("instance");
        let value = self.expression(&test.left);
        self.lend(&value);
        let reference = Ex {
            ty,
            ..Ex::reference(format!("&*{instance}"))
        };
        self.lent.insert(symbol, reference);
        let value = value.by_ref();
        Some(format!(
            "let Some({instance}) = js::lent_instance::<{name}>({value}){filter}"
        ))
    }

    /// Whether what is on the left of an `instanceof` is an instance.
    fn tested(&mut self, it: &BinaryExpression<'a>, test: &InstanceTest) -> Option<Ex> {
        let left = self.expression(&it.left);
        let is_nullable = match left.ty {
            Type::Instance(ty) => ty.is_nullable,
            ty => matches!(ty, Type::Mixed(_)),
        };
        if let InstanceTest::Faced(of, classes) = test {
            let name = self.type_name(*of);
            let found = format!("js::instance_behind::<{name}>({})", left.by_ref());
            return Some(Ex::boolean(match classes {
                Some(classes) => format!(
                    "{found}.is_some_and(|it| matches!(it.class, {}))",
                    numbers(classes)
                ),
                None => format!("{found}.is_some()"),
            }));
        }
        let left = left.operand();
        Some(Ex::boolean(match (test, is_nullable) {
            (InstanceTest::Never, _) => format!("{{ let _ = {left}; false }}"),
            (InstanceTest::Always, true) => format!("{left}.is_object()"),
            (InstanceTest::Always, false) => format!("{{ let _ = {left}; true }}"),
            (InstanceTest::Classes(classes), true) => format!(
                "{left}.object().is_some_and(|it| matches!(it.class, {}))",
                numbers(classes)
            ),
            (InstanceTest::Classes(classes), false) => {
                format!("matches!({left}.class, {})", numbers(classes))
            }
            (InstanceTest::Boxed(of, classes), _) => {
                let name = self.type_name(*of);
                let found = format!("js::unboxed::<{name}>(&{left})");
                match classes {
                    Some(classes) => format!(
                        "{found}.is_some_and(|it| matches!(it.class, {}))",
                        numbers(classes)
                    ),
                    None => format!("{found}.is_some()"),
                }
            }
            // Only `in` is for that.
            (InstanceTest::Property(_) | InstanceTest::Defined(_) | InstanceTest::Faced(..), _) => {
                return None;
            }
        }))
    }

    /// `it.constructor.name` of an instance, or `new.target.name` in its constructor.
    pub(super) fn class_name(&mut self, it: &StaticMemberExpression<'a>) -> Option<Ex> {
        let names = &self.module.analysis.structs.class_names;
        let names = names.get(&it.node_id.get())?;
        let object = match &it.object {
            Expression::StaticMemberExpression(constructor) => self.expression(&constructor.object),
            _ => self.this(),
        };
        let mut instance = object.operand();
        if matches!(object.ty, Type::Instance(ty) if ty.is_nullable) {
            instance = format!("{instance}.reading(\"constructor\")?");
        }
        let text = |name: &str| format!("js::text!({})", quote(name));
        Some(Ex::string(match &names[..] {
            [(_, name)] => format!("{{ let _ = {instance}; {} }}", text(name)),
            names => {
                let mut arms = String::new();
                for (class, name) in names {
                    let _ = write!(arms, "{class} => {},", text(name));
                }
                format!("match {instance}.class {{ {arms} _ => unreachable!() }}")
            }
        }))
    }

    /// `"name" in instance`.
    fn name_test(&mut self, it: &BinaryExpression<'a>, test: &InstanceTest) -> Option<Ex> {
        let Expression::StringLiteral(name) = &it.left else {
            return None;
        };
        let object = self.expression(&it.right);
        let mut instance = object.operand();
        if matches!(object.ty, Type::Instance(ty) if ty.is_nullable) {
            instance = format!("{instance}.searched({})?", quote(name.value.as_str()?));
        }
        Some(Ex::boolean(match test {
            InstanceTest::Never | InstanceTest::Boxed(..) => {
                format!("{{ let _ = {instance}; false }}")
            }
            InstanceTest::Faced(..) => return None,
            InstanceTest::Always => format!("{{ let _ = {instance}; true }}"),
            InstanceTest::Classes(classes) => {
                format!("matches!({instance}.class, {})", numbers(classes))
            }
            InstanceTest::Property(name) => {
                let Type::Instance(ty) = object.ty else {
                    return None;
                };
                self.has_property(&instance, ty.of, name)
            }
            InstanceTest::Defined(name) => {
                let Type::Instance(ty) = object.ty else {
                    return None;
                };
                let mut fields = self.structure(ty.of).0.fields.iter();
                let index = fields.position(|it| it.name == *name)?;
                let object = Ex {
                    ty: Type::Instance(InstanceType {
                        is_nullable: false,
                        ..ty
                    }),
                    ..Ex::reference(instance)
                };
                let field = self.field_access(ty.of, index).read(&object);
                match field.ty {
                    Type::Number | Type::Boolean | Type::String | Type::Integer => {
                        format!("{{ let _ = {}; true }}", object.code)
                    }
                    Type::Instance(ty) if !ty.is_nullable => {
                        format!("{{ let _ = {}; true }}", object.code)
                    }
                    _ => format!("!{}.is_undefined()", field.operand()),
                }
            }
        }))
    }

    /// Whether an object has a property, which its variant says unless all or none have it.
    fn has_property(&self, instance: &str, of: StructId, name: &str) -> String {
        let (structure, names) = self.structure(of);
        let index = structure.fields.iter().position(|it| it.name == name);
        let variants = structure.variants.iter().zip(&names.variants);
        let having =
            variants.filter(|(it, _)| index.is_some_and(|index| it.given.contains(&index)));
        let having: Vec<_> = having
            .map(|(_, own)| format!("{}::{} {{ .. }}", names.kinds, own.name))
            .collect();
        let has_all = having.len() == structure.variants.len();
        match index {
            Some(_) if has_all => format!("{{ let _ = {instance}; true }}"),
            Some(_) if !having.is_empty() => {
                format!("matches!(&{instance}.{VARIANT}, {})", having.join(" | "))
            }
            _ => format!("{{ let _ = {instance}; false }}"),
        }
    }

    /// Whether `ToBoolean` of an expression is lowered in parts, one for each operand of `&&` and
    /// `||` in it. It has to be if some are instances.
    pub(super) fn is_split_condition(&self, expression: &Expression<'a>) -> bool {
        match expression {
            Expression::ParenthesizedExpression(it) => self.is_split_condition(&it.expression),
            Expression::LogicalExpression(it) if it.operator != LogicalOperator::Coalesce => {
                // Which of them the value is makes no difference for a condition.
                self.type_of(expression) == Type::Any
                    || [&it.left, &it.right].into_iter().any(|operand| {
                        self.type_of(operand).structure().is_some()
                            || self.is_split_condition(operand)
                    })
            }
            _ => false,
        }
    }

    /// `ToBoolean` of an expression's value.
    pub(super) fn condition(&mut self, expression: &Expression<'a>) -> String {
        if !self.is_split_condition(expression) {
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
        if let Type::Mixed(of) = self.type_of(&it.left) {
            return Some(self.logical_mixed(it, of, whole));
        }
        if let Type::Mixed(of) = whole {
            return Some(self.logical_mixed(it, of, whole));
        }
        let left_ty = match (self.type_of(&it.left), self.type_of(&it.right)) {
            (Type::Instance(left), _) => left,
            // The other one is always `undefined` or `null`, or this would have an object.
            (_, Type::Instance(_))
                if matches!(whole, Type::Instance(_)) && it.operator != LogicalOperator::And =>
            {
                let left = self.expression(&it.left);
                let right = self.expression(&it.right).represented_as(whole);
                return Some(Ex {
                    ty: whole,
                    ..Ex::value(format!("{{ let _ = {}; {right} }}", left.code))
                });
            }
            _ => return None,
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

    /// `&&`, `||` and `??` where the left operand or the result can be an instance of `of` or a
    /// primitive value.
    fn logical_mixed(&mut self, it: &LogicalExpression<'a>, of: StructId, whole: Type) -> Ex {
        let left = self.expression(&it.left);
        let left = left.represented_as(Type::Mixed(of));
        let right = self.expression(&it.right);
        // Without instances only a falsy left operand is part of it.
        let ty = match whole {
            Type::Mixed(_) | Type::Instance(_) | Type::Number | Type::Boolean | Type::String => {
                whole
            }
            _ => Type::Any,
        };
        let right = right.represented_as(ty);
        let name = self.temporary("left");
        let own = match ty {
            Type::Number => format!("{name}.known_number()"),
            Type::Boolean => format!("{name}.known_boolean()"),
            Type::String => format!("{name}.known_text().clone()"),
            Type::Mixed(_) => name.clone(),
            Type::Instance(ty) if ty.is_nullable => format!("{name}.nullable().clone()"),
            Type::Instance(_) => format!("{name}.known_ref().clone()"),
            _ => format!("{name}.value()"),
        };
        let name = &name;
        let (test, yes, no) = match it.operator {
            LogicalOperator::And => ("is_true", right, own),
            LogicalOperator::Or => ("is_true", own, right),
            LogicalOperator::Coalesce => ("is_nullish", right, own),
        };
        let mixed = self.representation(Type::Mixed(of));
        returned(
            ty,
            format!(
                "{{ let {name}: {mixed} = {left}; if {name}.{test}() {{ {yes} }} else {{ {no} }} }}"
            ),
        )
    }

    /// `===` and the like where an operand can be an instance of `of` or a primitive value.
    fn compare_mixed(&mut self, it: &BinaryExpression<'a>, of: StructId) -> Option<Ex> {
        let is_strict = match it.operator {
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => true,
            BinaryOperator::Equality | BinaryOperator::Inequality => false,
            _ => return None,
        };
        let not = match it.operator {
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => "!",
            _ => "",
        };
        let operands = self.operands(&[&it.left, &it.right]);
        for (value, other) in [(0, 1), (1, 0)] {
            let (value, other) = (&operands[value], &operands[other]);
            let test = match (&*other.code, is_strict) {
                ("js::Value::Undefined", true) => "is_undefined",
                ("js::Value::Null", true) => "is_null",
                ("js::Value::Undefined" | "js::Value::Null", false) => "is_nullish",
                _ => continue,
            };
            if matches!(value.ty, Type::Mixed(_)) {
                return Some(Ex::boolean(format!("{not}{}.{test}()", value.operand())));
            }
        }
        for (first, other) in [(0, 1), (1, 0)] {
            let (value, other) = (&operands[first], &operands[other]);
            let is_in_order = first == 0 || other.is_pure;
            if !is_strict || !matches!(value.ty, Type::Mixed(_)) || !is_in_order {
                continue;
            }
            let test = match other.ty {
                Type::Number => format!("is_same_number({})", other.code),
                Type::Boolean => format!("is_same_boolean({})", other.code),
                Type::String => format!("is_same_text({})", other.string_ref()),
                _ => continue,
            };
            return Some(Ex::boolean(format!("{not}{}.{test}", value.operand())));
        }
        let ty = Type::Mixed(of);
        let reference = |operand: &Ex| {
            if operand.ty == ty {
                operand.by_ref()
            } else {
                format!("&{}", operand.represented_as(ty))
            }
        };
        let (left, right) = (reference(&operands[0]), reference(&operands[1]));
        let mixed = self.representation(ty);
        Some(Ex::boolean(if is_strict {
            let operator = if not.is_empty() { "==" } else { "!=" };
            format!("(({left}) as &{mixed} {operator} ({right}))")
        } else {
            // One is `null` or `undefined`.
            format!("{not}({left}).is_equally_nullish({right})")
        }))
    }

    /// `===` and the like between instances, or of one with `null` or `undefined`.
    pub(super) fn compare_instances(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        let types = [self.type_of(&it.left), self.type_of(&it.right)];
        let mixed = types.iter().find_map(|ty| match ty {
            Type::Mixed(of) => Some(*of),
            _ => None,
        });
        if let Some(of) = mixed {
            return self.compare_mixed(it, of);
        }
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

/// Whether this only reads variables and calculates.
fn is_plain(it: &Expression<'_>) -> bool {
    match it.without_parentheses() {
        Expression::Identifier(_) | Expression::NumericLiteral(_) => true,
        Expression::BinaryExpression(it) => {
            it.operator.is_arithmetic() && is_plain(&it.left) && is_plain(&it.right)
        }
        _ => false,
    }
}

/// The visibility of a struct and its fields.
pub(super) fn public(structure: &Struct) -> &'static str {
    if structure.is_shared { "pub " } else { "" }
}

/// The object of a method call on a list, as code that can be the receiver in Rust.
pub(super) fn method_receiver(object: &Ex, name: &str) -> String {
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
    /// As an owned `js::Mixed`.
    pub(super) fn as_mixed(&self) -> String {
        match (self.ty, &*self.code) {
            (Type::Mixed(_), _) => self.owned(),
            (_, "js::Value::Undefined") => "js::Mixed::Undefined".to_owned(),
            (_, "js::Value::Null") => "js::Mixed::Null".to_owned(),
            (Type::Instance(ty), _) if !ty.is_nullable => {
                format!("js::Mixed::Object({})", self.owned())
            }
            (Type::Number | Type::Boolean, _) => format!("js::Mixed::from({})", self.code),
            (Type::String, _) => format!("js::Mixed::Text({})", self.string_owned()),
            _ => format!("js::Mixed::from({})", self.owned()),
        }
    }

    /// A reference to the instance in a union that the program declares to be one.
    pub(super) fn declared_part(&self, ty: InstanceType) -> String {
        let method = if ty.is_nullable {
            "declared_nullable"
        } else {
            "declared"
        };
        format!("{}.{method}()?", self.operand())
    }

    /// The value of a variable, in which the program found one of type `ty`.
    pub(super) fn found(self, ty: Type) -> Self {
        let place = self.operand();
        match (self.ty, ty) {
            (own, ty) if own == ty => self,
            (Type::Instance(_) | Type::Mixed(_), Type::Instance(to)) if !to.is_nullable => Self {
                ty,
                borrows: self.lender(),
                ..Self::reference(format!("{place}.known_ref()"))
            },
            (Type::Mixed(_), Type::Instance(_)) => Self {
                ty,
                ..Self::reference(format!("{place}.nullable()"))
            },
            (Type::Mixed(_), Type::String) => Self {
                ty,
                ..Self::reference(format!("{place}.known_text()"))
            },
            (Type::Mixed(_), Type::Number) => {
                Self::number(format!("{place}.known_number()")).simple()
            }
            (Type::Mixed(_), Type::Boolean) => {
                Self::boolean(format!("{place}.known_boolean()")).simple()
            }
            (Type::Mixed(_), Type::Any) => Self::value(format!("{place}.value()")),
            // Only `null` and `undefined` are left, or nothing where this never runs.
            (Type::Instance(of), Type::Any | Type::String | Type::Number | Type::Boolean) => {
                let mixed = Self::value(self.as_mixed());
                let mixed = Self {
                    ty: Type::Mixed(of.of),
                    ..mixed
                };
                let found = mixed.found(ty);
                match ty {
                    Type::String => Self::string(found.string_owned()),
                    _ => found,
                }
            }
            _ => self,
        }
    }

    /// An owned value of a type without a form of its own here.
    pub(super) fn of(ty: Type, code: String) -> Self {
        Self {
            ty: if matches!(ty, Type::Mixed(_) | Type::BuiltIn(_)) {
                ty
            } else {
                Type::Any
            },
            ..Self::value(code)
        }
    }

    /// An owned instance.
    pub(super) fn instance(code: impl Into<String>, ty: InstanceType) -> Self {
        Self {
            ty: Type::Instance(ty),
            ..Self::value(code)
        }
    }

    /// As an owned instance of type `ty`.
    pub(super) fn as_instance(&self, ty: InstanceType) -> String {
        let nullable = ty.of.nullable();
        match self.ty {
            Type::Instance(own) if own.is_nullable == ty.is_nullable => self.owned(),
            Type::Instance(own) if ty.is_nullable => {
                debug_assert!(!own.is_nullable);
                format!("{nullable}::of({})", self.owned())
            }
            Type::Instance(_) => format!("{}.known()", self.owned()),
            Type::Mixed(_) => format!("{}.clone()", self.declared_part(ty)),
            // Only for a part that never runs, like the argument for a parameter that every call
            // leaves to its default value, or a function that nothing calls.
            Type::Any if !ty.is_nullable => {
                format!("{nullable}::declared({})?.known()", self.by_ref())
            }
            _ if !ty.is_nullable => {
                format!("{nullable}::from_nullish({}).known()", self.by_ref())
            }
            _ => match &*self.code {
                "js::Value::Undefined" => format!("{nullable}::UNDEFINED"),
                "js::Value::Null" => format!("{nullable}::NULL"),
                _ if self.ty == Type::Any => {
                    format!("{nullable}::declared({})?", self.by_ref())
                }
                _ => format!("{nullable}::from_nullish({})", self.by_ref()),
            },
        }
    }
}

/// A pattern for the numbers of classes.
pub(super) fn numbers(classes: &[usize]) -> String {
    let classes: Vec<String> = classes.iter().map(usize::to_string).collect();
    classes.join(" | ")
}

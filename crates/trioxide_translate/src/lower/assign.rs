//! Assignment, declaration and destructuring (ECMA-262 §13.15, §14.3).

use std::fmt::Write as _;

use oxc_ast::{
    AstKind,
    ast::{
        ArrayAssignmentTargetElement, ArrayPatternElement, AssignmentExpression, AssignmentTarget,
        AssignmentTargetMaybeDefault, AssignmentTargetProperty, BindingPattern,
        ComputedMemberExpression, Expression, IdentifierReference, PropertyKey as AstPropertyKey,
        SimpleAssignmentTarget, UpdateExpression,
    },
};
use oxc_semantic::SymbolFlags;
use oxc_span::GetSpan as _;
use oxc_syntax::{
    node::NodeId,
    operator::{AssignmentOperator, LogicalOperator, UpdateOperator},
    symbol::SymbolId,
};

use super::{
    Destructured, Ex, Integer, Kind, Lender, Lowerer, Unit,
    array_views::Items,
    quote,
    structs::{self, Accessor, ElementAccess, FieldAccess},
    writers::{codes, is_written, written},
};
use crate::{
    analysis::{Capture, Elements, Storage, Type, Variable},
    bigints::Width,
    statics::{is_member, shown},
    structs::{InstanceType, element_name},
    with_statements::ScopedName,
};

/// A Reference Record: what an assignment assigns, with its parts evaluated.
pub(super) enum Place {
    Variable(SymbolId),
    /// The name of a class inside of it, which can't be assigned.
    Class(SymbolId),
    Global(String),
    /// `object.key`, both as references.
    Property(String, String),
    /// `object[property]`, with the object as a reference, and the elements of a typed array.
    Element(String, Ex, Option<Items>),
    /// The base object, key and `this`.
    Super(String, String, String),
    /// The same with a value that becomes the key once the assigned value is there.
    SuperElement(String, String, String),
    Private(String, String),
    /// A field of an instance, by a reference to that.
    Field(String, FieldAccess),
    /// A property of an instance that has a setter, by a reference to that.
    Accessor(String, Accessor),
    /// An element of a list, by a reference to that.
    ListElement(String, ElementAccess),
    /// The `length` of a list, by a reference to that, and whether it can be nullish instead.
    Length(String, bool),
    /// A name that an object of a `with` may have: the variable with that object, the name, and
    /// what it is otherwise.
    Scoped(String, String, Box<Place>),
    Unsupported,
}

/// `value` as a value, after making sure that it has the type of its variable.
fn held_as(ty: Type, value: &Ex) -> String {
    if ty == Type::Any {
        return value.owned();
    }
    let value = Ex {
        ty,
        ..Ex::value(value.represented_as(ty))
    };
    value.owned()
}

/// Has a shared binding hold `value`.
fn initialize(name: &str, ty: Type, value: &Ex) -> String {
    if ty == Type::Number {
        return format!("{name}.set_number({});", value.represented_as(ty));
    }
    format!("{name}.initialize({});", held_as(ty, value))
}

/// Assigns or initialises a static that holds a `js::Mixed`.
fn write_mixed(name: &str, value: &Ex) -> String {
    let value = value.as_mixed();
    format!("{{ let value = {value}; {name}.with(|it| it.set(value)); }}")
}

impl<'a> Lowerer<'_, 'a> {
    /// Assigns a variable: `PutValue` of an environment reference.
    pub(super) fn write(&mut self, symbol: SymbolId, value: &Ex) -> String {
        let scoping = &self.module.scoping;
        let flags = scoping.symbol_flags(symbol);
        let is_own_name = flags.is_function()
            && matches!(
                self.module.nodes.kind(scoping.symbol_declaration(symbol)),
                AstKind::Function(function) if function.is_expression()
            );
        if is_own_name && self.is_sloppy() {
            return format!("let _ = {};", value.owned());
        }
        if flags.intersects(SymbolFlags::ConstVariable | SymbolFlags::Import) || is_own_name {
            return format!(
                "let _ = {}; js::assign_to_constant::<()>()?;",
                value.owned()
            );
        }
        let Some(variable) = self.variable(symbol) else {
            return String::new();
        };
        let name = self.name(Capture::Symbol(symbol));
        match variable.storage {
            Storage::Local
                if matches!(variable.ty, Type::String | Type::OptionalString)
                    && let Some(added) = value.added_to_variable(&name) =>
            {
                let code = written(added);
                // A closure can't wait.
                if is_written(added) && !code.contains(".await") {
                    return format!(
                        "js::append_written(&mut {name}, |joined_text| {{ {code} Ok(()) }})?;"
                    );
                }
                format!("js::append(&mut {name}, &[{}])?;", codes(added))
            }
            Storage::Local
                if matches!(variable.ty, Type::String | Type::OptionalString)
                    && let Some((before, after)) = value.added_around_variable(&name) =>
            {
                format!("js::surround(&mut {name}, &[{before}], &[{after}])?;")
            }
            Storage::Constant | Storage::Local | Storage::Fixed => {
                format!("{name} = {};", value.represented_as(variable.stored()))
            }
            Storage::Cell | Storage::StaticCell => {
                format!("{name}.set({});", value.represented_as(variable.stored()))
            }
            Storage::Shared | Storage::Static if let Type::Instance(ty) = variable.ty => {
                self.write_instance(&name, variable.storage, ty, value)
            }
            Storage::Static if let Type::Mixed(_) = variable.ty => write_mixed(&name, value),
            Storage::Shared if let Type::Mixed(of) = variable.ty => {
                let hold = self.holding(of, "hold_mixed");
                format!("{name}.{hold}({});", value.as_mixed())
            }
            _ if variable.is_checked && !is_member(self.module.scoping.symbol_name(symbol)) => {
                let js_name = quote(self.js_name(symbol));
                format!("{name}.set({js_name}, {})?;", value.owned())
            }
            _ => initialize(&name, variable.ty, value),
        }
    }

    /// Declares a variable with its first value: `InitializeReferencedBinding`.
    pub(super) fn declare(&mut self, symbol: SymbolId, value: &Ex, out: &mut String) {
        let Some(variable) = self.variable(symbol) else {
            return;
        };
        let value = &self.as_function(value, variable.ty);
        self.kept.symbols.push(symbol);
        let found;
        let value = if self.is_lasting(value) {
            found = value.clone().found(variable.ty);
            &found
        } else {
            value
        };
        let scoping = &self.module.scoping;
        let name = self.name(Capture::Symbol(symbol));
        let _ = match variable.storage {
            Storage::Constant => Ok(()),
            Storage::Local if variable.starts_blank() && value.code == "js::Value::Undefined" => {
                let blank = super::blank(variable.stored());
                let ty = self.representation(variable.stored());
                writeln!(out, "let mut {name}: {ty} = {blank};")
            }
            Storage::Local if self.is_hoisted(symbol) => {
                writeln!(out, "{name} = {};", value.represented_as(variable.stored()))
            }
            Storage::Local if let Some(unit) = self.held_as_unit(symbol, variable, value) => {
                self.units.insert(symbol, unit.or_empty);
                writeln!(out, "let {name} = {};", unit.code)
            }
            Storage::Local
                if self.is_looked_at(symbol, variable)
                    && value.ty == Type::String
                    && let Some(code) = self.stacked(&name, value) =>
            {
                self.borrowed.insert(symbol);
                writeln!(out, "{code}")
            }
            Storage::Local if self.can_borrow(symbol, variable, value) => {
                self.borrowed.insert(symbol);
                self.lend(value);
                writeln!(out, "let {name} = {};", value.code)
            }
            Storage::Local | Storage::Fixed => {
                let mutable = if scoping.symbol_is_mutated(symbol) {
                    "mut "
                } else {
                    ""
                };
                let value = value.represented_as(variable.stored());
                // Rust can't tell of what a `null` is.
                let is_nullish = ["js::Nullable::", "js::NullableSmall::"]
                    .iter()
                    .filter_map(|it| value.strip_prefix(it))
                    .any(|it| !it.starts_with("of"));
                let is_mixed = matches!(variable.ty, Type::Mixed(_));
                let ty = if is_nullish || is_mixed {
                    format!(": {}", self.representation(variable.ty))
                } else {
                    String::new()
                };
                let on_stack = if variable.storage == Storage::Local {
                    self.on_stack(symbol, variable.ty, &value)
                } else {
                    None
                };
                let value = on_stack.unwrap_or(value);
                writeln!(out, "let {mutable}{name}{ty} = {value};")
            }
            Storage::Cell => {
                let value = value.represented_as(variable.stored());
                writeln!(out, "let {name} = ::std::cell::Cell::new({value});")
            }
            Storage::Shared
                if let Type::Instance(ty) = variable.ty
                    && !variable.is_early
                    && !self.is_hoisted(symbol) =>
            {
                let value = value.represented_as(structs::stored(Type::Instance(ty)));
                let holding = self.holding(ty.of, "holding");
                writeln!(out, "let {name} = js::Binding::{holding}({value});")
            }
            Storage::Shared if let Type::Mixed(of) = variable.ty => {
                let is_declared = variable.is_early || self.is_hoisted(symbol);
                if is_declared {
                    let hold = self.holding(of, "hold_mixed");
                    writeln!(out, "{name}.{hold}({});", value.as_mixed())
                } else {
                    let holding = self.holding(of, "holding_mixed");
                    writeln!(
                        out,
                        "let {name} = js::Binding::{holding}({});",
                        value.as_mixed()
                    )
                }
            }
            Storage::Shared
                if !variable.is_early && !self.is_hoisted(symbol) && !self.is_slot(symbol) =>
            {
                writeln!(
                    out,
                    "let {name} = js::Binding::new({});",
                    held_as(variable.ty, value)
                )
            }
            Storage::Shared | Storage::Static if let Type::Instance(ty) = variable.ty => {
                let write = self.write_instance(&name, variable.storage, ty, value);
                writeln!(out, "{write}")
            }
            Storage::Static if let Type::Mixed(_) = variable.ty => {
                writeln!(out, "{}", write_mixed(&name, value))
            }
            Storage::StaticCell => {
                let value = value.represented_as(variable.stored());
                writeln!(out, "{name}.set({value});")
            }
            Storage::Shared | Storage::Static => {
                writeln!(out, "{}", initialize(&name, variable.ty, value))
            }
        };
    }

    /// The code unit that `value` is, if a variable can hold that instead.
    fn held_as_unit(&self, symbol: SymbolId, variable: Variable, value: &Ex) -> Option<Unit> {
        let unit = value.unit.as_ref()?;
        let is_text = matches!(
            (variable.ty, unit.or_empty),
            (Type::String | Type::OptionalString, true) | (Type::OptionalString, false)
        );
        (is_text && self.is_private(symbol)).then(|| unit.clone())
    }

    /// Whether nothing assigns a variable, and no other Rust function uses it.
    pub(super) fn is_private(&self, symbol: SymbolId) -> bool {
        let what = Capture::Symbol(symbol);
        let mut frames = self.module.analysis.frames.iter();
        !self.module.scoping.symbol_is_mutated(symbol)
            && !frames.any(|frame| frame.captures.contains(&what))
    }

    /// Whether a variable can hold a reference to `value` instead of a copy.
    fn can_borrow(&self, symbol: SymbolId, variable: Variable, value: &Ex) -> bool {
        value.ty == variable.ty
            && !variable.is_tag
            && self.is_lasting(value)
            && self.is_private(symbol)
    }

    /// Whether this is a reference that is valid as long as what is in scope now. That is one to a
    /// field that nothing changes while that is, of the instance in a variable that nothing changes
    /// either.
    pub(super) fn is_lasting(&self, value: &Ex) -> bool {
        value.kind == Kind::Reference
            && value.boxed.is_none()
            && value.borrows.is_some_and(|from| match from {
                Lender::Variable(symbol) => !self.module.scoping.symbol_is_mutated(symbol),
                Lender::Scope => true,
            })
    }

    /// Whether a variable is a `var`, which functions declare when they start.
    pub(super) fn is_hoisted(&self, symbol: SymbolId) -> bool {
        let scoping = &self.module.scoping;
        let flags = scoping.symbol_flags(symbol);
        flags.intersects(SymbolFlags::FunctionScopedVariable)
            && !flags.intersects(SymbolFlags::CatchVariable)
            && !matches!(
                self.module.nodes.kind(scoping.symbol_declaration(symbol)),
                AstKind::FormalParameter(_) | AstKind::FormalParameterRest(_)
            )
    }

    pub(super) fn named_place(&self, id: &IdentifierReference<'a>) -> Place {
        let Some(symbol) = self.symbol(id) else {
            return Place::Global(id.name.to_string());
        };
        let scoping = &self.module.scoping;
        let class = scoping.symbol_declaration(symbol);
        if scoping.symbol_flags(symbol).intersects(SymbolFlags::Class)
            && self
                .module
                .nodes
                .ancestor_ids(id.node_id.get())
                .any(|it| it == class)
        {
            return Place::Class(symbol);
        }
        Place::Variable(symbol)
    }

    /// A field of an instance, whose code is `code`.
    fn field_place(&self, object: &Expression<'a>, code: &str, field: FieldAccess) -> Place {
        let field = FieldAccess {
            is_starting: self.is_starting(object),
            ..field
        };
        Place::Field(format!("({code})"), field)
    }

    /// Evaluates the parts of a target once. `later` is evaluated before the assignment.
    pub(super) fn place(
        &mut self,
        assignment: NodeId,
        target: &SimpleAssignmentTarget<'a>,
        later: &[&Expression<'a>],
        is_read: bool,
        out: &mut String,
    ) -> Place {
        match target {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => self.named_place(id),
            SimpleAssignmentTarget::StaticMemberExpression(it) => {
                if let Some(name) = ScopedName::of(it) {
                    return self.scoped_place(&name, out);
                }
                if matches!(it.object, Expression::Super(_)) {
                    let key = format!("&js::key!({})", quote(&it.property.name));
                    out.push_str(&self.check_this());
                    let base = self.super_base();
                    let name = self.temporary("base");
                    let _ = write!(out, "let {name} = {base};");
                    return Place::Super(format!("&{name}"), key, self.this().by_ref());
                }
                let object = self.part("object", &it.object, later, out);
                if let Some(field) = self.instance_field(&it.object, &it.property.name) {
                    return self.field_place(&it.object, &object, field);
                }
                let (member, name) = (it.node_id.get(), &it.property.name);
                if let Some(accessor) = self.accessor(assignment, member, &it.object, name) {
                    return Place::Accessor(format!("({object})"), accessor);
                }
                if let Some(access) = self.named_access(it) {
                    return Place::ListElement(format!("({object})"), access);
                }
                if it.property.name == "length" && self.module.analysis.list(&it.object).is_some() {
                    let ty = self.type_of(&it.object);
                    let is_nullable = matches!(ty, Type::Instance(of) if of.is_nullable);
                    return Place::Length(format!("({object})"), is_nullable);
                }
                Place::Property(object, super::site(&it.property.name))
            }
            SimpleAssignmentTarget::ComputedMemberExpression(it) => {
                if matches!(it.object, Expression::Super(_)) {
                    out.push_str(&self.check_this());
                    let property = self.expression(&it.expression).owned();
                    let key = self.temporary("key");
                    let base = self.temporary("base");
                    let _ = write!(
                        out,
                        "let {key} = {property}; let {base} = {};",
                        self.super_base()
                    );
                    let place = if is_read {
                        let _ = write!(out, "let {key} = js::to_property_key(&{key})?;");
                        Place::Super
                    } else {
                        Place::SuperElement
                    };
                    let this = self.this().by_ref();
                    return place(format!("&{base}"), format!("&{key}"), this);
                }
                let mut all = vec![&it.expression];
                all.extend(later);
                let object = self.part("object", &it.object, &all, out);
                if let Some(name) = element_name(it)
                    && let Some(field) = self.instance_field(&it.object, name)
                {
                    return self.field_place(&it.object, &object, field);
                }
                if let Some((list, element)) = self.module.analysis.record(&it.object) {
                    let index = self.record_place(list, &it.expression, later, out);
                    let access = ElementAccess {
                        list,
                        element,
                        index,
                        is_record: true,
                        view: None,
                    };
                    return Place::ListElement(format!("({object})"), access);
                }
                if let Some((list, element)) = self.module.analysis.list(&it.object) {
                    let (number, is_whole) = self.list_index(&it.expression);
                    let index = self.temporary("index");
                    let _ = write!(out, "let {index} = {number};");
                    let access = ElementAccess {
                        list,
                        element,
                        index,
                        is_record: false,
                        view: self.element_view(&it.object, &it.expression, is_whole),
                    };
                    return Place::ListElement(format!("({object})"), access);
                }
                if self.is_index(it) {
                    let mut index = self.expression(&it.expression);
                    self.keep(&mut index, later);
                    if !index.is_pure {
                        let name = self.temporary("index");
                        let _ = write!(out, "let {name} = {};", index.any_index());
                        index = if matches!(index.integer, Some(Integer::Optional(_))) {
                            Ex::optional_integer(name).pure()
                        } else if index.ty != Type::Number {
                            Ex::optional(Type::OptionalNumber, name).pure()
                        } else if index.is_counted() {
                            Ex::wide(name).pure()
                        } else {
                            Ex::number(name).simple().pure()
                        };
                    }
                    return Place::Element(object, index, self.items(&it.object));
                }
                let mut property = self.part("property", &it.expression, later, out);
                if is_read {
                    let name = self.temporary("property");
                    let _ = write!(
                        out,
                        "let {name} = js::element_key({object}, ({property}).clone())?;"
                    );
                    property = format!("&{name}");
                }
                Place::Element(object, Ex::reference(property), None)
            }
            SimpleAssignmentTarget::PrivateFieldExpression(it) => {
                let object = self.part("object", &it.object, later, out);
                if let Some(field) =
                    self.instance_field(&it.object, &self.module.analysis.private_field(&it.field))
                {
                    return self.field_place(&it.object, &object, field);
                }
                let (member, name) = (it.node_id.get(), &it.field.name);
                if let Some(accessor) = self.accessor(assignment, member, &it.object, name) {
                    return Place::Accessor(format!("({object})"), accessor);
                }
                let name = self.private_name(it.field.node_id.get());
                Place::Private(object, name)
            }
            other => {
                self.unsupported(other.span(), "this can't be assigned in Rust");
                Place::Unsupported
            }
        }
    }

    /// Evaluates a part of a target, as a reference that can be used more than once.
    fn part(
        &mut self,
        name: &str,
        expression: &Expression<'a>,
        later: &[&Expression<'a>],
        out: &mut String,
    ) -> String {
        if self.is_viewed(expression) {
            return String::new();
        }
        let mut value = self.expression(expression);
        if self.items(expression).is_some_and(|it| it.view.is_some()) {
            return value.by_ref();
        }
        if self.is_kept_array(expression) && later.iter().all(|it| self.keeps_arrays(it)) {
            return value.by_ref();
        }
        self.keep(&mut value, later);
        // Element accesses only look at an array where it is, if it stays there.
        let stays = matches!(expression, Expression::Identifier(id)
            if self.symbol(id).is_some_and(|it| !self.module.scoping.symbol_is_mutated(it)));
        let stays = stays
            || matches!(expression, Expression::StaticMemberExpression(_))
                && self.is_quiet(expression)
                && later.iter().all(|it| self.is_quiet(it));
        if stays && self.elements(expression).is_some()
            || matches!(value.ty, Type::Any | Type::Instance(_) | Type::Mixed(_))
                && value.kind != Kind::Owned
            || value.ty.is_copied() && value.is_pure
        {
            return value.by_ref();
        }
        let name = self.temporary(name);
        let _ = write!(out, "let {name} = {};", value.owned());
        format!("&{name}")
    }

    /// Whether an expression reads a typed array from a field, where it can be looked at.
    fn is_kept_array(&self, it: &Expression<'a>) -> bool {
        matches!(
            it,
            Expression::StaticMemberExpression(_) | Expression::PrivateFieldExpression(_)
        ) && self.elements(it).is_some()
            && self.keeps_arrays(it)
    }

    /// Whether evaluating an expression can't change a field that holds a typed array, as it only
    /// reads and calculates.
    fn keeps_arrays(&self, whole: &Expression<'a>) -> bool {
        let is_number = |it: &Expression<'a>| self.type_of(it).defined() == Type::Number;
        match whole.without_parentheses() {
            Expression::Identifier(_)
            | Expression::NumericLiteral(_)
            | Expression::ThisExpression(_) => true,
            Expression::BinaryExpression(it) => [&it.left, &it.right]
                .into_iter()
                .all(|it| is_number(it) && self.keeps_arrays(it)),
            Expression::UnaryExpression(it) => {
                is_number(&it.argument) && self.keeps_arrays(&it.argument)
            }
            Expression::ComputedMemberExpression(it) => {
                self.elements(&it.object).is_some()
                    && is_number(&it.expression)
                    && self.keeps_arrays(&it.object)
                    && self.keeps_arrays(&it.expression)
            }
            Expression::StaticMemberExpression(it) => {
                let analysis = &self.module.analysis;
                analysis
                    .struct_field(&it.object, &it.property.name)
                    .is_some()
                    && self.keeps_arrays(&it.object)
            }
            Expression::PrivateFieldExpression(it) => {
                let analysis = &self.module.analysis;
                let name = analysis.private_field(&it.field);
                analysis.struct_field(&it.object, &name).is_some() && self.keeps_arrays(&it.object)
            }
            _ => false,
        }
    }

    /// `GetValue` of a target that holds a value of type `ty`.
    fn get(&mut self, place: &Place, ty: Type) -> Ex {
        let value = match place {
            Place::Variable(symbol) | Place::Class(symbol) => self.read(*symbol),
            Place::Global(name) => self.get_global(name),
            Place::Property(object, site) => Ex::property(&Ex::reference(object.clone()), site, ty),
            Place::Element(object, property, items) => Ex::element(
                &Ex::reference(object.clone()),
                property,
                items.as_ref(),
                ty,
                false,
            ),
            Place::Super(base, key, this) => {
                Ex::value(format!("js::get_super({base}, {key}, {this})?"))
            }
            Place::Private(object, name) => {
                Ex::value(format!("js::private_get({object}, {name})?"))
            }
            Place::Field(object, field) => field.get(object),
            Place::Accessor(object, accessor) => self.get_accessor(accessor, object),
            Place::ListElement(object, element) => element.get(object),
            Place::Scoped(found, key, variable) => {
                let variable = self.get(variable, Type::Any);
                self.get_scoped(found, key, &variable)
            }
            // Only assigned.
            Place::SuperElement(..) | Place::Length(..) | Place::Unsupported => Ex::undefined(),
        };
        value.known(ty)
    }

    /// `PutValue`, as a statement.
    pub(super) fn put(&mut self, place: &Place, value: &Ex) -> String {
        if let Some(code) = self.grow(place, value) {
            return code;
        }
        if let Place::Field(object, field) = place {
            return field.set(object, value);
        }
        if let Place::ListElement(object, element) = place {
            return element.set(object, value);
        }
        if let Place::Accessor(object, accessor) = place {
            return self.set_accessor(accessor, object, value);
        }
        if let Place::Length(object, is_nullable) = place {
            let length = value.represented_as(Type::Number);
            if *is_nullable {
                // The value is evaluated before the list is checked.
                return format!(
                    "{{ let length = {length}; {object}.assigning(\"length\")?.set_length(length)?; }}"
                );
            }
            return format!("{object}.set_length({length})?;");
        }
        if let Place::Scoped(found, key, variable) = place {
            return self.put_scoped(found, key, variable, value);
        }
        let owned = value.owned();
        let js = if self.is_sloppy() { "js::sloppy" } else { "js" };
        match place {
            Place::Variable(symbol) => self.write(*symbol, value),
            Place::Class(_) => format!("let _ = {owned}; js::assign_to_constant::<()>()?;"),
            Place::Global(name) if self.is_sloppy() => {
                format!(
                    "js::sloppy::put_global(&js::key!({}), {owned})?;",
                    quote(name)
                )
            }
            Place::Global(name) => {
                let key = format!("&js::key!({})", quote(name));
                format!("js::put_global({key}, js::has_global({key})?, {owned})?;")
            }
            Place::Property(object, site) if value.ty == Type::Number && value.boxed.is_none() => {
                format!("{js}::put_number_at({object}, {site}, {})?;", value.code)
            }
            Place::Property(object, key) => {
                format!("{js}::put_value_at({object}, {key}, {owned})?;")
            }
            Place::Element(object, index, Some(items))
                if let Some(element) = items.elements.representation()
                    && let Some(value) = item_value(items.elements, value) =>
            {
                let index = index.any_index();
                let holder = super::holder_of(object);
                match &items.view {
                    Some(view) => format!("{view}.put({holder}, {index}, {value})?;"),
                    None => {
                        format!("js::put_typed_element::<{element}>({holder}, {index}, {value})?;")
                    }
                }
            }
            Place::Element(object, index, _)
                if index.ty.defined() == Type::Number
                    && value.ty == Type::Number
                    && value.boxed.is_none() =>
            {
                let (index, value) = (&index.to_number(), &value.code);
                format!("{js}::put_number_element({object}, {index}, {value})?;")
            }
            Place::Element(object, property, _) => {
                let property = property.as_operand();
                format!("{js}::put_element({object}, {property}, {owned})?;")
            }
            Place::Super(base, key, this) => {
                format!("{js}::put_super({base}, {key}, {owned}, {this})?;")
            }
            Place::SuperElement(base, property, this) => format!(
                "{{ let value = {owned}; {js}::put_super({base}, &js::to_property_key({property})?, value, {this})?; }}"
            ),
            Place::Private(object, name) => format!("js::private_set({object}, {name}, {owned})?;"),
            Place::Field(..)
            | Place::Accessor(..)
            | Place::ListElement(..)
            | Place::Length(..)
            | Place::Scoped(..)
            | Place::Unsupported => String::new(),
        }
    }

    pub(super) fn assignment_statement(&mut self, it: &AssignmentExpression<'a>, out: &mut String) {
        let Some(target) = it.left.as_simple_assignment_target() else {
            let value = self.expression(&it.right);
            out.push_str("{ ");
            self.destructured = Destructured::Named(self.describe(&it.right));
            self.assign_target(&it.left, &value, out);
            out.push_str("}\n");
            return;
        };
        if self.is_called(&it.right) {
            self.typed_function(&it.right, "");
            return;
        }
        if it.operator.is_logical() {
            let _ = writeln!(out, "{}", self.logical_assignment(it, target, false).code);
            return;
        }
        if let SimpleAssignmentTarget::StaticMemberExpression(member) = target
            && let Some((name, is_enumerable)) = shown(&member.property.name)
        {
            let class = self.expression(&member.object).by_ref();
            let value = self.expression(&it.right).handed().owned();
            let key = quote(name);
            let _ = writeln!(
                out,
                "js::show_static({class}, &js::key!({key}), {value}, {is_enumerable})?;"
            );
            return;
        }
        let mut code = String::new();
        let place = self.place(
            it.node_id.get(),
            target,
            &[&it.right],
            it.operator != AssignmentOperator::Assign,
            &mut code,
        );
        if let Place::Variable(symbol) = place
            && let Some(variable) = self.variable(symbol)
            && variable.storage == Storage::Local
            && variable.ty == Type::Number
            && variable.range.is_none()
            && let Some(symbol_text) = compound_operator(it.operator)
            && self.type_of(&it.right) == Type::Number
            && !self.assigns(&it.right, Some(symbol))
            && !self.is_constant(symbol)
        {
            let right = self.expression(&it.right);
            let name = self.name(Capture::Symbol(symbol));
            let _ = writeln!(out, "{name} {symbol_text} {};", right.code);
            return;
        }
        // `text = test ? text + … : …`, which can then add to it in place.
        if let Place::Variable(symbol) = place
            && it.operator == AssignmentOperator::Assign
            && let Expression::ConditionalExpression(value) = it.right.without_parentheses()
            && self.is_growing(symbol, &value.consequent, &value.alternate)
        {
            let test = self.condition(&value.test);
            let consequent = self.expression(&value.consequent);
            let consequent = self.put(&place, &consequent);
            let alternate = self.expression(&value.alternate);
            let alternate = self.put(&place, &alternate);
            let _ = writeln!(out, "if {test} {{ {consequent} }} else {{ {alternate} }}");
            return;
        }
        if let Some(added) = self.addition_in_place(it, target, &place) {
            let _ = writeln!(out, "{{ {code} {added} }}");
            return;
        }
        if let Place::Field(object, field) = &place
            && it.operator == AssignmentOperator::Assign
            && let Expression::ArrayExpression(list) = it.right.without_parentheses()
            && list.elements.is_empty()
            && let value = self.expression(&it.right)
            && let Some(emptied) = field.empty(object, &value)
        {
            let _ = writeln!(out, "{{ {code} {emptied} }}");
            return;
        }
        let is_renewed = it.operator == AssignmentOperator::Assign && self.renew_assigned(it);
        let value = self.assigned_value(it, target, &place);
        if is_renewed {
            self.renewed.pop();
        }
        let put = self.put(&place, &value);
        let _ = if code.is_empty() && !put.starts_with("let ") {
            writeln!(out, "{put}")
        } else {
            writeln!(out, "{{ {code} {put} }}")
        };
    }

    /// `object.key += constant` where nothing is known of what the property holds. A String that
    /// nothing else has can then grow where it is.
    fn addition_in_place(
        &mut self,
        it: &AssignmentExpression<'a>,
        target: &SimpleAssignmentTarget<'a>,
        place: &Place,
    ) -> Option<String> {
        let is_constant = match it.right.without_parentheses() {
            Expression::Identifier(id) => self
                .symbol(id)
                .is_some_and(|it| !self.module.scoping.symbol_is_mutated(it)),
            Expression::StringLiteral(_) | Expression::NumericLiteral(_) => true,
            _ => false,
        };
        if it.operator != AssignmentOperator::Addition
            || !is_constant
            || self.is_sloppy()
            || self.before(target) == Type::Number
            || !matches!(place, Place::Property(..) | Place::Element(_, _, None))
        {
            return None;
        }
        let added = self.expression(&it.right);
        if !added.is_pure {
            return None;
        }
        let added = added.as_operand();
        match place {
            Place::Property(object, site) => Some(format!(
                "js::add_to_property({object}, {site}, {site}, {added})?;"
            )),
            Place::Element(object, property, _) if property.ty != Type::Number => {
                let property = property.as_operand();
                Some(format!(
                    "js::add_to_element({object}, {property}, {added})?;"
                ))
            }
            _ => None,
        }
    }

    /// The value an assignment that isn't logical assigns.
    fn assigned_value(
        &mut self,
        it: &AssignmentExpression<'a>,
        target: &SimpleAssignmentTarget<'a>,
        place: &Place,
    ) -> Ex {
        let Some(operator) = it.operator.to_binary_operator() else {
            return match target {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                    self.named(&it.right, &format!("js::key!({})", quote(&id.name)))
                }
                target if let Some(scoped) = ScopedName::of_target(target) => {
                    self.named(&it.right, &format!("js::key!({})", quote(scoped.name)))
                }
                _ => self.expression(&it.right),
            };
        };
        let mut left = self.get(place, self.before(target));
        self.keep(&mut left, &[&it.right]);
        let right = self.expression(&it.right);
        if let Some(all) = self.place_range(place)
            && let Some(value) = self.whole_compound(it, all, &left, &right)
        {
            return value;
        }
        if let Some(all) = self.bigint_place_range(place)
            && let Some(value) = self.bigint_compound(
                operator,
                &it.right,
                all,
                &left,
                &right,
                !matches!(place, Place::Element(..)),
            )
        {
            return value;
        }
        self.binary_operator(operator, &left, &right)
    }

    /// Whether the index of an element is a Number. One of a typed array may be `undefined`, as
    /// one that is an element itself (`counts[bytes[i]]`), which finds nothing.
    fn is_index(&self, it: &ComputedMemberExpression<'a>) -> bool {
        match self.type_of(&it.expression) {
            Type::Number => true,
            Type::OptionalNumber => self
                .elements(&it.object)
                .is_some_and(|it| !it.are_bigints()),
            _ => false,
        }
    }

    /// The type of what a compound assignment or an update reads from its target.
    fn before(&self, target: &SimpleAssignmentTarget<'a>) -> Type {
        let known = self.module.analysis.known.node(target.node_id());
        match target {
            SimpleAssignmentTarget::ComputedMemberExpression(it)
                if known == Type::Any
                    && !it.optional
                    && self.is_index(it)
                    && self
                        .elements(&it.object)
                        .is_some_and(|it| !it.are_bigints()) =>
            {
                Type::OptionalNumber
            }
            _ => known,
        }
    }

    pub(super) fn assignment(&mut self, it: &AssignmentExpression<'a>) -> Ex {
        let Some(target) = it.left.as_simple_assignment_target() else {
            let value = self.expression(&it.right);
            let name = self.unique("assigned");
            let mut code = format!("{{ let {name} = {};", value.owned());
            let bound = Ex {
                kind: Kind::Variable(None),
                ..Ex::value(name)
            };
            self.destructured = Destructured::Named(self.describe(&it.right));
            self.assign_target(&it.left, &bound, &mut code);
            let _ = write!(code, "{} }}", bound.code);
            return Ex::value(code);
        };
        if it.operator.is_logical() {
            return self.logical_assignment(it, target, true);
        }
        let mut code = "{ ".to_owned();
        let place = self.place(
            it.node_id.get(),
            target,
            &[&it.right],
            it.operator != AssignmentOperator::Assign,
            &mut code,
        );
        if it.operator == AssignmentOperator::Assign
            && let Some(value) = self.unfaced(&it.right)
        {
            // The target gets the object that stands for the instance, but this is the instance.
            let name = self.temporary("assigned");
            let _ = write!(code, "let {name} = {};", value.owned());
            let bound = Ex {
                ty: value.ty,
                kind: Kind::Variable(None),
                ..Ex::value(name)
            };
            let put = self.put(&place, &bound.clone().handed());
            let _ = write!(code, "{put} {} }}", bound.code);
            return Ex {
                ty: value.ty,
                ..Ex::value(code)
            };
        }
        let value = self.assigned_value(it, target, &place);
        let name = self.temporary("assigned");
        if value.is_counted() {
            let bound = Ex::wide(name.clone());
            let put = self.put(&place, &bound);
            let _ = write!(code, "let {name} = {}; {put} {name} }}", value.to_whole());
            return Ex::wide(format!("({code})"));
        }
        let ty = value.ty;
        let _ = write!(code, "let {name} = {};", value.represented_as(ty));
        let bound = Ex {
            ty,
            kind: Kind::Variable(None),
            ..Ex::value(name)
        };
        let put = self.put(&place, &bound);
        let _ = write!(code, "{put} {} }}", bound.code);
        Ex {
            ty,
            ..Ex::value(code)
        }
    }

    /// `a &&= b` and so on, as a block.
    fn logical_assignment(
        &mut self,
        it: &AssignmentExpression<'a>,
        target: &SimpleAssignmentTarget<'a>,
        is_used: bool,
    ) -> Ex {
        let mut code = "{ ".to_owned();
        let place = self.place(it.node_id.get(), target, &[&it.right], true, &mut code);
        let holds = match &place {
            Place::Variable(symbol) => self.variable(*symbol).map(|it| it.ty),
            Place::Field(_, field) => Some(field.ty),
            Place::ListElement(_, access) => Some(access.element),
            Place::Accessor(..) => self.module.analysis.type_of_getter(target.node_id()),
            _ => None,
        };
        if let Some(Type::Instance(holds)) = holds {
            return self.logical_instance_assignment(it, target, &place, holds, is_used, code);
        }
        // All parts are of the union that the place holds, if it is one with instances.
        let mixed = holds.filter(|it| matches!(it, Type::Mixed(_)));
        let ty = mixed.unwrap_or(Type::Any);
        let current = self.get(&place, Type::Any);
        let name = self.temporary("current");
        let _ = write!(code, "let {name} = {};", current.represented_as(ty));
        let bound = Ex {
            ty,
            ..Ex::value(name.clone())
        };
        let test = match it.operator.to_logical_operator() {
            Some(LogicalOperator::And) => bound.condition(),
            Some(LogicalOperator::Or) => format!("!{}", bound.condition()),
            _ => format!("{name}.is_nullish()"),
        };
        let value = self.assigned_value(it, target, &place);
        let _ = write!(code, "if {test} {{");
        if is_used {
            let assigned = self.temporary("assigned");
            let _ = write!(code, "let {assigned} = {};", value.represented_as(ty));
            let bound = Ex {
                ty,
                kind: Kind::Variable(None),
                ..Ex::value(assigned)
            };
            let put = self.put(&place, &bound);
            let _ = write!(code, "{put} {} }} else {{ {name} }} }}", bound.code);
        } else {
            let put = self.put(&place, &value);
            let _ = write!(code, "{put} }} }}");
        }
        let whole = Ex {
            ty,
            ..Ex::value(code)
        };
        let known = self.module.analysis.structs.own(it.node_id.get());
        match known {
            Some(known) if mixed.is_some() && is_used => {
                let ty = Type::Instance(known);
                let known = whole.found(ty).owned();
                Ex {
                    ty,
                    ..Ex::value(known)
                }
            }
            _ => whole,
        }
    }

    /// `a ??= b` and so on, where `a` holds instances, or is nullish. `code` evaluates its parts.
    fn logical_instance_assignment(
        &mut self,
        it: &AssignmentExpression<'a>,
        target: &SimpleAssignmentTarget<'a>,
        place: &Place,
        holds: InstanceType,
        is_used: bool,
        mut code: String,
    ) -> Ex {
        let nullable = InstanceType {
            is_nullable: true,
            ..holds
        };
        let whole = self.module.analysis.structs.own(it.node_id.get());
        let whole = whole.map_or(Type::Any, Type::Instance);
        let current = self.get(place, Type::Any);
        let name = self.temporary("current");
        let _ = write!(code, "let {name} = {};", current.as_instance(nullable));
        let is_and = it.operator == AssignmentOperator::LogicalAnd;
        let not = if is_and { "" } else { "!" };
        let value = self.assigned_value(it, target, place);
        let ty = match (value.ty, whole) {
            (Type::Instance(_), _) => value.ty,
            (_, Type::Instance(_)) => Type::Instance(nullable),
            _ => Type::Any,
        };
        let assigned = self.temporary("assigned");
        let bound = Ex {
            ty,
            kind: Kind::Variable(None),
            ..Ex::value(assigned.clone())
        };
        let put = self.put(place, &bound);
        if !is_used {
            let value = value.represented_as(ty);
            let _ = write!(
                code,
                "if {not}{name}.is_object() {{ let {assigned} = {value}; {put} }} }}"
            );
            return Ex::value(code);
        }
        let unchanged = match whole {
            Type::Instance(whole) if whole.is_nullable => name.clone(),
            Type::Instance(_) if is_and => "unreachable!()".to_owned(),
            Type::Instance(_) => format!("{name}.known()"),
            _ => format!("{name}.nullish()"),
        };
        let _ = write!(
            code,
            "if {not}{name}.is_object() {{ let {assigned} = {}; {put} {} }} else {{ {unchanged} }} }}",
            value.represented_as(ty),
            bound.represented_as(whole),
        );
        Ex {
            ty: whole,
            ..Ex::value(code)
        }
    }

    /// Whether assigning a variable throws.
    fn is_constant(&self, symbol: SymbolId) -> bool {
        let flags = self.module.scoping.symbol_flags(symbol);
        flags.intersects(SymbolFlags::ConstVariable)
    }

    /// `++` and `--`. If the value isn't used, the result is a statement without its `;`.
    pub(super) fn update(&mut self, it: &UpdateExpression<'a>, is_used: bool) -> Ex {
        let (operator, function) = match it.operator {
            UpdateOperator::Increment => ("+=", "increment"),
            UpdateOperator::Decrement => ("-=", "decrement"),
        };
        let mut code = "{ ".to_owned();
        let place = self.place(it.node_id.get(), &it.argument, &[], true, &mut code);
        let is_constant = matches!(place, Place::Variable(symbol) if self.is_constant(symbol));
        if let Place::Variable(symbol) = place
            && let Some(variable) = self.variable(symbol)
            && !is_constant
            && variable.ty == Type::Number
            && let (Storage::Local, Some(all)) = (variable.storage, variable.range)
        {
            return self.update_whole(it, symbol, all, is_used);
        }
        if let Place::Variable(symbol) = place
            && let Some(variable) = self.variable(symbol)
            && !is_constant
            && variable.storage == Storage::Local
            && variable.ty == Type::Number
        {
            let name = self.name(Capture::Symbol(symbol));
            return Ex::number(match (is_used, it.prefix) {
                (false, _) => format!("{name} {operator} 1.0"),
                (true, true) => format!("{{ {name} {operator} 1.0; {name} }}"),
                (true, false) => {
                    let old = self.temporary("old");
                    format!("{{ let {old} = {name}; {name} {operator} 1.0; {old} }}")
                }
            });
        }
        let current = self.get(&place, self.before(&it.argument)).defined();
        if let Some(all) = self.place_range(&place)
            && current.is_whole()
        {
            return self.update_whole_place(it, &place, &current, all, is_used, code);
        }
        if let Some(all) = self.bigint_place_range(&place) {
            return self.update_bigint(it, &place, &current, all, is_used, code);
        }
        if current.ty == Type::Number {
            return self.update_number(&place, &current, it, is_used, code);
        }
        let current = current.passing();
        if !is_used {
            let put = self.put(&place, &Ex::value(format!("js::{function}({current})?")));
            return Ex::value(if code == "{ " && !put.starts_with("let ") {
                put.trim_end_matches(';').to_owned()
            } else {
                format!("{code}{put} }}")
            });
        }
        if it.prefix {
            let name = self.temporary("updated");
            let bound = Ex {
                kind: Kind::Variable(None),
                ..Ex::value(name.clone())
            };
            let put = self.put(&place, &bound);
            let _ = write!(
                code,
                "let {name} = js::{function}({current})?; {put} {name} }}"
            );
        } else {
            let old = self.temporary("old");
            let put = self.put(&place, &Ex::value(format!("js::{function}(&{old})?")));
            let _ = write!(
                code,
                "let {old} = js::to_numeric({current})?; {put} {old} }}"
            );
        }
        Ex::value(code)
    }

    /// [`update`](Self::update) of a target that holds a Number. `code` is the start of a block.
    fn update_number(
        &mut self,
        place: &Place,
        current: &Ex,
        it: &UpdateExpression<'a>,
        is_used: bool,
        mut code: String,
    ) -> Ex {
        let operator = match it.operator {
            UpdateOperator::Increment => "+",
            UpdateOperator::Decrement => "-",
        };
        if !is_used {
            let updated = Ex::number(format!("{} {operator} 1.0", current.code));
            let put = self.put(place, &updated);
            return Ex::value(if code == "{ " && !put.starts_with("let ") {
                put.trim_end_matches(';').to_owned()
            } else {
                format!("{code}{put} }}")
            });
        }
        let old = self.temporary("old");
        let put = self.put(place, &Ex::number(format!("{old} {operator} 1.0")));
        let _ = write!(code, "let {old} = {}; {put} {old}", current.code);
        if it.prefix {
            let _ = write!(code, " {operator} 1.0");
        }
        code.push_str(" }");
        Ex::number(code)
    }

    /// Declares the variables of a pattern: `BindingInitialization`.
    pub(super) fn bind(&mut self, pattern: &BindingPattern<'a>, value: &Ex, out: &mut String) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                if let Some(symbol) = id.symbol_id.get() {
                    self.declare(symbol, value, out);
                }
            }
            BindingPattern::AssignmentPattern(it) => {
                let key = match &it.left {
                    BindingPattern::BindingIdentifier(id) => {
                        format!("js::key!({})", quote(&id.name))
                    }
                    _ => "js::key!(\"\")".to_owned(),
                };
                let value = self.with_default(value, &it.right, &key);
                self.bind(&it.left, &value, out);
            }
            BindingPattern::ObjectPattern(it) => {
                let first = it.properties.first().map(|property| &property.key);
                let source = self.object_source(value, first, out);
                let has_rest = it.rest.is_some();
                let mut keys = Vec::new();
                let mut index = 0;
                while index < it.properties.len() {
                    let mut run_names = Vec::new();
                    let mut end = index;
                    while end < it.properties.len() && run_names.len() < 16 {
                        let property = &it.properties[end];
                        let Some(name) = batchable_key(Self::static_key(&property.key)) else {
                            break;
                        };
                        run_names.push(name);
                        end += 1;
                        if !matches!(property.value, BindingPattern::BindingIdentifier(_)) {
                            break;
                        }
                    }
                    if run_names.len() >= 2 {
                        if has_rest {
                            for name in &run_names {
                                keys.push(format!("js::key!({name})"));
                            }
                        }
                        let names: Vec<String> =
                            (0..run_names.len()).map(|_| self.unique("value")).collect();
                        let _ = writeln!(
                            out,
                            "let [{}] = js::get_values_at({source}, js::read_run!({}))?;",
                            names.join(", "),
                            run_names.join(", ")
                        );
                        for (property, name) in it.properties[index..end].iter().zip(names) {
                            self.bind(&property.value, &Ex::value(name), out);
                        }
                        index = end;
                    } else {
                        let property = &it.properties[index];
                        let value =
                            self.property_value(&source, &property.key, has_rest, &mut keys, out);
                        self.bind(&property.value, &value, out);
                        index += 1;
                    }
                }
                if let Some(rest) = &it.rest {
                    let value = rest_value(&source, &keys);
                    self.bind(&rest.argument, &value, out);
                }
            }
            BindingPattern::ArrayPattern(it) => {
                let iterator = self.array_source(value, true, out);
                self.patterns.push(iterator.clone());
                for element in &it.elements {
                    match element {
                        ArrayPatternElement::Elision(_) => {
                            let _ = writeln!(out, "{iterator}.next_or_undefined()?;");
                        }
                        element => {
                            let value = Ex::value(format!("{iterator}.next_or_undefined()?"));
                            self.bind(element.to_binding_pattern(), &value, out);
                        }
                    }
                }
                if let Some(rest) = &it.rest {
                    let value = Ex::value(format!("{iterator}.rest()?"));
                    self.bind(&rest.argument, &value, out);
                } else {
                    let _ = writeln!(out, "{iterator}.close()?;");
                }
                self.patterns.pop();
            }
        }
    }

    /// `value`, or `default` if it is `undefined`.
    pub(super) fn with_default(&mut self, value: &Ex, default: &Expression<'a>, key: &str) -> Ex {
        let name = self.temporary("value");
        let default = self.named(default, key);
        let ty = value.ty.defined();
        if value.ty.is_optional()
            && default.ty == ty
            && matches!(ty, Type::Number | Type::Boolean | Type::String)
        {
            let given = Ex::optional(value.ty, name.clone());
            let tag = value.tag.as_ref().zip(default.as_tag());
            let tag = tag.map(|(tag, default)| {
                format!(
                    "{{ let {name} = {tag}; if {name}.is_undefined() {{ {default} }} else {{ {name} }} }}"
                )
            });
            return Ex {
                ty,
                tag,
                ..Ex::value(format!(
                    "{{ let {name} = {}; if {name}.is_undefined() {{ {} }} else {{ {} }} }}",
                    value.represented_as(value.ty),
                    default.represented_as(ty),
                    given.represented_as(ty)
                ))
            };
        }
        let default = default.represented_as(Type::Any);
        Ex::value(format!(
            "{{ let {name} = {}; if {name}.is_undefined() {{ {default} }} else {{ {name} }} }}",
            value.represented_as(Type::Any)
        ))
    }

    /// Keeps the value an object pattern takes apart, and returns a reference to it. `first` is
    /// the pattern's first key.
    fn object_source(
        &mut self,
        value: &Ex,
        first: Option<&AstPropertyKey<'a>>,
        out: &mut String,
    ) -> String {
        let named = std::mem::take(&mut self.destructured);
        let first = first.and_then(AstPropertyKey::static_name);
        self.checked_source(
            value,
            &named,
            first.map(|name| name.display().to_string()),
            out,
        )
    }

    fn checked_source(
        &mut self,
        value: &Ex,
        named: &Destructured,
        first: Option<String>,
        out: &mut String,
    ) -> String {
        let source = self.unique("source");
        let is_kept = value.ty == Type::Any
            && value.boxed.is_none()
            && (matches!(value.kind, Kind::Variable(_)) && value.is_pure || self.is_lasting(value));
        if is_kept {
            let _ = writeln!(out, "let {source} = {};", value.by_ref());
        } else {
            let _ = writeln!(out, "let {source} = &{};", value.owned());
        }
        // Reading the first property throws the right error.
        if *named != Destructured::Nested || first.is_none() {
            let name = match named {
                Destructured::Named(name) => name.as_str(),
                _ => "",
            };
            let _ = writeln!(
                out,
                "js::require_object_coercible({source}, {}, {})?;",
                quote(name),
                quote(&first.unwrap_or_default())
            );
        }
        source
    }

    fn array_source(&mut self, value: &Ex, is_declaration: bool, out: &mut String) -> String {
        // V8 names what it takes elements from only in declarations, and only if it is simple.
        let name = match std::mem::take(&mut self.destructured) {
            Destructured::Named(name)
                if name == ".for"
                    || is_declaration && !name.contains(['.', '(', '[']) && !name.is_empty() =>
            {
                name
            }
            _ => String::new(),
        };
        let iterator = self.unique("iterator");
        let _ = writeln!(
            out,
            "let mut {iterator} = js::iterate({}, {})?;",
            value.by_ref(),
            quote(&name)
        );
        iterator
    }

    /// The value of a property in an object pattern. With a rest element, `keys` collects the
    /// keys taken.
    fn property_value(
        &mut self,
        source: &str,
        key: &AstPropertyKey<'a>,
        has_rest: bool,
        keys: &mut Vec<String>,
        out: &mut String,
    ) -> Ex {
        let is_static = Self::static_key(key).is_some();
        let mut key = self.key(key);
        if has_rest && !is_static {
            let name = self.unique("key");
            let _ = writeln!(out, "let {name} = {key};");
            keys.push(format!("{name}.clone()"));
            key = name;
        } else if has_rest {
            keys.push(key.clone());
        }
        taken(source, &key)
    }

    /// Assigns to a target that may be a pattern: `DestructuringAssignmentEvaluation`.
    pub(super) fn assign_target(
        &mut self,
        target: &AssignmentTarget<'a>,
        value: &Ex,
        out: &mut String,
    ) {
        match target {
            AssignmentTarget::ArrayAssignmentTarget(it) => {
                let iterator = self.array_source(value, false, out);
                self.patterns.push(iterator.clone());
                for element in &it.elements {
                    match element {
                        ArrayAssignmentTargetElement::Elision(_) => {
                            let _ = writeln!(out, "{iterator}.next_or_undefined()?;");
                        }
                        element => {
                            let value = Ex::value(format!("{iterator}.next_or_undefined()?"));
                            self.assign_maybe_default(
                                element.to_assignment_target_maybe_default(),
                                &value,
                                out,
                            );
                        }
                    }
                }
                if let Some(rest) = &it.rest {
                    let value = Ex::value(format!("{iterator}.rest()?"));
                    self.assign_target(&rest.target, &value, out);
                } else {
                    let _ = writeln!(out, "{iterator}.close()?;");
                }
                self.patterns.pop();
            }
            AssignmentTarget::ObjectAssignmentTarget(it) => {
                let named = std::mem::take(&mut self.destructured);
                let first = it.properties.first().and_then(|property| match property {
                    AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) => {
                        Some(property.binding.name.to_string())
                    }
                    AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) => {
                        property
                            .name
                            .static_name()
                            .map(|name| name.display().to_string())
                    }
                });
                let source = self.checked_source(value, &named, first, out);
                let has_rest = it.rest.is_some();
                let mut keys = Vec::new();
                for property in &it.properties {
                    match property {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(property) => {
                            let name = &property.binding.name;
                            let key = format!("js::key!({})", quote(name));
                            if has_rest {
                                keys.push(key.clone());
                            }
                            let mut value = taken(&source, &key);
                            if let Some(default) = &property.init {
                                value = self.with_default(&value, default, &key);
                            }
                            let place = self.named_place(&property.binding);
                            let put = self.put(&place, &value);
                            let _ = writeln!(out, "{put}");
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(property) => {
                            let is_first = property.name.is_expression();
                            let value = self.property_value(
                                &source,
                                &property.name,
                                has_rest || is_first,
                                &mut keys,
                                out,
                            );
                            self.assign_maybe_default(&property.binding, &value, out);
                        }
                    }
                }
                if let Some(rest) = &it.rest {
                    let value = rest_value(&source, &keys);
                    self.assign_target(&rest.target, &value, out);
                }
            }
            target => {
                if let Some(target) = target.as_simple_assignment_target() {
                    let mut code = String::new();
                    let place = self.place(target.node_id(), target, &[], false, &mut code);
                    let put = self.put(&place, value);
                    let _ = if code.is_empty() {
                        writeln!(out, "{put}")
                    } else {
                        writeln!(out, "{{ {code} {put} }}")
                    };
                }
            }
        }
    }

    fn assign_maybe_default(
        &mut self,
        target: &AssignmentTargetMaybeDefault<'a>,
        value: &Ex,
        out: &mut String,
    ) {
        match target {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(it) => {
                let key = match &it.binding {
                    AssignmentTarget::AssignmentTargetIdentifier(id)
                        if it.span.start == id.span.start =>
                    {
                        format!("js::key!({})", quote(&id.name))
                    }
                    AssignmentTarget::StaticMemberExpression(member)
                        if let Some(scoped) = ScopedName::of(member) =>
                    {
                        format!("js::key!({})", quote(scoped.name))
                    }
                    _ => "js::key!(\"\")".to_owned(),
                };
                let value = self.with_default(value, &it.init, &key);
                self.assign_target(&it.binding, &value, out);
            }
            target => self.assign_target(target.to_assignment_target(), value, out),
        }
    }
}

/// The quoted string literal of a static, non-numeric key suitable for `js::read_run!`.
fn batchable_key(key: Option<String>) -> Option<String> {
    let key = key?;
    let name = key
        .strip_prefix("js::key!(")
        .and_then(|name| name.strip_suffix(')'))?;
    if name
        .trim_start_matches('"')
        .starts_with(|it: char| it.is_ascii_digit())
    {
        return None;
    }
    Some(name.to_owned())
}

/// The value that a pattern takes from `source`. An access to a fixed name remembers where the
/// property was, but those to elements can't.
fn taken(source: &str, key: &str) -> Ex {
    let name = key
        .strip_prefix("js::key!(")
        .and_then(|name| name.strip_suffix(')'));
    Ex::value(match name {
        Some(name)
            if !name
                .trim_start_matches('"')
                .starts_with(|it: char| it.is_ascii_digit()) =>
        {
            format!("js::get_v_at({source}, js::site!({name}))?")
        }
        _ => format!("js::get_v({source}, &{key})?"),
    })
}

fn rest_value(source: &str, keys: &[String]) -> Ex {
    Ex::value(format!(
        "js::rest_object({source}, &[{}])?",
        keys.join(", ")
    ))
}

/// The Rust compound assignment that does the same for `f64`s.
fn compound_operator(operator: AssignmentOperator) -> Option<&'static str> {
    Some(match operator {
        AssignmentOperator::Addition => "+=",
        AssignmentOperator::Subtraction => "-=",
        AssignmentOperator::Multiplication => "*=",
        AssignmentOperator::Division => "/=",
        AssignmentOperator::Remainder => "%=",
        _ => return None,
    })
}

/// A value that an element of a typed array is set to, if it has the type of one.
fn item_value(elements: Elements, value: &Ex) -> Option<String> {
    match value.ty.defined() {
        Type::BigInt(width) if elements.are_bigints() && width != Width::Unknown => {
            Some(value.in_width(Width::Wide))
        }
        Type::Number if !elements.are_bigints() => Some(value.index()),
        _ => None,
    }
}

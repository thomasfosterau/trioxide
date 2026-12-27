//! Expressions (ECMA-262 §13).

use std::fmt::Write as _;

use oxc_ast::ast::{
    ArrayExpression, ArrayExpressionElement, BinaryExpression, CallExpression, ChainElement,
    ChainExpression, ComputedMemberExpression, Expression, IdentifierReference, ImportExpression,
    ImportPhase, LogicalExpression, NewExpression, ObjectExpression, ObjectMethodKind,
    ObjectMethodProperty, ObjectPropertyKind, PropertyKey as AstPropertyKey,
    TaggedTemplateExpression, TemplateLiteral, UnaryExpression, YieldExpression,
};
use oxc_span::GetSpan as _;
use oxc_syntax::{
    node::NodeId,
    operator::{BinaryOperator, LogicalOperator, UnaryOperator},
};
use trioxide_types::BuiltInClass;

use super::{
    Chain, Ex, Integer, Kind, Lasts, Lender, Lowerer, Unit, argument_expressions,
    generators::Runs,
    integers::compared,
    js_string, literal_to_uint32, quote,
    structs::{self, FieldAccess, numbers, tag_as},
};
use crate::analysis::{
    Capture, Direct, FrameKind, MathFunction, Storage, Type, ViewRead, applied, binary_type,
    math_constant,
};
use crate::{
    declared::untyped_name,
    direct_evals,
    keys::is_name,
    members::namespace_member,
    module::{DEFER, constant_specifier, requested_by},
    scripts::ScriptCall,
    structs::{Claim, Form, InstanceType, Items, StructId, array_test, print_console},
    with_statements::{ScopedName, with_object},
};

impl<'a> Lowerer<'_, 'a> {
    /// Lowers an expression to a Rust one.
    pub(super) fn expression(&mut self, expression: &Expression<'a>) -> Ex {
        let value = match expression {
            Expression::Super(_) => self.this(),
            _ => self.whole_expression(expression),
        };
        self.used_part(expression, value)
    }

    /// The same for an instance of a class that extends `Array` of which something uses the list.
    pub(super) fn whole_expression(&mut self, expression: &Expression<'a>) -> Ex {
        if let Some(value) = self.faced(expression) {
            return value;
        }
        let outer = self.own.take();
        let value = self.plain_expression(expression);
        self.own = outer;
        value
    }

    fn plain_expression(&mut self, expression: &Expression<'a>) -> Ex {
        let ty = self.type_of(expression);
        if let Type::BigInt(width) = ty
            && let Some(value) = self.constant_bigint(expression)
        {
            return Ex::bigint(width, width.literal(value)).pure();
        }
        self.evaluated(expression).known(ty)
    }

    pub(super) fn evaluated(&mut self, expression: &Expression<'a>) -> Ex {
        let node = expression.node_id();
        let types = &self.module.analysis.structs.types;
        if let Some((claim, ty)) = types.claim(node) {
            if let Expression::NewExpression(it) = expression
                && claim.name.is_none()
            {
                return self.new_of_value(it, claim, *ty);
            }
            let outer = types.open(Some(node));
            let value = self.whole_expression(expression);
            self.module.analysis.structs.types.open(outer);
            return self.claimed(&value, claim, *ty);
        }
        if types.is_boxed(node) {
            if let Expression::Identifier(it) = expression
                && let Some(symbol) = self.symbol(it)
                && let value = self.read(symbol)
                && value.ty.structure().is_none()
            {
                // It wasn't taken out of the object.
                return value;
            }
            let outer = types.open(Some(node));
            let value = self.whole_expression(expression);
            self.module.analysis.structs.types.open(outer);
            return Ex::value(format!("{}.boxed()", value.operand()));
        }
        match expression {
            Expression::BooleanLiteral(it) => Ex::boolean(it.value.to_string()).simple().pure(),
            Expression::NullLiteral(_) => Ex::value("js::Value::Null").pure(),
            Expression::NumericLiteral(it) => Ex::integer(Integer::Literal(it.value)).pure(),
            Expression::BigIntLiteral(it) => {
                // Those that never need an `Rc` are made as they are used.
                let small = it.value.parse::<i64>().ok().filter(|it| *it < 1 << 62);
                Ex::value(match small {
                    Some(value) => format!("js::Value::from(js::BigInt::from({value}_i64))"),
                    None => format!("js::bigint!({})", quote(&it.value)),
                })
                .pure()
            }
            Expression::StringLiteral(it) => match it.value.as_str() {
                Some(text) => Ex {
                    text: text.is_ascii().then(|| quote(text)),
                    ..Ex::string(format!("js::text!({})", quote(text))).pure()
                }
                .boxed(Ex::value(js_string(it.value)).pure()),
                None => Ex::value(js_string(it.value)).pure(),
            },
            Expression::RegExpLiteral(it) => {
                let flags = it.regex.flags.to_string();
                let pattern = self.regexp(&it.regex.pattern.text, &flags);
                Ex::value(format!("js::regexp!({pattern})?"))
            }
            Expression::TemplateLiteral(it) => {
                let value = self.template(it);
                self.consuming(it.node_id.get(), value)
            }
            Expression::TaggedTemplateExpression(it) => self.tagged_template(it),
            Expression::Identifier(it) if let Some(class) = self.class_value(it.node_id.get()) => {
                class
            }
            Expression::Identifier(it) => match self.symbol(it) {
                Some(symbol) => {
                    let value = self.read(symbol);
                    let value = self.narrowed(value, it.node_id.get());
                    let value = self.given_away(it, value);
                    self.last_use(it.node_id.get(), value)
                }
                None => self.read_global(&it.name),
            },
            Expression::ThisExpression(_) => self.this(),
            Expression::NewTarget(_) => {
                if self.is_shared(Capture::NewTarget) {
                    Ex::value("new_target.value()")
                } else if matches!(
                    self.module.analysis.frames[self.own_frame().0].kind,
                    FrameKind::ClassElement | FrameKind::Program
                ) {
                    Ex::undefined()
                } else {
                    Ex::value("call.new_target()")
                }
            }
            Expression::ArrayExpression(it) => self.array(it),
            Expression::ObjectExpression(it) => self.object(it),
            Expression::FunctionExpression(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::ClassExpression(_) => self.named(expression, "js::key!(\"\")"),
            Expression::ParenthesizedExpression(it) => self.expression(&it.expression),
            Expression::SequenceExpression(it) => {
                let Some((last, rest)) = it.expressions.split_last() else {
                    return Ex::undefined();
                };
                let mut code = "{ ".to_owned();
                for expression in rest {
                    self.discard(expression, &mut code);
                }
                self.block_value(code, last)
            }
            Expression::UnaryExpression(it) => self.unary(it),
            Expression::BinaryExpression(it) => {
                let value = self.binary(it);
                self.consuming(it.node_id.get(), value)
            }
            Expression::LogicalExpression(it) => self.logical(it, self.type_of(expression)),
            Expression::ConditionalExpression(it) => {
                let test = self.condition(&it.test);
                let ty = self.type_of(expression);
                if let "true" | "false" = &*test {
                    let part = if test == "true" {
                        &it.consequent
                    } else {
                        &it.alternate
                    };
                    let part = self.expression(part);
                    return if part.ty == ty {
                        part
                    } else {
                        Ex {
                            ty,
                            ..Ex::value(part.represented_as(ty))
                        }
                    };
                }
                let consequent = self.expression(&it.consequent);
                let alternate = self.expression(&it.alternate);
                if ty == Type::Number
                    && let Some(choice) = self.whole_choice(it, &test, &consequent, &alternate)
                {
                    return choice;
                }
                let parts = match (&consequent.text, &alternate.text) {
                    (Some(one), Some(other)) => Some(vec![
                        format!(
                            "if {test} {{ js::Part::ascii({one}) }} else {{ js::Part::ascii({other}) }}"
                        )
                        .into(),
                    ]),
                    _ => None,
                };
                let written = match (consequent.written_whole(), alternate.written_whole()) {
                    (None, None) => None,
                    _ if !super::writers::is_text(ty) => None,
                    (one, other) => {
                        let [one, other] =
                            [(one, &consequent), (other, &alternate)].map(|(written, value)| {
                                written.unwrap_or_else(|| {
                                    super::writers::written(&value.string_parts("to_text"))
                                })
                            });
                        Some(format!("if {test} {{ {one} }} else {{ {other} }}").into())
                    }
                };
                let has_tags = !self.module.analysis.structs.tags.is_empty();
                let tag = match (consequent.as_tag(), alternate.as_tag()) {
                    (Some(one), Some(other)) if has_tags => {
                        Some(format!("(if {test} {{ {one} }} else {{ {other} }})"))
                    }
                    _ => None,
                };
                let mut consequent = consequent.represented_as(ty);
                let alternate = alternate.represented_as(ty);
                // Nothing else says of what a union is that has no instances.
                if let Type::Mixed(id) = ty
                    && self.structure(id).0.is_primitives()
                    && let Some(value) = consequent.strip_prefix("js::Mixed::")
                {
                    consequent = format!("js::Mixed::<js::Primitives>::{value}");
                }
                Ex {
                    ty,
                    parts,
                    written,
                    tag,
                    ..Ex::value(format!(
                        "if {test} {{ {consequent} }} else {{ {alternate} }}"
                    ))
                }
            }
            Expression::AssignmentExpression(it) => self.assignment(it),
            Expression::UpdateExpression(it) => self.update(it, true),
            Expression::StaticMemberExpression(it) => {
                if let Some(name) = ScopedName::of(it) {
                    return self.read_scoped(&name);
                }
                if let Some(name) = self.class_name(it) {
                    return name;
                }
                if self
                    .module
                    .analysis
                    .is_math(&self.module.scoping, &it.object)
                    && let Some(constant) = math_constant(&it.property.name)
                {
                    return Ex::number(constant).simple().pure();
                }
                if let Some(export) = self.namespace_member(&it.object, &it.property.name) {
                    return export;
                }
                if self
                    .module
                    .analysis
                    .is_object_prototype(&self.module.scoping, expression)
                {
                    return Ex::value("js::object_prototype()");
                }
                let node = it.node_id.get();
                if let Some(value) =
                    self.getter_call(node, &it.object, it.optional, &it.property.name)
                {
                    return value;
                }
                if matches!(it.object, Expression::Super(_)) {
                    if let Some(size) = self.collection_size(it) {
                        return size;
                    }
                    return self.super_property(&format!("js::key!({})", quote(&it.property.name)));
                }
                if let Some(field) = self.instance_field(&it.object, &it.property.name) {
                    let value = self.field_of(it.node_id.get(), &it.object, it.optional, field);
                    return self.narrowed(value, node);
                }
                if let Some(value) = self.named_entry(it) {
                    return value;
                }
                if let Some(length) = self.list_length(it) {
                    return length;
                }
                if let Some(size) = self.collection_size(it) {
                    return size;
                }
                if let Some(length) = self.string_length(it) {
                    return length;
                }
                let items = (it.property.name == "length" && !it.optional)
                    .then(|| self.items(&it.object))
                    .flatten();
                let object = self.object_of(&it.object, it.optional);
                let site = super::site(&it.property.name);
                if let Some(items) = items {
                    let object = super::holder_of(&object.by_ref());
                    let length = match &items.view {
                        Some(view) => format!("{view}.length({object})?"),
                        None => format!("js::get_numbers_length({object}, {site})?"),
                    };
                    return Ex::number(length).simple();
                }
                let ty = self.type_of(expression);
                let value = Ex::property(&object, &site, ty);
                let caught = (ty == Type::Any).then(|| self.caught_property(it, &object, &value));
                caught.flatten().unwrap_or(value)
            }
            Expression::ComputedMemberExpression(it) => {
                if matches!(it.object, Expression::Super(_)) {
                    return self.super_element(&it.expression);
                }
                if let Some(element) = self.list_element(it) {
                    return element;
                }
                if let Some(element) = self.string_element(it) {
                    return element;
                }
                if self.reads_arguments(it.node_id.get()) {
                    let object = self.arguments_object();
                    return self.argument_at("call.arguments", &it.expression, &object);
                }
                if let Some(slice) = self.slice(&it.object) {
                    let array = super::slice_array(&slice);
                    return self.argument_at(&slice, &it.expression, &array);
                }
                let element = self.element(it, self.type_of(expression));
                let analysis = &self.module.analysis;
                if let Some(Integer::Optional(code)) = &element.integer
                    && analysis.is_element_inside(&self.module.scoping, it)
                {
                    return Ex::integer(Integer::Wide(format!("{code}.present()?")));
                }
                element
            }
            Expression::PrivateFieldExpression(it) => {
                let node = it.node_id.get();
                if let Some(value) = self.getter_call(node, &it.object, it.optional, &it.field.name)
                {
                    return value;
                }
                if let Some(field) =
                    self.instance_field(&it.object, &self.module.analysis.private_field(&it.field))
                {
                    return self.field_of(it.node_id.get(), &it.object, it.optional, field);
                }
                let object = self.object_of(&it.object, it.optional);
                let name = self.private_name(it.field.node_id.get());
                Ex::private_member(&object, &name)
            }
            Expression::PrivateInExpression(it) => {
                let name = self.private_name(it.left.node_id.get());
                let object = self.expression(&it.right).by_ref();
                Ex::boolean(format!("js::private_in({name}, {object})?")).simple()
            }
            Expression::CallExpression(it) => match self.late_call(it) {
                Some(result) => result,
                None => self.call(it),
            },
            Expression::NewExpression(it) => self.new_expression(it),
            Expression::ChainExpression(it) => match self.type_of(expression) {
                ty @ Type::Instance(of) => {
                    let undefined = if of.of.is_small() {
                        "js::NullableSmall::UNDEFINED"
                    } else {
                        "js::Nullable::UNDEFINED"
                    };
                    self.chain(it, ty, undefined)
                }
                ty @ Type::Mixed(_) => self.chain(it, ty, "js::Mixed::Undefined"),
                ty if ty.is_optional() => self.chain(it, ty, super::undefined(ty)),
                _ => self.chain(it, Type::Any, "js::Value::Undefined"),
            },
            Expression::AwaitExpression(it) => self.await_expression(it),
            Expression::YieldExpression(it) => self.yield_expression(it),
            Expression::ImportExpression(it) => self.import_expression(it),
            Expression::ImportMeta(_) => {
                self.uses_import_meta = true;
                let path = quote(&self.graph.relative_path(self.module.id));
                Ex::value(format!("js::import_meta(&IMPORT_META, {path})"))
            }
            other => self.unsupported(other.span(), "this syntax can't be compiled to Rust"),
        }
    }

    /// `import(…)`.
    /// How the runtime loads the module that a specifier stands for: its record, and the function
    /// that makes its namespace object.
    fn import_target(&self, specifier: &str) -> Option<String> {
        let id = self.module.requests.get(specifier)?;
        let name = &self.graph.module(*id).name;
        let namespace = if specifier.starts_with(DEFER) {
            "deferred_namespace"
        } else {
            "namespace"
        };
        Some(format!(
            "&crate::{name}::MODULE, crate::{name}::{namespace}"
        ))
    }

    /// The modules that an `import()` may load, by their specifiers.
    fn known_modules(&self, is_deferred: bool) -> String {
        let specifiers = self.module.dynamic.iter();
        let known: Vec<String> = specifiers
            .filter_map(|specifier| {
                let own = specifier.strip_prefix(DEFER);
                let is_wanted = own.is_some() == is_deferred;
                let own = own.unwrap_or(specifier);
                let target = self.import_target(specifier)?;
                is_wanted.then(|| format!("({}, {target})", quote(own)))
            })
            .collect();
        known.join(", ")
    }

    /// Tells the runtime which modules code in texts may import.
    pub(super) fn register_modules(&self) -> String {
        let known = if self.module.runs_code {
            self.known_modules(false)
        } else {
            String::new()
        };
        if known.is_empty() {
            return known;
        }
        format!("js::register_modules(&[{known}]);\n")
    }

    fn import_expression(&mut self, it: &ImportExpression<'a>) -> Ex {
        let is_deferred = it.phase == Some(ImportPhase::Defer);
        let import = match it.phase {
            Some(ImportPhase::Defer) => "import_deferred_module",
            Some(ImportPhase::Source) => "import_module_source",
            None => "import_module",
        };
        if let Some(specifier) = constant_specifier(&it.source)
            && it.options.is_none()
            && it.phase != Some(ImportPhase::Source)
            && let Some(target) = self.import_target(&requested_by(it, &specifier))
        {
            if specifier.starts_with(crate::library::REQUIRE) {
                let id = self.module.requests[&specifier];
                return Ex::value(if self.graph.waits(id) {
                    "js::require_async_module()?".to_owned()
                } else {
                    format!("js::require_module({target})?")
                });
            }
            return Ex::value(format!("js::{import}({target})?"));
        }
        let known = self.known_modules(is_deferred);
        let source = self.expression(&it.source).owned();
        let options = match &it.options {
            Some(options) => format!("Some({})", self.expression(options).by_ref()),
            None => "None".to_owned(),
        };
        Ex::value(format!(
            "js::import_call(&{source}, {options}, &[{known}], js::{import})?"
        ))
    }

    /// Whether reading a variable can't throw.
    fn is_ready(&self, id: &IdentifierReference<'a>) -> bool {
        let Some(symbol) = self.symbol(id) else {
            return false;
        };
        if let Some(variable) = self.variable(symbol) {
            return !variable.is_checked;
        }
        let import = self.module.imports.get(&symbol);
        let home = import.and_then(|(specifier, _)| self.module.requests.get(specifier));
        home.is_some_and(|home| !self.cyclic.contains(home))
    }

    /// Lowers an expression whose value isn't used, to a statement.
    pub(super) fn discard(&mut self, expression: &Expression<'a>, out: &mut String) {
        match expression {
            // Inlined calls of static methods start with their class.
            Expression::Identifier(id) if self.is_ready(id) => return,
            Expression::Identifier(id) if let Some(check) = self.check_early(id.node_id.get()) => {
                let _ = writeln!(out, "{check}");
                return;
            }
            Expression::AssignmentExpression(it) => {
                self.assignment_statement(it, out);
                return;
            }
            Expression::UpdateExpression(it) => {
                let code = self.update(it, false).code;
                let _ = writeln!(out, "{code};");
                return;
            }
            Expression::SequenceExpression(it) => {
                for expression in &it.expressions {
                    self.discard(expression, out);
                }
                return;
            }
            Expression::LogicalExpression(it) if it.operator != LogicalOperator::Coalesce => {
                let left = self.condition(&it.left);
                let test = match it.operator {
                    LogicalOperator::And => left,
                    _ => format!("!({left})"),
                };
                let _ = write!(out, "if {test} {{");
                self.discard(&it.right, out);
                out.push_str("}\n");
                return;
            }
            Expression::ConditionalExpression(it) => {
                let test = self.condition(&it.test);
                let _ = write!(out, "if {test} {{");
                self.discard(&it.consequent, out);
                out.push_str("} else {");
                self.discard(&it.alternate, out);
                out.push_str("}\n");
                return;
            }
            Expression::UnaryExpression(it) if it.operator == UnaryOperator::Void => {
                self.discard(&it.argument, out);
                return;
            }
            Expression::StringLiteral(_) => return,
            Expression::CallExpression(it)
                if self.module.analysis.map_call(it).is_some()
                    && let Some(call) = self.map_call(it, true) =>
            {
                let _ = writeln!(out, "let _ = {};", call.code);
                return;
            }
            Expression::CallExpression(it) if let Some(code) = self.assign_fields(it, None) => {
                out.push_str(&code);
                return;
            }
            _ => {}
        }
        let value = self.evaluated(expression);
        if value.is_pure {
            return;
        }
        let _ = if value.code.ends_with('?') && !super::is_block(&value.code) {
            writeln!(out, "{};", value.code)
        } else {
            writeln!(out, "let _ = {};", value.code)
        };
    }

    /// Ends a block that evaluates to an expression. `code` starts with `{`.
    fn block_value(&mut self, mut code: String, last: &Expression<'a>) -> Ex {
        let value = self.expression(last);
        if value.is_whole() {
            return Ex::wide(format!("({code}{} }})", value.to_whole()));
        }
        let ty = value.ty;
        let written = value
            .written_whole()
            .filter(|_| super::writers::is_text(ty))
            .map(|it| format!("{code}{it} }}").into());
        code.push_str(&value.represented_as(ty));
        code.push_str(" }");
        Ex {
            ty,
            written,
            ..Ex::value(code)
        }
    }

    pub(super) fn read_global(&mut self, name: &str) -> Ex {
        match name {
            "undefined" => Ex::undefined(),
            "NaN" => Ex::number("f64::NAN").simple().pure(),
            "Infinity" => Ex::number("f64::INFINITY").simple().pure(),
            "arguments" if self.has_arguments() => {
                if self.is_shared(Capture::Arguments) {
                    Ex::value("arguments.value()")
                } else {
                    Ex {
                        kind: Kind::Variable(None),
                        ..Ex::value("arguments").pure()
                    }
                }
            }
            "globalThis" if self.uses_host_globals() => Ex::value("js::host_global()"),
            name => self.get_global(name),
        }
    }

    /// Whether this module is the library's, and has globals that the program doesn't.
    fn uses_host_globals(&self) -> bool {
        self.has_hidden_globals && self.module.is_library
    }

    pub(super) fn get_global(&self, name: &str) -> Ex {
        let function = if self.uses_host_globals() {
            "host_global_at"
        } else {
            "global_at"
        };
        Ex::value(format!("js::{function}({})?", super::site(name)))
    }

    /// `ResolveThisBinding`.
    pub(super) fn this(&mut self) -> Ex {
        let own = self.own_frame();
        let frame = &self.module.analysis.frames[own.0];
        if frame.kind == FrameKind::Program {
            return Ex::undefined();
        }
        if frame.is_derived_constructor && self.receiver_of(own).is_none() {
            return if self.is_shared(Capture::This) {
                Ex::value("this.this()?")
            } else {
                Ex {
                    kind: Kind::Reference,
                    ..Ex::value("this.this()?")
                }
            };
        }
        if own != self.frame || self.is_shared(Capture::This) {
            return match self.receiver_of(own) {
                Some(ty) if !frame.is_derived_constructor => Ex {
                    ty: Type::Instance(ty),
                    borrows: Some(Lender::Scope),
                    ..Ex::reference("this")
                },
                Some(ty) => self.read_instance("this", "this", Storage::Shared, ty, Lasts::Changes),
                None => Ex::reference("this"),
            };
        }
        match self.body.receiver {
            Some(ty) => Ex {
                ty,
                borrows: Some(Lender::Scope),
                ..Ex::reference("this")
            },
            None => Ex::reference("call.this"),
        }
    }

    /// `ns.name` where `ns` is an imported namespace: the export itself.
    fn namespace_member(&mut self, object: &Expression<'a>, name: &str) -> Option<Ex> {
        let Expression::Identifier(id) = object else {
            return None;
        };
        let symbol = self.symbol(id)?;
        let (specifier, crate::module::ImportName::Namespace) = self.module.imports.get(&symbol)?
        else {
            return None;
        };
        let target = *self.module.requests.get(specifier)?;
        let resolved = self.graph.resolve_export(target, name)?;
        Some(self.read_export(resolved, name))
    }

    /// The object of a member expression, which ends an optional chain if `?.` follows it and
    /// it is nullish.
    pub(super) fn object_of(&mut self, object: &Expression<'a>, optional: bool) -> Ex {
        let value = self.whole_object_of(object, optional);
        self.used_part(object, value)
    }

    /// The same for an instance of a class that extends `Array` of which something uses the list.
    pub(super) fn whole_object_of(&mut self, object: &Expression<'a>, optional: bool) -> Ex {
        let value = match object {
            Expression::Super(_) => self.this(),
            _ => self.whole_expression(object),
        };
        if !optional {
            return value;
        }
        let base = self.temporary("base");
        let stop = self.stop_chain();
        if let Type::Instance(ty) = value.ty {
            if !ty.is_nullable {
                return value;
            }
            let ty = InstanceType {
                is_nullable: false,
                ..ty
            };
            return Ex::instance(
                format!(
                    "{{ let {base} = {}; if {base}.is_nullish() {{ {stop} }} {base}.known() }}",
                    value.owned()
                ),
                ty,
            );
        }
        let checked = |value: String| {
            format!("{{ let {base} = {value}; if {base}.is_nullish() {{ {stop} }} {base} }}")
        };
        Ex::value(checked(value.owned())).with_path(value.as_path().map(checked))
    }

    pub(super) fn stop_chain(&self) -> String {
        match self.chains.last() {
            Some(chain) => format!("break {} {};", chain.label, chain.otherwise),
            None => String::new(),
        }
    }

    /// What the expression with this node reads, as the type that the program found out it has.
    pub(super) fn narrowed(&self, value: Ex, node: NodeId) -> Ex {
        let structs = &self.module.analysis.structs;
        let instance = structs.types.get(&node).map(|ty| Type::Instance(*ty));
        match instance.or_else(|| structs.mixed.get(&node).copied()) {
            Some(ty) if value.ty.structure().is_some() => value.found(ty),
            Some(Type::Instance(ty)) => {
                let name = self.type_name(ty.of);
                let is_place = value.kind != Kind::Owned;
                let code = format!("js::known_unboxed::<{name}>({})", value.by_ref());
                if is_place {
                    Ex {
                        ty: Type::Instance(ty),
                        ..Ex::reference(code)
                    }
                } else {
                    Ex::instance(format!("{code}.clone()"), ty)
                }
            }
            _ => value,
        }
    }

    /// The instance that a value stands for because code uses a private name of its class on it.
    fn claimed(&self, value: &Ex, claim: &Claim, ty: InstanceType) -> Ex {
        let name = claim.name.map(|it| self.private_name(it));
        let (of, name) = (self.type_name(claim.of), name.unwrap_or_default());
        let has_name = match &claim.classes {
            Some(classes) => format!("|it| matches!(it.class, {})", numbers(classes)),
            None => "|_| true".to_owned(),
        };
        let action = if claim.is_write { "write" } else { "read" };
        let value = value.by_ref();
        let function = if ty.is_nullable {
            "nullable_with"
        } else {
            "instance_with"
        };
        Ex::instance(
            format!("js::{function}::<{of}>({value}, &{name}, \"{action}\", {has_name})?"),
            ty,
        )
    }

    /// The field of an instance, whose object ends an optional chain if `?.` follows it.
    /// `node` is the member expression.
    pub(super) fn field_of(
        &mut self,
        node: NodeId,
        object: &Expression<'a>,
        is_optional: bool,
        mut field: FieldAccess,
    ) -> Ex {
        let object = self.object_of(object, is_optional);
        field.is_lent =
            !field.is_fixed && !field.is_copied() && self.module.analysis.unchanged.contains(&node);
        Ex {
            is_fleeting: object.kind == Kind::Owned || object.is_fleeting,
            ..field.read(&object)
        }
    }

    fn chain(&mut self, it: &ChainExpression<'a>, ty: Type, otherwise: &'static str) -> Ex {
        let chain = self.in_chain(otherwise, |this| match &it.expression {
            ChainElement::CallExpression(call) => this.call(call).represented_as(ty),
            ChainElement::TSNonNullExpression(it) => {
                this.expression(&it.expression).represented_as(ty)
            }
            element => match element.as_member_expression() {
                Some(member) => {
                    let member = this.member(member);
                    member.represented_as(ty)
                }
                None => Ex::undefined().represented_as(ty),
            },
        });
        Ex { ty, ..chain }
    }

    fn in_chain(&mut self, otherwise: &'static str, lower: impl FnOnce(&mut Self) -> String) -> Ex {
        let id = self.id();
        let label = format!("'chain{id}");
        self.chains.push(Chain {
            label: label.clone(),
            otherwise,
        });
        let code = lower(self);
        self.chains.pop();
        Ex::value(format!("{label}: {{ {code} }}"))
    }

    fn member(&mut self, member: &oxc_ast::ast::MemberExpression<'a>) -> Ex {
        use oxc_ast::ast::MemberExpression;
        match member {
            MemberExpression::StaticMemberExpression(it) => {
                let node = it.node_id.get();
                if let Some(value) =
                    self.getter_call(node, &it.object, it.optional, &it.property.name)
                {
                    return value;
                }
                if let Some(field) = self.instance_field(&it.object, &it.property.name) {
                    return self.field_of(it.node_id.get(), &it.object, it.optional, field);
                }
                if let Some(value) = self.named_entry(it) {
                    return value;
                }
                if let Some(length) = self.list_length(it) {
                    return length;
                }
                if let Some(size) = self.collection_size(it) {
                    return size;
                }
                if let Some(length) = self.string_length(it) {
                    return length;
                }
                let object = self.object_of(&it.object, it.optional);
                let value = Ex::member(&object, &super::site(&it.property.name));
                self.caught_property(it, &object, &value).unwrap_or(value)
            }
            MemberExpression::ComputedMemberExpression(it) => {
                if let Some(element) = self.list_element(it) {
                    return element;
                }
                if let Some(element) = self.string_element(it) {
                    return element;
                }
                self.element(it, Type::Any)
            }
            MemberExpression::PrivateFieldExpression(it) => {
                let node = it.node_id.get();
                if let Some(value) = self.getter_call(node, &it.object, it.optional, &it.field.name)
                {
                    return value;
                }
                if let Some(field) =
                    self.instance_field(&it.object, &self.module.analysis.private_field(&it.field))
                {
                    return self.field_of(it.node_id.get(), &it.object, it.optional, field);
                }
                let object = self.object_of(&it.object, it.optional);
                let name = self.private_name(it.field.node_id.get());
                Ex::private_member(&object, &name)
            }
        }
    }

    /// `instance[name]`, which finds the field when the program runs.
    fn named_field(&mut self, it: &ComputedMemberExpression<'a>) -> Option<Ex> {
        if it.optional || !self.has_named_fields(&it.object, &it.expression) {
            return None;
        }
        let mut object = self.unfaced(&it.object)?;
        self.keep(&mut object, &[&it.expression]);
        let name = self.expression(&it.expression);
        Some(Ex::value(format!(
            "js::get_named({}, {})?",
            object.by_ref(),
            name.as_operand()
        )))
    }

    /// `name in instance`, which does so too.
    fn has_named_field(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        if it.operator != BinaryOperator::In || !self.has_named_fields(&it.right, &it.left) {
            return None;
        }
        let mut name = self.expression(&it.left);
        self.keep(&mut name, &[&it.right]);
        let object = self.unfaced(&it.right)?;
        Some(Ex::boolean(format!(
            "js::has_named({}, {})?",
            object.by_ref(),
            name.as_operand()
        )))
    }

    /// Whether an expression gives an instance with fields that `name` can name.
    fn has_named_fields(&self, object: &Expression<'a>, name: &Expression<'a>) -> bool {
        let analysis = &self.module.analysis;
        let Some(Type::Instance(of)) = analysis.structs.faced.get(&object.node_id()) else {
            return false;
        };
        let structure = &analysis.structs.all[of.of.0];
        let is_name = matches!(
            self.type_of(name),
            Type::String | Type::OptionalString | Type::Tag | Type::OptionalTag | Type::Any
        );
        matches!(structure.form, Form::Class | Form::Object)
            && structure.kept().is_none()
            && is_name
    }

    /// `object[property]` of a value, which is proven to be of type `ty`.
    fn element(&mut self, it: &ComputedMemberExpression<'a>, ty: Type) -> Ex {
        if let Some(value) = self.named_field(it) {
            return value.known(ty);
        }
        let mut object = self.object_of(&it.object, it.optional);
        self.keep(&mut object, &[&it.expression]);
        let is_quiet = self.is_quiet(&it.expression) && !self.assigns(&it.expression, None);
        let index = self.expression(&it.expression);
        let items = self.items(&it.object);
        Ex::element(&object, &index, items.as_ref(), ty, is_quiet)
    }

    fn super_property(&mut self, key: &str) -> Ex {
        let base = self.super_base();
        let this = self.this().by_ref();
        Ex::value(format!("js::get_super(&{base}, &{key}, {this})?"))
    }

    /// `super[property]`. Whether there is a `this` comes before the property, and what has the
    /// property is found before that becomes a key.
    fn super_element(&mut self, property: &Expression<'a>) -> Ex {
        let check = self.check_this();
        let value = self.expression(property);
        if check.is_empty() && value.is_pure {
            let key = format!("js::to_property_key({})?", value.as_operand());
            return self.super_property(&key);
        }
        let name = self.temporary("property");
        let found = self.super_property(&format!("js::to_property_key(&{name})?"));
        Ex::value(format!(
            "{{ {check} let {name} = {}; {} }}",
            value.owned(),
            found.code
        ))
    }

    /// Throws where a derived constructor hasn't called `super` yet; nothing elsewhere.
    pub(super) fn check_this(&mut self) -> String {
        let this = self.this().code;
        if this.ends_with('?') {
            format!("{this};")
        } else {
            String::new()
        }
    }

    /// `GetSuperBase`.
    pub(super) fn super_base(&self) -> String {
        if self.is_shared(Capture::HomeObject) {
            "js::super_base(&home_object.value())?".to_owned()
        } else {
            "js::super_base(&call.home_object())?".to_owned()
        }
    }

    /// The function and `this` value of a call, as a `js::Callee`.
    pub(super) fn callee(&mut self, callee: &Expression<'a>) -> String {
        match callee {
            Expression::StaticMemberExpression(it) => {
                if let Some(name) = ScopedName::of(it) {
                    return self.scoped_callee(&name);
                }
                if matches!(it.object, Expression::Super(_)) {
                    let key = format!("js::key!({})", quote(&it.property.name));
                    let function = self.super_property(&key).code;
                    return self.super_callee(&function);
                }
                if let Some(callee) = self.called_field(&it.object, &it.property.name) {
                    return callee;
                }
                let object = self.object_of(&it.object, it.optional).owned();
                let site = super::site(&it.property.name);
                format!("js::Callee::member({object}, {site})?")
            }
            Expression::ComputedMemberExpression(it) => {
                if matches!(it.object, Expression::Super(_)) {
                    let function = self.super_element(&it.expression).code;
                    return self.super_callee(&function);
                }
                let object = self.object_of(&it.object, it.optional).owned();
                let property = self.expression(&it.expression).as_operand();
                format!("js::Callee::element({object}, {property})?")
            }
            Expression::PrivateFieldExpression(it) => {
                let field = self.module.analysis.private_field(&it.field);
                if let Some(callee) = self.called_field(&it.object, &field) {
                    return callee;
                }
                let object = self.object_of(&it.object, it.optional).owned();
                let name = self.private_name(it.field.node_id.get());
                let base = self.temporary("object");
                format!(
                    "{{ let {base} = {object}; js::Callee {{ function: js::private_get(&{base}, {name})?, this: {base} }} }}"
                )
            }
            // `(a?.b)()` keeps `a` as `this`.
            Expression::ChainExpression(it) => {
                let nothing =
                    "js::Callee { function: js::Value::Undefined, this: js::Value::Undefined }";
                let member = match &it.expression {
                    ChainElement::StaticMemberExpression(member) => {
                        let object = |this: &mut Self| {
                            let object = this.object_of(&member.object, member.optional).owned();
                            format!(
                                "js::Callee::member({object}, {})?",
                                super::site(&member.property.name)
                            )
                        };
                        Some(self.in_chain(nothing, object))
                    }
                    ChainElement::ComputedMemberExpression(member) => {
                        let object = |this: &mut Self| {
                            let object = this.object_of(&member.object, member.optional).owned();
                            let property = this.expression(&member.expression).as_operand();
                            format!("js::Callee::element({object}, {property})?")
                        };
                        Some(self.in_chain(nothing, object))
                    }
                    _ => None,
                };
                if let Some(member) = member {
                    member.code
                } else {
                    let function = self.expression(callee).owned();
                    format!("js::Callee {{ function: {function}, this: js::Value::Undefined }}")
                }
            }
            callee => {
                let function = self.expression(callee).owned();
                format!("js::Callee {{ function: {function}, this: js::Value::Undefined }}")
            }
        }
    }

    fn super_callee(&mut self, function: &str) -> String {
        let this = self.this().owned();
        format!("js::Callee {{ function: {function}, this: {this} }}")
    }

    /// Whether this reads `arguments` where there is no object for it.
    fn reads_arguments(&self, node: NodeId) -> bool {
        self.module.analysis.argument_reads.contains(&node)
    }

    /// An element of a reference to arguments. `object` is code that makes their object.
    fn argument_at(&mut self, arguments: &str, index: &Expression<'a>, object: &str) -> Ex {
        let index = self.expression(index);
        Ex::value(if index.ty == Type::Number {
            let index = index.to_number();
            format!("js::argument_at({arguments}, {index}, || {object})?")
        } else {
            let index = index.by_ref();
            format!("js::argument_element({arguments}, {index}, || {object})?")
        })
    }

    /// `f.apply(…, arguments)` in a function that has no object for `arguments`, or the same with
    /// a rest parameter that has no array.
    fn apply_arguments(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let (method, [this, list]) = applied(it)?;
        let slice = self.slice(list);
        let (arguments, object) = if let Some(slice) = slice {
            let array = super::slice_array(&slice);
            (slice, array)
        } else if self.reads_arguments(it.node_id.get()) {
            ("call.arguments".to_owned(), self.arguments_object())
        } else {
            return None;
        };
        let source = quote(&self.describe(&it.callee));
        let function = self.expression(&method.object).owned();
        let this = self.expression(this).owned();
        let [function_name, method_name, this_name] =
            ["function", "method", "this_value"].map(|name| self.temporary(name));
        Some(Ex::value(format!(
            "{{ let {function_name} = {function};
                let {method_name} = js::Method::member(&{function_name}, js::site!(\"apply\"))?;
                let {this_name} = {this};
                {method_name}.apply(&{this_name}, {arguments}, || {object}, {source})? }}"
        )))
    }

    /// A direct `eval` with the scopes around it.
    fn direct_eval(
        &mut self,
        call: &CallExpression<'a>,
        scopes: &[oxc_ast::ast::Argument<'a>],
    ) -> Ex {
        if self.called(call.node_id.get()).is_some() {
            // It is a function of the program.
            return self.call(call);
        }
        let source = quote(&self.describe(&call.callee));
        let callee = self.callee(&call.callee);
        let arguments = self.list(&call.arguments);
        let scopes = self.list(scopes);
        let is_strict = !self.is_sloppy();
        Ex::value(format!(
            "js::evaluate_in_scopes(&{callee}, &{arguments}, {source}, {is_strict}, &{scopes})?"
        ))
    }

    pub(super) fn call(&mut self, it: &CallExpression<'a>) -> Ex {
        if let Some(made) = self.made_promise(it).or_else(|| self.derived_promise(it)) {
            return made;
        }
        let made = self.plain_call(it);
        match self.module.analysis.structs.promises.get(&it.node_id.get()) {
            Some(kind) => self.promise(&made, *kind),
            None => made,
        }
    }

    fn plain_call(&mut self, it: &CallExpression<'a>) -> Ex {
        if let Some(call) = self.apply_arguments(it) {
            return call;
        }
        if let Some(call) = ScriptCall::of(it) {
            return self.script_call(&call);
        }
        if let Some(object) = with_object(it) {
            let object = self.expression(object).by_ref();
            return Ex::value(format!("js::Value::Object(js::to_object({object})?)"));
        }
        if direct_evals::makes_scope(it) {
            return Ex::value("js::Value::Object(js::Object::create(None))".to_owned());
        }
        if let Some((call, scopes)) = direct_evals::parts(it) {
            return self.direct_eval(call, scopes);
        }
        if matches!(it.callee, Expression::Super(_)) {
            if let Some(call) = self.parent_call(it) {
                return call;
            }
            return self.super_call(it);
        }
        if let Some(function) = self.module.analysis.math_call(&self.module.scoping, it) {
            return self.math_call(function, it);
        }
        if let Some(read) = self.module.analysis.view_read(&self.module.scoping, it) {
            return self.view_read(read, it);
        }
        if let Some(write) = self.view_write(it) {
            return write;
        }
        let spread = self.module.analysis.math_spread(&self.module.scoping, it);
        if let Some((MathFunction::List(name), list)) = spread {
            let lowered = self.expression(list);
            let list = self.spread_list(list, &lowered);
            return Ex::number(format!("js::math::{name}(&{list}.numbers())")).simple();
        }
        if let Some(assigned) = self.assigned(it) {
            return assigned;
        }
        if let Some(list) = self.list_from(it) {
            return list;
        }
        if let Some(array) = self.array_of_generated(it) {
            return array;
        }
        if let Some(test) = self.array_test(it) {
            return test;
        }
        if let Some(call) = self.dispatched_call(it) {
            return call;
        }
        if let Some(call) = self.direct_call(it) {
            return call;
        }
        if let Some(call) = self.list_call(it) {
            return call;
        }
        if let Some(call) = self.map_call(it, false) {
            return call;
        }
        if let Some(first) = self.first_item(it) {
            return first;
        }
        if let Some(list) = self.items_list(it) {
            return list;
        }
        if let Some(list) = self.split(it) {
            return list;
        }
        if let Some(record) = self.bare_record(it).or_else(|| self.record_from(it)) {
            return record;
        }
        if let Some(list) = self.matched(it) {
            return list;
        }
        if let Some(test) = self.own_test(it) {
            return test;
        }
        if let Some(value) = self.parse(it) {
            return value;
        }
        if let Some(text) = self.stringify(it) {
            return text;
        }
        if let Some(copy) = self.clone_value(it) {
            return copy;
        }
        if let Some(kind) = self.object_tag(it) {
            return kind;
        }
        if let Some(call) = self.string_call(it) {
            return call;
        }
        if let Some(call) = self.pattern_replace(it) {
            return call;
        }
        if let Some((number, digits)) = self.module.analysis.to_fixed(&self.module.scoping, it) {
            let operands = self.operands(&[number, digits]);
            return Ex::string(format!(
                "js::to_fixed({}, {})?",
                operands[0].to_number(),
                operands[1].to_number()
            ));
        }
        if let Some((number, radix)) = self.module.analysis.to_radix(&self.module.scoping, it) {
            let number = self.expression(number).to_number();
            if radix == 10 {
                return Ex::number_text(&number);
            }
            return Ex::string(format!("js::number_to_radix({number}, {radix})"));
        }
        if let Some(call) = self.bigint_call(it) {
            return call;
        }
        if let Some(call) = self.date_call(it) {
            return call;
        }
        if let Some(call) = self.global_call(it) {
            return call;
        }
        if let Some(call) = self.pattern_test(it) {
            return call;
        }
        if let Some(call) = self.built_in(it) {
            return call;
        }
        if let Some(call) = self.pattern_test_in(it) {
            return call;
        }
        if let Some(call) = self.print(it) {
            return call;
        }
        if let Some(call) = self.function_call(it) {
            return call;
        }
        let source = quote(&self.describe(&it.callee));
        let has_this = matches!(
            it.callee,
            Expression::StaticMemberExpression(_)
                | Expression::ComputedMemberExpression(_)
                | Expression::PrivateFieldExpression(_)
                | Expression::ChainExpression(_)
        );
        if !has_this && !it.optional {
            let mut function = self.expression(&it.callee);
            let expressions: Vec<&Expression<'a>> =
                it.arguments.iter().map(argument_expression).collect();
            self.keep(&mut function, &expressions);
            let arguments = self.arguments(&it.arguments);
            if let Expression::Identifier(id) = &it.callee
                && let Some(symbol) = self.symbol(id)
                && self.module.analysis.on_stack.parameters.contains(&symbol)
            {
                let name = self.name(Capture::Symbol(symbol));
                return Ex::value(format!("{name}.call_passed({arguments}, {source})?"));
            }
            return Ex::value(format!(
                "js::call_function({}, {arguments}, {source})?",
                function.by_ref()
            ));
        }
        if let Some(call) = self.push_call(it) {
            return call;
        }
        if let Some(call) = self.pop_call(it) {
            return call;
        }
        if let Some(call) = self.visiting_call(it) {
            return call;
        }
        if let Some(call) = self.later_call(it) {
            return call;
        }
        if !it.optional
            && let Some(method) = self.called_method(it)
        {
            if let Some(view_method) = view_method(it)
                && view_method.starts_with("get")
                && let [index, little_endian] = it.arguments.as_slice()
            {
                let expressions = [index, little_endian].map(argument_expression);
                let types = expressions.map(|expression| self.type_of(expression));
                if types == [Type::Number, Type::Boolean] {
                    let operands = self.operands(&expressions);
                    let (index, little_endian) = (operands[0].to_number(), operands[1].condition());
                    return Ex::value(format!(
                        "{method}.{view_method}_at({index}, {little_endian}, {source})?"
                    ));
                }
            }
            if let [name] = it.arguments.as_slice()
                && let Some(name) = name.as_expression()
                && let Expression::StaticMemberExpression(callee) = &it.callee
                && callee.property.name == "hasOwnProperty"
                && self.is_out_of_reach(name)
                && let Some(member) = method.strip_prefix("js::Method::member(")
                && let Some(member) = member.strip_suffix(")?")
            {
                let name = self.expression(name).as_operand();
                return Ex::value(format!(
                    "js::call_has_own_property({member}, {name}, &{source})?"
                ));
            }
            let arguments = self.arguments(&it.arguments);
            let is_call = matches!(&it.callee, Expression::StaticMemberExpression(member)
                if member.property.name == "call");
            let common = common_method(it)
                .filter(|(of, _)| method.contains(of))
                .map(|(_, call)| call);
            let own = common.or_else(|| view_method(it));
            let call = own.unwrap_or(if is_call { "call_as" } else { "call" });
            let is_quiet = it.arguments.iter().all(|it| {
                it.as_expression()
                    .is_some_and(|it| self.can_come_first(it, &arguments))
            });
            if is_quiet
                && call == "call"
                && let Some(member) = method.strip_prefix("js::Method::member(")
                && let Some(member) = member.strip_suffix(")?")
            {
                return Ex::value(format!(
                    "js::call_method({member}, {arguments}, &{source})?"
                ));
            }
            return Ex::value(format!("{method}.{call}({arguments}, {source})?"));
        }
        let mut callee = self.callee(&it.callee);
        if it.optional {
            let name = self.temporary("callee");
            let stop = self.stop_chain();
            callee = format!(
                "{{ let {name} = {callee}; if {name}.function.is_nullish() {{ {stop} }} {name} }}"
            );
        }
        let arguments = self.arguments(&it.arguments);
        Ex::value(format!(
            "js::evaluate_call(&{callee}, {arguments}, {source})?"
        ))
    }

    /// A call such as `view.setInt32(…)` of a `DataView` with a Number.
    fn view_write(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let set = view_method(it)?;
        let element = set.strip_prefix("set_")?;
        let analysis = &self.module.analysis;
        let view = analysis.type_of(&self.module.scoping, &member.object);
        if it.optional || member.optional || view != Type::BuiltIn(BuiltInClass::DataView) {
            return None;
        }
        let expressions: Vec<&Expression<'a>> =
            it.arguments.iter().map(argument_expression).collect();
        let types: Vec<Type> = expressions.iter().map(|it| self.type_of(it)).collect();
        // Finding the method comes before the arguments, and may throw.
        let is_plain = matches!(
            types[..],
            [Type::Number, Type::Number] | [Type::Number, Type::Number, Type::Boolean]
        ) && expressions
            .iter()
            .all(|it| matches!(it, Expression::BooleanLiteral(_)) || self.is_quiet(it));
        if !is_plain {
            return None;
        }
        let source = quote(&self.describe(&it.callee));
        let operands = self.operands(&expressions);
        let number = |operand: &Ex| {
            if operand.is_whole() {
                operand.to_whole()
            } else {
                operand.to_number()
            }
        };
        let little_endian = operands
            .get(2)
            .map_or_else(|| "false".to_owned(), Ex::condition);
        let view = self.expression(&member.object).by_ref();
        Some(Ex::value(format!(
            "js::view_write!({} of {view}, {}, {}, {little_endian}, {}, {set}, {}, {source})?",
            operands.len(),
            number(&operands[0]),
            number(&operands[1]),
            view_number(element),
            quote(&member.property.name)
        )))
    }

    /// A call such as `view.getInt32(…)` that gives a Rust number.
    fn view_read(&mut self, read: ViewRead, it: &CallExpression<'a>) -> Ex {
        let source = quote(&self.describe(&it.callee));
        let expressions: Vec<&Expression<'a>> =
            it.arguments.iter().map(argument_expression).collect();
        let types: Vec<Type> = expressions.iter().map(|it| self.type_of(it)).collect();
        // Finding the method comes before the arguments, and may throw.
        let is_quiet = expressions
            .iter()
            .all(|it| matches!(it, Expression::BooleanLiteral(_)) || self.is_quiet(it));
        let is_read = matches!(types[..], [Type::Number] | [Type::Number, Type::Boolean]);
        let code = if is_read && is_quiet {
            let operands = self.operands(&expressions);
            let index = if operands[0].is_whole() {
                operands[0].to_whole()
            } else {
                operands[0].to_number()
            };
            let little_endian = operands
                .get(1)
                .map_or_else(|| "false".to_owned(), Ex::condition);
            let Expression::StaticMemberExpression(member) = &it.callee else {
                unreachable!("reads have a name");
            };
            let view = self.expression(&member.object).by_ref();
            let element = &read.method["read_".len()..];
            let number = view_number(element);
            let bytes = self.view_bytes(&member.object);
            let bytes = bytes.map(|it| format!("{it} of ")).unwrap_or_default();
            format!(
                "js::view_read!({bytes}{view}, {index}, {little_endian}, {number}, {}, {}, {source})?",
                read.method,
                quote(&member.property.name)
            )
        } else {
            let method = self.called_method(it).expect("calls a method");
            let arguments = self.arguments(&it.arguments);
            let get = view_method(it).expect("the same names");
            format!(
                "js::view_number::<{}>(&{method}.{get}({arguments}, {source})?)?",
                read.returns
            )
        };
        match read.returns {
            "i32" => Ex::integer(Integer::Signed(code)),
            "u32" => Ex::integer(Integer::Unsigned(code)),
            _ => Ex::number(code),
        }
    }

    /// A call of a method of `console` that prints instances, which gets copies of them.
    fn print(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let console = print_console(it)?;
        let arguments = it
            .arguments
            .iter()
            .map(oxc_ast::ast::Argument::as_expression);
        let arguments: Vec<&Expression<'a>> = arguments.collect::<Option<_>>()?;
        let types = &self.module.analysis.structs.types;
        let has_instance = arguments.iter().any(|it| types.contains_key(&it.node_id()));
        if !has_instance || self.symbol(console).is_some() {
            return None;
        }
        let source = quote(&self.describe(&it.callee));
        let method = self.called_method(it)?;
        let copies = self.temporary("copies");
        let operands = self.operands(&arguments).into_iter().map(|operand| {
            let Type::Instance(ty) = operand.ty else {
                return operand.owned();
            };
            let nullable = InstanceType {
                is_nullable: true,
                ..ty
            };
            format!("{copies}.copy(&{})", operand.as_instance(nullable))
        });
        let operands = operands.collect::<Vec<_>>().join(", ");
        Some(Ex::value(format!(
            "{method}.call(&{{ let mut {copies} = js::Copies::default(); let values = [{operands}]; {copies}.finish(values) }}, {source})?"
        )))
    }

    /// The value of another module's variable that `it` reads from a namespace object.
    fn exported_value(&self, it: &oxc_ast::ast::StaticMemberExpression<'a>) -> Option<String> {
        let is_cyclic = |place: usize| self.cyclic.contains(&self.graph.0[place].id);
        let (home, symbol) = namespace_member(self.graph, self.place, is_cyclic, it)?;
        let analysis = &self.graph.0[home].analysis;
        let variable = analysis.variables.get(&symbol)?;
        if variable.storage != Storage::Static || variable.ty.structure().is_some() {
            return None;
        }
        let binding = analysis.statics.get(&Capture::Symbol(symbol))?;
        Some(format!("{}.value()", self.item(home, binding)))
    }

    /// Whether an argument, lowered to `code`, could as well be evaluated before the method it is
    /// given to is looked up.
    fn can_come_first(&self, argument: &Expression<'a>, code: &str) -> bool {
        // Whatever runs code of the program can throw. Making a function does neither.
        self.is_out_of_reach(argument) && (argument.is_function() || !code.contains('?'))
    }

    /// `object.push(value)`, where the object is an array more often than not.
    fn push_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let [argument] = it.arguments.as_slice() else {
            return None;
        };
        let argument = argument.as_expression()?;
        let is_super = matches!(member.object, Expression::Super(_));
        if it.optional || is_super || member.property.name != "push" {
            return None;
        }
        let source = quote(&self.describe(&it.callee));
        let mut object = self.object_of(&member.object, member.optional);
        self.keep(&mut object, &[argument]);
        let object = object.by_ref();
        let value = self.iterable(argument, false).owned();
        let site = super::site("push");
        if self.can_come_first(argument, &value) {
            return Some(Ex::value(format!(
                "js::push({object}, {site}, {value}, &{source})?"
            )));
        }
        Some(Ex::value(format!(
            "js::Push::of({object}, {site})?.call({value}, {source})?"
        )))
    }

    /// `object.pop()`, where the object is an array more often than not.
    fn pop_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let is_super = matches!(member.object, Expression::Super(_));
        let is_pop = member.property.name == "pop" && it.arguments.is_empty();
        if it.optional || is_super || !is_pop {
            return None;
        }
        let source = quote(&self.describe(&it.callee));
        let object = self.object_of(&member.object, member.optional).by_ref();
        let site = super::site("pop");
        Some(Ex::value(format!("js::pop({object}, {site}, {source})?")))
    }

    /// `object.map((item) => …)` and the like. The function only needs an object if the method isn't
    /// the language's own.
    fn visiting_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let (function, initial) = match it.arguments.as_slice() {
            [function] => (function.as_expression()?, None),
            [function, initial] => (function.as_expression()?, Some(initial.as_expression()?)),
            _ => return None,
        };
        let is_super = matches!(member.object, Expression::Super(_));
        let method = visiting_method(&member.property.name, initial.is_some())?;
        if it.optional || is_super || !self.can_visit(function) {
            return None;
        }
        let source = quote(&self.describe(&it.callee));
        let mut object = self.object_of(&member.object, member.optional);
        let arguments: Vec<_> = std::iter::once(function).chain(initial).collect();
        self.keep(&mut object, &arguments);
        let object = object.by_ref();
        let visitor = self.visitor(function);
        let initial = initial.map(|it| self.expression(it).owned());
        let site = super::site(&member.property.name);
        let visitor = match visitor {
            Ok(visitor) => visitor,
            Err(function) => {
                let initial = initial.map(|it| format!(", {it}")).unwrap_or_default();
                return Some(Ex::value(format!(
                    "js::Method::member({object}, {site})?.call(&[js::Value::Object({function}){initial}], {source})?"
                )));
            }
        };
        let initial = match (method, initial) {
            (_, Some(initial)) => format!("Some({initial}), "),
            ("reduce" | "reduce_right", None) => "None, ".to_owned(),
            _ => String::new(),
        };
        Some(Ex::value(format!(
            "js::Visited::of({object}, {site})?.{method}(&{visitor}, {initial}{source})?"
        )))
    }

    /// `promise.then((value) => …)`, `catch` or `finally`. The function only needs an object if the
    /// method isn't that of promises.
    fn later_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let name @ ("then" | "catch" | "finally") = member.property.name.as_str() else {
            return None;
        };
        let [function] = it.arguments.as_slice() else {
            return None;
        };
        let function = function.as_expression()?;
        let is_super = matches!(member.object, Expression::Super(_));
        if it.optional || is_super || !self.can_visit(function) {
            return None;
        }
        let source = quote(&self.describe(&it.callee));
        let mut object = self.object_of(&member.object, member.optional);
        self.keep(&mut object, &[function]);
        let object = object.by_ref();
        let site = super::site(name);
        let method = format!("js::Method::member({object}, {site})?");
        Some(Ex::value(match self.later(function) {
            Ok(later) => format!("{method}.{name}({later}, {source})?"),
            Err(function) => {
                format!("{method}.call(&[js::Value::Object({function})], {source})?")
            }
        }))
    }

    /// The function of a method call, as a `js::Method`.
    fn called_method(&mut self, it: &CallExpression<'a>) -> Option<String> {
        let arguments: Vec<&Expression<'a>> =
            it.arguments.iter().map(argument_expression).collect();
        match &it.callee {
            Expression::StaticMemberExpression(member)
                if !matches!(member.object, Expression::Super(_))
                    && ScopedName::of(member).is_none() =>
            {
                let mut object = self.object_of(&member.object, member.optional);
                self.keep(&mut object, &arguments);
                if let Some(value) = self.exported_value(member) {
                    return Some(format!("js::Method::of({value}, {})", object.by_ref()));
                }
                let site = super::site(&member.property.name);
                let member = if let Some((of, _)) = common_method(it) {
                    of
                } else if view_method(it).is_some() {
                    "ViewMethod::member"
                } else {
                    "Method::member"
                };
                Some(format!("js::{member}({}, {site})?", object.by_ref()))
            }
            Expression::ComputedMemberExpression(member)
                if !matches!(member.object, Expression::Super(_)) =>
            {
                let mut object = self.object_of(&member.object, member.optional);
                let mut later = vec![&member.expression];
                later.extend(arguments);
                self.keep(&mut object, &later);
                let property = self.expression(&member.expression).as_operand();
                Some(format!(
                    "js::Method::element({}, {property})?",
                    object.by_ref()
                ))
            }
            _ => None,
        }
    }

    /// What a call passes, as a `&[js::Value]`.
    fn arguments(&mut self, arguments: &[oxc_ast::ast::Argument<'a>]) -> String {
        if let [argument] = arguments
            && let Some(expression) = argument.as_expression()
        {
            let value = self.iterable(expression, false);
            return if value.boxed.is_none()
                && value.ty == Type::Any
                && matches!(value.kind, Kind::Variable(_) | Kind::Reference)
            {
                format!("js::only({})", value.by_ref())
            } else if value.is_made() {
                format!("js::only({})", value.passing())
            } else {
                format!("&[{}]", value.owned())
            };
        }
        self.lent(arguments)
            .unwrap_or_else(|| format!("&{}", self.list(arguments)))
    }

    /// Arguments that are only lent to the function: a call needn't count references to what
    /// variables here hold anyway.
    fn lent(&mut self, arguments: &[oxc_ast::ast::Argument<'a>]) -> Option<String> {
        let expressions: Option<Vec<&Expression<'a>>> = arguments
            .iter()
            .map(oxc_ast::ast::Argument::as_expression)
            .collect();
        let expressions = expressions?;
        let is_variable = |this: &Self, it: &Expression<'a>| match it.without_parentheses() {
            Expression::Identifier(id) => {
                this.symbol(id).is_some() && this.type_of(it) == Type::Any
            }
            Expression::ThisExpression(_) => true,
            _ => false,
        };
        if !expressions.iter().any(|it| is_variable(self, it)) {
            return None;
        }
        let mut values: Vec<Ex> = expressions
            .iter()
            .map(|it| self.iterable(it, false))
            .collect();
        for (index, value) in values.iter_mut().enumerate() {
            self.keep(value, &expressions[index + 1..]);
        }
        let values = values.iter().map(|value| {
            if value.ty.structure().is_some() {
                format!("&{}", value.owned())
            } else {
                value.passing()
            }
        });
        let values = values.collect::<Vec<_>>().join(", ");
        Some(format!("&js::Lent::new([{values}])"))
    }

    /// A call of a Rust function.
    fn direct_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let analysis = &self.module.analysis;
        let (place, function) = self.called(it.node_id.get())?;
        let receiver = match &it.callee {
            Expression::StaticMemberExpression(member) if function.is_method() => Some((
                &member.object,
                member.optional,
                member.property.name.as_str(),
            )),
            // V8 finds private methods by a property called like the class.
            Expression::PrivateFieldExpression(member) => {
                Some((&member.object, member.optional, function.class_name()))
            }
            // Only the methods of structs that a symbol names are called directly.
            Expression::ComputedMemberExpression(member) => {
                Some((&member.object, member.optional, function.symbol_name()))
            }
            _ => None,
        };
        let expressions = argument_expressions(&it.arguments);
        let mut arguments = Vec::new();
        if let Some((of, is_optional, key)) = receiver {
            let is_super = matches!(of, Expression::Super(_));
            let mut object = if is_super {
                self.this()
            } else {
                self.object_of(of, is_optional)
            };
            self.keep(&mut object, &expressions);
            let instance =
                matches!(object.ty, Type::Instance(_)).then(|| structs::receiver(&object, key));
            let object = object.by_ref();
            let is_object = analysis.known.is_object(of.node_id());
            arguments.push(if let Some(instance) = instance {
                instance
            } else if is_super || is_object {
                object
            } else {
                let site = super::site(key);
                format!("js::receiver({object}, {site})?")
            });
        }
        arguments.extend(self.passed_captures(place));
        let operands = self.passed_operands(&it.arguments);
        arguments.extend(self.all_passed(place.0, function, &operands));
        let name = self.item(place.0, &self.names.direct[place.0][&place.1]);
        let mut result = self.called_result(it.node_id.get(), place, function, &name, &arguments);
        if let Some(writer) = self.names.writers[place.0].get(&place.1) {
            let name = self.item(place.0, &writer.name);
            arguments.push("joined_text".to_owned());
            result.written = Some(format!("{name}({})?", arguments.join(", ")).into());
        }
        Some(match self.dead_zone(place.0, function) {
            Some(check) => Ex {
                code: format!("{{ {check} {} }}", result.code),
                written: result.written.map(|it| format!("{check} {it}").into()),
                ..result
            },
            None => result,
        })
    }

    /// Code that throws if the constant that holds a function has no value yet, where that is
    /// possible.
    fn dead_zone(&self, place: usize, function: &Direct) -> Option<String> {
        let symbol = function.constant()?;
        let home = &self.graph.0[place];
        let binding = if place != self.place {
            // Modules that the other one doesn't import run after it.
            let is_early = [self.module.id, home.id]
                .iter()
                .all(|it| self.cyclic.contains(it));
            let binding = is_early.then(|| &home.analysis.statics[&Capture::Symbol(symbol)])?;
            self.item(place, binding)
        } else if self.variable(symbol)?.is_checked {
            self.name(Capture::Symbol(symbol))
        } else {
            return None;
        };
        let name = quote(untyped_name(home.scoping.symbol_name(symbol)));
        Some(format!("{binding}.check({name})?;"))
    }

    fn super_call(&mut self, it: &CallExpression<'a>) -> Ex {
        let arguments = self.list(&it.arguments);
        let function = if self.is_shared(Capture::ActiveFunction) {
            "active_function.value()"
        } else {
            "call.function.into()"
        };
        let new_target = if self.is_shared(Capture::NewTarget) {
            "new_target.value()"
        } else {
            "call.new_target()"
        };
        Ex::value(format!(
            "js::evaluate_super_call(&{function}, &js::super_constructor(&{function})?, &{arguments}, &{new_target}, &this)?"
        ))
    }

    fn math_call(&mut self, function: MathFunction, it: &CallExpression<'a>) -> Ex {
        if let Some(quotient) = self.whole_quotient(it) {
            return quotient;
        }
        let expressions: Vec<&Expression<'a>> = it
            .arguments
            .iter()
            .map(oxc_ast::ast::Argument::to_expression)
            .collect();
        // Converting the others calls nothing.
        let all_numbers = expressions.iter().all(|expression| {
            matches!(
                self.type_of(expression),
                Type::Number | Type::OptionalNumber | Type::Boolean
            )
        });
        let operands = self.operands(&expressions);
        // Arguments are all evaluated before the first is converted.
        let mut code = String::new();
        let numbers: Vec<Ex> = if all_numbers || operands.len() == 1 {
            let numbers = operands.into_iter().map(|operand| match operand.ty {
                Type::Number => operand,
                _ => Ex::number(operand.to_number()),
            });
            numbers.collect()
        } else {
            code.push_str("{ ");
            let names: Vec<String> = (0..operands.len())
                .map(|index| self.temporary(&format!("argument_{index}")))
                .collect();
            let named = names.iter().zip(operands);
            named
                .map(|(name, operand)| {
                    if matches!(operand.integer, Some(Integer::Literal(_))) {
                        return operand;
                    }
                    if operand.ty == Type::Number {
                        let _ = write!(code, "let {name} = {};", operand.code);
                        return Ex::number(name.clone());
                    }
                    let _ = write!(code, "let {name} = {};", operand.owned());
                    Ex::number(format!("js::to_number(&{name})?"))
                })
                .collect()
        };
        if code.is_empty()
            && let Some(result) = self.whole_math(function, it, &numbers)
        {
            return result;
        }
        let arguments: Vec<&str> = numbers.iter().map(|it| it.code.as_str()).collect();
        let result = match function {
            MathFunction::Function("clz32") => {
                format!("f64::from({}.leading_zeros())", numbers[0].to_uint32())
            }
            MathFunction::Function2("imul") => {
                let (a, b) = (numbers[0].to_int32(), numbers[1].to_int32());
                let product = Ex::integer(Integer::Signed(format!("{a}.wrapping_mul({b})")));
                if code.is_empty() {
                    return product;
                }
                product.code
            }
            MathFunction::Function2("pow") => {
                format!("js::number_exponentiate({})", arguments.join(", "))
            }
            MathFunction::Function(name) | MathFunction::Function2(name) => {
                format!("js::math::{name}({})", arguments.join(", "))
            }
            MathFunction::List(name) => format!("js::math::{name}(&[{}])", arguments.join(", ")),
            MathFunction::Random => "js::random()".to_owned(),
        };
        if !code.is_empty() {
            code.push_str(&result);
            code.push_str(" }");
            return Ex::number(code);
        }
        Ex::number(result).simple()
    }

    /// `new` of a class whose constructor is a Rust function.
    fn direct_new(&mut self, it: &NewExpression<'a>) -> Option<Ex> {
        let (id, function) = self.module.analysis.direct_new(it)?;
        let name = self.new_names.get(&id)?.clone();
        let expressions: Vec<&Expression<'a>> = it
            .arguments
            .iter()
            .filter_map(oxc_ast::ast::Argument::as_expression)
            .collect();
        let mut class = self.expression(&it.callee);
        self.keep(&mut class, &expressions);
        let mut arguments = vec![class.by_ref()];
        let operands = self.operands(&expressions);
        arguments.extend(self.all_passed(self.place, function, &operands));
        Some(Ex::value(format!(
            "self::{name}({})?",
            arguments.join(", ")
        )))
    }

    /// Code for what `new` or `super(…)` passes to the constructor it calls directly, if any.
    pub(super) fn constructor_arguments(
        &mut self,
        call: NodeId,
        class: Option<(StructId, usize)>,
        arguments: &[oxc_ast::ast::Argument<'a>],
    ) -> Vec<String> {
        if self.called(call).is_none()
            && let Some((of, class)) = class
            && self.structure(of).0.is_kept_class(class)
        {
            return self.given_collection(of, arguments).into_iter().collect();
        }
        let operands = self.passed_operands(arguments);
        let Some((place, function)) = self.called(call) else {
            if class.is_some_and(|(of, class)| self.structure(of).0.is_error_class(class)) {
                let (message, options) = Self::error_arguments(&operands);
                return vec![message, options];
            }
            if class.is_some_and(|(of, class)| self.structure(of).0.is_emitter_class(class)) {
                let options = operands.into_iter().next().unwrap_or_else(Ex::undefined);
                return vec![options.owned()];
            }
            return Vec::new();
        };
        self.all_passed(place.0, function, &operands)
    }

    /// `new` of a class that is a struct.
    fn new_instance(&mut self, it: &NewExpression<'a>, ty: InstanceType) -> Ex {
        let made = self.module.analysis.structs.made.get(&it.node_id.get());
        let class = made.map(|class| (ty.of, *class));
        let arguments = self.constructor_arguments(it.node_id.get(), class, &it.arguments);
        let new = match made {
            Some(class) => self.class_maker(ty.of, *class),
            None => self.maker(ty.of),
        };
        let new = format!("{new}({})?", arguments.join(", "));
        let class = made.copied().unwrap_or(0);
        // There is an instance where `this` is one, so the class is declared.
        let has_instance = self
            .receiver_of(self.frame)
            .is_some_and(|it| it.of == ty.of)
            && self.structure(ty.of).0.classes.len() == 1;
        match self.check_declared(ty.of, class).filter(|_| !has_instance) {
            Some(check) => Ex::instance(format!("{{ {check} {new} }}"), ty),
            None => Ex::instance(new, ty),
        }
    }

    /// `new` of a value that can only be one of the classes of a struct.
    fn new_of_value(&mut self, it: &NewExpression<'a>, claim: &Claim, ty: InstanceType) -> Ex {
        let source = quote(&self.describe(&it.callee));
        let mut constructor = self.expression(&it.callee);
        self.keep(&mut constructor, &argument_expressions(&it.arguments));
        let constructor = constructor.by_ref();
        let structure = &self.module.analysis.structs.all[claim.of.0];
        let of = self.type_name(claim.of);
        let is_own = match &claim.classes {
            Some(classes) => format!("|it| matches!(it.class, {})", numbers(classes)),
            None => "|_| true".to_owned(),
        };
        let class_name = quote(&structure.name);
        let known =
            |value: &str| format!("js::known_instance::<{of}>(&{value}, {class_name}, {is_own})?");
        if it.arguments.iter().any(oxc_ast::ast::Argument::is_spread) {
            let arguments = self.arguments(&it.arguments);
            let value = format!("js::evaluate_new({constructor}, {arguments}, {source})?");
            return Ex::instance(known(&value), ty);
        }
        let operands = self.passed_operands(&it.arguments);
        let callee = self.temporary("constructor");
        let (mut values, mut names) = (constructor, callee.clone());
        let mut passed = Vec::new();
        for (index, operand) in operands.iter().enumerate() {
            let argument = self.temporary(&format!("argument_{index}"));
            let _ = write!(values, ", {}", operand.represented_as(operand.ty));
            let _ = write!(names, ", {argument}");
            passed.push(Ex {
                ty: operand.ty,
                ..Ex::value(argument)
            });
        }
        let mut code = format!("match ({values}) {{ ({names}) => ");
        for (number, class) in structure.classes.iter().enumerate() {
            let is_other = |classes: &Vec<usize>| !classes.contains(&number);
            if !class.is_value || claim.classes.as_ref().is_some_and(is_other) {
                continue;
            }
            let arguments = class.runs.and_then(|(place, function)| {
                let direct = self.graph.0[place].analysis.direct.get(&function)?;
                Some(self.all_passed(place, direct, &passed).join(", "))
            });
            let _ = write!(
                code,
                "if {}.with(|it| it.is_class({callee})) {{ {}({})? }} else ",
                self.objects(claim.of, number),
                self.class_maker(claim.of, number),
                arguments.unwrap_or_default()
            );
        }
        let arguments: Vec<String> = passed.into_iter().map(|it| it.handed().owned()).collect();
        let value = format!(
            "js::evaluate_new({callee}, &[{}], {source})?",
            arguments.join(", ")
        );
        let _ = write!(code, "{{ {} }} }}", known(&value));
        Ex::instance(code, ty)
    }

    fn new_expression(&mut self, it: &NewExpression<'a>) -> Ex {
        if let Some(ty) = self.module.analysis.structs.own(it.node_id.get()) {
            if let Some(list) = self.new_list(it) {
                return list;
            }
            if let Some(collection) = self.new_collection(it) {
                return collection;
            }
            if let Some(promise) = self.new_promise(it) {
                return promise;
            }
            return self.new_instance(it, ty);
        }
        if let Some(new) = self.direct_new(it) {
            return new;
        }
        if let Some(date) = self.new_date(it) {
            return date;
        }
        if let Some(promise) = self.new_promise(it) {
            return promise;
        }
        let source = quote(&self.describe(&it.callee));
        let mut constructor = self.expression(&it.callee);
        self.keep(&mut constructor, &argument_expressions(&it.arguments));
        let constructor = constructor.by_ref();
        let arguments = self.arguments(&it.arguments);
        Ex::value(format!(
            "js::evaluate_new({constructor}, {arguments}, {source})?"
        ))
    }

    fn array(&mut self, it: &ArrayExpression<'a>) -> Ex {
        if let Some(list) = self.list_literal(it) {
            return list;
        }
        if let Some(list) = self.copied_list(it) {
            let value = self.expression(list);
            if value.ty != Type::Any {
                return value;
            }
            return Ex::value(format!("js::declared_list({})?", value.owned()));
        }
        if let Some(values) = self.constants(it) {
            return Ex::value(format!(
                "js::Value::Object(js::create_array_from_list({values}))"
            ));
        }
        let has_spread = it
            .elements
            .iter()
            .any(|element| matches!(element, ArrayExpressionElement::SpreadElement(_)));
        let has_hole = it
            .elements
            .iter()
            .any(|element| matches!(element, ArrayExpressionElement::Elision(_)));
        if !has_spread && !has_hole {
            let elements: Vec<String> = it
                .elements
                .iter()
                .filter_map(ArrayExpressionElement::as_expression)
                .map(|element| self.expression(element).owned())
                .collect();
            return Ex::value(format!(
                "js::Value::Object(js::create_array_from_list([{}]))",
                elements.join(", ")
            ));
        }
        let list = self.temporary("list");
        let mut code = format!("{{ let mut {list} = ::std::vec::Vec::new();");
        for (index, element) in it.elements.iter().enumerate() {
            let _ = match element {
                ArrayExpressionElement::SpreadElement(spread)
                    if let Some(slice) = self.slice(&spread.argument) =>
                {
                    let map = if has_hole { ".map(Some)" } else { "" };
                    write!(code, "{list}.extend({slice}.iter().cloned(){map});")
                }
                ArrayExpressionElement::SpreadElement(spread) => {
                    let map = if has_hole {
                        ".into_iter().map(Some)"
                    } else {
                        ""
                    };
                    if let Some(values) = self.given_items(&spread.argument) {
                        write!(code, "{list}.extend({values}{map});")
                    } else if let Some(values) = self.generated(&spread.argument) {
                        write!(code, "{list}.extend({values}{map});")
                    } else {
                        let iterable = self.iterable(&spread.argument, false).by_ref();
                        let name = quote(&self.describe(&spread.argument));
                        if has_hole {
                            write!(
                                code,
                                "{list}.extend(js::iterable_to_list({iterable}, {name})?{map});"
                            )
                        } else {
                            let more = (it.elements[index + 1..].iter())
                                .filter(|it| {
                                    !matches!(it, ArrayExpressionElement::SpreadElement(_))
                                })
                                .count();
                            write!(
                                code,
                                "js::add_iterable(&mut {list}, {iterable}, {name}, {more})?;"
                            )
                        }
                    }
                }
                ArrayExpressionElement::Elision(_) => write!(code, "{list}.push(None);"),
                element => {
                    let value = self.expression(element.to_expression()).owned();
                    if has_hole {
                        write!(code, "{list}.push(Some({value}));")
                    } else {
                        write!(code, "{list}.push({value});")
                    }
                }
            };
        }
        let create = if has_hole {
            "create_array_from_literal"
        } else {
            "create_array_from_list"
        };
        let _ = write!(code, "js::Value::Object(js::{create}({list})) }}");
        Ex::value(code)
    }

    fn object(&mut self, it: &ObjectExpression<'a>) -> Ex {
        if let Some(literal) = self.object_literal(it) {
            return literal;
        }
        if it.properties.is_empty() {
            return Ex::value("js::Value::Object(js::Object::new())");
        }
        let is_proto = |key: &AstPropertyKey<'a>, shorthand: bool| {
            !shorthand
                && match key {
                    AstPropertyKey::StaticIdentifier(id) => id.name == "__proto__",
                    AstPropertyKey::StaticStringLiteral(text) => {
                        text.value.as_str() == Some("__proto__")
                    }
                    _ => false,
                }
        };
        // The object starts with all that comes before the first property that isn't one.
        let is_plain = |property: &ObjectPropertyKind<'a>| match property {
            ObjectPropertyKind::ObjectProperty(property) => {
                Self::static_key(&property.key).is_some()
                    && !is_proto(&property.key, property.shorthand)
            }
            ObjectPropertyKind::MethodProperty(method) => {
                Self::static_key(&method.key).is_some() && self.is_plain_method(method)
            }
            ObjectPropertyKind::SpreadProperty(_) => false,
        };
        let count = it.properties.iter().take_while(|it| is_plain(it)).count();
        let (start, rest) = it.properties.split_at(count);
        let (mut keys, mut values) = (String::new(), String::new());
        for property in start {
            let (key, value) = match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    let key = Self::static_key(&property.key).expect("is plain");
                    let value = self.named(&property.value, &key).owned();
                    (key, value)
                }
                ObjectPropertyKind::MethodProperty(method) => {
                    let key = Self::static_key(&method.key).expect("is plain");
                    let function = self.function(&method.value, &key, true);
                    (key, format!("js::Value::Object({function})"))
                }
                ObjectPropertyKind::SpreadProperty(_) => unreachable!("isn't plain"),
            };
            let _ = write!(keys, "{key},");
            let _ = write!(values, "{value},");
        }
        let start = if count == 0 {
            "js::Object::new()".to_owned()
        } else {
            format!("js::object_literal(js::literal![{keys}], [{values}])")
        };
        if rest.is_empty() {
            return Ex::value(format!("js::Value::Object({start})"));
        }
        let object = self.temporary("object");
        let key_name = self.temporary("key");
        let mut code = format!("{{ let {object} = {start};");
        // Those with known names, which only add to the object, are added together.
        let (mut keys, mut values) = (String::new(), String::new());
        let flush = |code: &mut String, keys: &mut String, values: &mut String| {
            if !keys.is_empty() {
                let _ = write!(
                    code,
                    "js::extend_literal(&{object}, js::literal![{keys}], [{values}]);"
                );
                keys.clear();
                values.clear();
            }
        };
        for property in rest {
            if let ObjectPropertyKind::ObjectProperty(property) = property
                && let Some(key) = Self::static_key(&property.key)
                && !is_proto(&property.key, property.shorthand)
            {
                let value = self.named(&property.value, &key).owned();
                let _ = write!(keys, "{key},");
                let _ = write!(values, "{value},");
                continue;
            }
            flush(&mut code, &mut keys, &mut values);
            let _ = match property {
                ObjectPropertyKind::SpreadProperty(spread) => {
                    let source = self.expression(&spread.argument).by_ref();
                    write!(code, "js::copy_data_properties(&{object}, {source}, &[])?;")
                }
                ObjectPropertyKind::ObjectProperty(property)
                    if is_proto(&property.key, property.shorthand) =>
                {
                    let value = self.expression(&property.value).by_ref();
                    write!(code, "js::set_literal_prototype(&{object}, {value})?;")
                }
                ObjectPropertyKind::ObjectProperty(property) => {
                    let key = self.key(&property.key);
                    let value = self.named(&property.value, &key_name).owned();
                    write!(
                        code,
                        "{{ let {key_name} = {key}; let value = {value}; {object}.literal_property({key_name}, value); }}"
                    )
                }
                ObjectPropertyKind::MethodProperty(method) if self.is_plain_method(method) => {
                    let key = self.key(&method.key);
                    let function = self.function(&method.value, &key_name, true);
                    write!(
                        code,
                        "{{ let {key_name} = {key}; let value = {function}.into(); {object}.literal_property({key_name}, value); }}"
                    )
                }
                ObjectPropertyKind::MethodProperty(method) if !self.uses_super(method) => {
                    let define = match method.kind {
                        ObjectMethodKind::Set => "literal_setter",
                        _ => "literal_getter",
                    };
                    if let Some(key) = Self::static_key(&method.key) {
                        let name = accessor_name(method.kind, &key);
                        let function = self.function(&method.value, &name, true);
                        write!(code, "{object}.{define}(&{key}, {function});")
                    } else {
                        let key = self.key(&method.key);
                        let name = accessor_name(method.kind, &key_name);
                        let function = self.function(&method.value, &name, true);
                        write!(
                            code,
                            "{{ let {key_name} = {key}; let value = {function}; {object}.{define}(&{key_name}, value); }}"
                        )
                    }
                }
                ObjectPropertyKind::MethodProperty(method) => {
                    let define = match method.kind {
                        ObjectMethodKind::Method => "define_method",
                        ObjectMethodKind::Get => "define_getter",
                        ObjectMethodKind::Set => "define_setter",
                    };
                    let key = self.key(&method.key);
                    let name = accessor_name(method.kind, &key_name);
                    let function = self.function(&method.value, &name, true);
                    write!(
                        code,
                        "{{ let {key_name} = {key}; js::{define}(&{object}, &{key_name}, &{function}, true)?; }}"
                    )
                }
            };
        }
        flush(&mut code, &mut keys, &mut values);
        let _ = write!(code, "js::Value::Object({object}) }}");
        Ex::value(code)
    }

    /// Whether a method is like any other property, as nothing in it says `super`. Such a method
    /// needn't know its object, with which it would be a cycle.
    fn is_plain_method(&self, it: &ObjectMethodProperty<'a>) -> bool {
        it.kind == ObjectMethodKind::Method && !self.uses_super(it)
    }

    fn uses_super(&self, it: &ObjectMethodProperty<'a>) -> bool {
        let analysis = &self.module.analysis;
        let frame = analysis.frame_of[&it.value.node_id.get()];
        analysis.frames[frame.0].uses_super
    }

    fn template(&mut self, it: &TemplateLiteral<'a>) -> Ex {
        if it.expressions.is_empty() {
            let text = it.quasis.first().and_then(|quasi| quasi.value.cooked);
            return text.map_or_else(Ex::undefined, |text| Ex::value(js_string(text)).pure());
        }
        self.template_parts(it)
    }

    fn tagged_template(&mut self, it: &TaggedTemplateExpression<'a>) -> Ex {
        let source = quote(&self.describe(&it.tag));
        let callee = self.callee(&it.tag);
        let mut parts = String::new();
        for quasi in &it.quasi.quasis {
            let cooked = match quasi.value.cooked {
                Some(text) => match text.as_str() {
                    Some(text) => format!("Some(js::JsString::from({}))", quote(text)),
                    None => format!("Some({})", super::units(text)),
                },
                None => "None".to_owned(),
            };
            let _ = write!(parts, "({cooked}, {}),", quote(&quasi.value.raw));
        }
        let mut arguments = format!("js::template_object!({parts})");
        for expression in &it.quasi.expressions {
            let value = self.expression(expression).owned();
            let _ = write!(arguments, ", {value}");
        }
        Ex::value(format!(
            "js::evaluate_call(&{callee}, &[{arguments}], {source})?"
        ))
    }

    fn unary(&mut self, it: &UnaryExpression<'a>) -> Ex {
        match it.operator {
            UnaryOperator::LogicalNot => {
                if self.is_split_condition(&it.argument) {
                    return Ex::boolean(format!("!{}", self.condition(&it.argument))).simple();
                }
                let value = self.expression(&it.argument);
                let condition = value.condition();
                // A call or a name binds tighter than `!`.
                let is_tight = value.ty != Type::Boolean || value.is_simple;
                if is_tight && !super::is_block(&condition) {
                    Ex::boolean(format!("!{condition}"))
                } else {
                    Ex::boolean(format!("!({condition})"))
                }
            }
            UnaryOperator::UnaryPlus => {
                let value = self.primitive(&it.argument);
                Ex::number(value.to_number())
            }
            UnaryOperator::UnaryNegation | UnaryOperator::BitwiseNot
                if let Some(result) = self.bigint_unary(it) =>
            {
                result
            }
            UnaryOperator::UnaryNegation => {
                let value = self.primitive(&it.argument).defined();
                match value.ty {
                    Type::Number => {
                        let mut negated = Ex::number(format!("-{}", value.operand()));
                        if let Some(Integer::Literal(value)) = value.integer {
                            negated.integer = Some(Integer::Literal(-value));
                        }
                        if value.is_pure {
                            negated.pure()
                        } else {
                            negated
                        }
                    }
                    _ => Ex::value(format!("js::unary_minus({})?", value.passing())),
                }
            }
            UnaryOperator::BitwiseNot => {
                let value = self.primitive(&it.argument).defined();
                match value.ty {
                    Type::Number => Ex::integer(Integer::Signed(format!("!{}", value.to_int32()))),
                    _ => Ex::value(format!("js::bitwise_not({})?", value.passing())),
                }
            }
            UnaryOperator::Typeof => match (self.typeof_operand(&it.argument), &it.argument) {
                (None, Expression::Identifier(id)) => Ex::value(format!(
                    "js::typeof_global(&js::key!({}))?",
                    quote(&id.name)
                )),
                (value, _) => {
                    let value = value.unwrap_or_else(Ex::undefined);
                    if let Some(name) = self.type_name_of(&value) {
                        return Ex::value(format!("js::Value::from({name})"));
                    }
                    Ex::value(format!("js::typeof_operator({})", value.by_ref()))
                }
            },
            UnaryOperator::Void => {
                let mut code = "{ ".to_owned();
                self.discard(&it.argument, &mut code);
                if code == "{ " {
                    return Ex::undefined();
                }
                code.push_str("js::Value::Undefined }");
                Ex::value(code)
            }
            UnaryOperator::Delete => self.delete(&it.argument),
        }
    }

    /// Whether the code isn't strict.
    pub(super) fn is_sloppy(&self) -> bool {
        !self.is_in_class && self.module.analysis.frames[self.frame.0].is_sloppy
    }

    /// `delete name`.
    pub(super) fn delete_variable(&self, id: &IdentifierReference<'a>) -> String {
        match self.symbol(id) {
            Some(_) => "false".to_owned(),
            None if id.name == "arguments" && self.has_arguments() => "false".to_owned(),
            None => format!("js::sloppy::delete_global(&js::key!({}))?", quote(&id.name)),
        }
    }

    fn delete(&mut self, argument: &Expression<'a>) -> Ex {
        if let Some(deleted) = self.delete_entry(argument) {
            return deleted;
        }
        let js = if self.is_sloppy() { "js::sloppy" } else { "js" };
        match argument {
            Expression::Identifier(id) => Ex::boolean(self.delete_variable(id)),
            Expression::StaticMemberExpression(it) => {
                if let Some(name) = ScopedName::of(it) {
                    return self.delete_scoped(&name);
                }
                if matches!(it.object, Expression::Super(_)) {
                    return Ex::boolean(format!("{{ {} {NO_SUPER} }}", self.check_this()));
                }
                let object = self.object_of(&it.object, it.optional).by_ref();
                Ex::boolean(format!(
                    "{js}::delete_property({object}, &js::key!({}))?",
                    quote(&it.property.name)
                ))
                .simple()
            }
            Expression::ComputedMemberExpression(it) => {
                if matches!(it.object, Expression::Super(_)) {
                    let mut code = format!("{{ {}", self.check_this());
                    self.discard(&it.expression, &mut code);
                    code.push_str(NO_SUPER);
                    code.push('}');
                    return Ex::boolean(code);
                }
                let mut object = self.object_of(&it.object, it.optional);
                self.keep(&mut object, &[&it.expression]);
                let property = self.expression(&it.expression).as_operand();
                Ex::boolean(format!(
                    "{js}::delete_property({}, &js::to_property_key({property})?)?",
                    object.by_ref()
                ))
                .simple()
            }
            Expression::ChainExpression(it) => {
                let chain = self.in_chain("true", |this| match &it.expression {
                    ChainElement::StaticMemberExpression(it) => {
                        let object = this.object_of(&it.object, it.optional).by_ref();
                        format!(
                            "{js}::delete_property({object}, &js::key!({}))?",
                            quote(&it.property.name)
                        )
                    }
                    ChainElement::ComputedMemberExpression(it) => {
                        let object = this.object_of(&it.object, it.optional).owned();
                        let property = this.expression(&it.expression).as_operand();
                        format!(
                            "{js}::delete_property(&{object}, &js::to_property_key({property})?)?"
                        )
                    }
                    ChainElement::CallExpression(call) => {
                        let call = this.call(call).code;
                        format!("{{ let _ = {call}; true }}")
                    }
                    _ => "true".to_owned(),
                });
                Ex::boolean(chain.code)
            }
            other => {
                let mut code = "{ ".to_owned();
                self.discard(other, &mut code);
                code.push_str("true }");
                Ex::boolean(code)
            }
        }
    }

    fn binary(&mut self, it: &BinaryExpression<'a>) -> Ex {
        if let Some(result) = self.instance_test(it) {
            return result;
        }
        if let Some(result) = self.compare_instances(it) {
            return result;
        }
        if let Some(result) = self.compare_by_name(it) {
            return result;
        }
        if let Some(result) = self.record_has(it) {
            return result;
        }
        if let Some(result) = self.list_has(it) {
            return result;
        }
        if let Some(result) = self.has_named_field(it) {
            return result;
        }
        if it.operator == BinaryOperator::In
            && let Expression::StringLiteral(name) = &it.left
            && let Some(name) = name.value.as_str().filter(|it| is_name(it))
        {
            let object = self.expression(&it.right);
            let site = super::site(name);
            let object = object.by_ref();
            return Ex::boolean(format!("js::has_property_at({object}, {site})?"));
        }
        if let Some(result) = self.nullish_comparison(it) {
            return result;
        }
        if let Some(result) = self.type_test(it) {
            return result;
        }
        if let Some(result) = self.binary_with_instances(it) {
            return result;
        }
        if let Some(result) = self.bigint_binary(it) {
            return result;
        }
        if let Some(result) = self.is_below_length(it) {
            return result;
        }
        let operands = self.operands(&[&it.left, &it.right]);
        let [left, right] = &operands[..] else {
            return Ex::undefined();
        };
        self.whole_binary(it, left, right)
            .unwrap_or_else(|| self.binary_operator(it.operator, left, right))
    }

    /// `typeof x === 'string'` and so on.
    fn type_test(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        let is_negated = match it.operator {
            BinaryOperator::StrictEquality | BinaryOperator::Equality => false,
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => true,
            _ => return None,
        };
        let (Expression::UnaryExpression(of), Expression::StringLiteral(name)) =
            (&it.left, &it.right)
        else {
            return None;
        };
        if of.operator != UnaryOperator::Typeof {
            return None;
        }
        let value = self.typeof_operand(&of.argument)?;
        let name = quote(name.value.as_str()?);
        let not = if is_negated { "!" } else { "" };
        if let Some(own) = self.type_name_of(&value) {
            let test = match (value.ty, &*name) {
                (Type::Mixed(_), "\"string\"") => "is_text",
                (Type::Mixed(_), "\"number\"") => "is_number",
                (Type::Mixed(_), "\"boolean\"") => "is_boolean",
                (Type::Mixed(_), "\"undefined\"") => "is_undefined",
                _ => {
                    let operator = if is_negated { "!=" } else { "==" };
                    return Some(Ex::boolean(format!("({own} {operator} {name})")));
                }
            };
            return Some(Ex::boolean(format!("{not}{}.{test}()", value.operand())).simple());
        }
        let test = match value.stored_path() {
            Some(path) => format!("{not}{path}.is_type({name})"),
            None => format!("{not}js::is_type({}, {name})", value.by_ref()),
        };
        Some(Ex::boolean(test).simple())
    }

    /// Code for what `typeof` of an instance, or of what can be one, is, as a `&str`.
    fn type_name_of(&self, value: &Ex) -> Option<String> {
        Some(match value.ty {
            Type::Mixed(_) => format!("{}.type_of()", value.operand()),
            Type::Instance(ty) => {
                let name = match self.structure(ty.of).0.form {
                    Form::Function => "\"function\"",
                    _ => "\"object\"",
                };
                if ty.is_nullable {
                    let value = value.operand();
                    format!("(if {value}.is_undefined() {{ \"undefined\" }} else {{ {name} }})")
                } else if value.is_pure || value.kind != Kind::Owned {
                    name.to_owned()
                } else {
                    format!("{{ let _ = {}; {name} }}", value.code)
                }
            }
            _ => return None,
        })
    }

    /// `Array.isArray` of an instance, or of what can be one.
    fn array_test(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let value = array_test(it)?;
        let of = self.type_of(value).structure()?;
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        if !matches!(&member.object, Expression::Identifier(id) if self.symbol(id).is_none()) {
            return None;
        }
        let test = self.module.analysis.structs.tests.get(&it.node_id.get());
        let is_array = match test {
            Some(test) => matches!(test, crate::structs::InstanceTest::Always),
            None => matches!(self.structure(of).0.form, Form::List | Form::Tuple),
        };
        let value = self.expression(value);
        let code = match value.ty {
            Type::Instance(ty) if !ty.is_nullable => {
                format!("{{ let _ = {}; {is_array} }}", value.by_ref())
            }
            _ if is_array => format!("{}.is_object()", value.operand()),
            _ => format!("{{ let _ = {}; false }}", value.by_ref()),
        };
        Some(Ex::boolean(code))
    }

    /// The operand of a `typeof`, unless that is a global, which may not exist.
    fn typeof_operand(&mut self, argument: &Expression<'a>) -> Option<Ex> {
        if let Expression::Identifier(id) = argument
            && self.symbol(id).is_none()
            && self.may_be_missing(&id.name)
        {
            return None;
        }
        if let Some(name) = ScopedName::of_expression(argument) {
            return Some(self.typeof_scoped(&name));
        }
        Some(self.expression(argument))
    }

    /// `x === undefined`, `x == null` and so on.
    fn nullish_comparison(&mut self, it: &BinaryExpression<'a>) -> Option<Ex> {
        let is_undefined = |this: &Self, expression: &Expression<'a>| {
            crate::structs::is_void(expression)
                || matches!(expression, Expression::Identifier(id)
                    if id.name == "undefined" && this.symbol(id).is_none())
        };
        let is_null =
            |expression: &Expression<'a>| matches!(expression, Expression::NullLiteral(_));
        let (is_strict, is_negated) = match it.operator {
            BinaryOperator::StrictEquality => (true, false),
            BinaryOperator::StrictInequality => (true, true),
            BinaryOperator::Equality => (false, false),
            BinaryOperator::Inequality => (false, true),
            _ => return None,
        };
        if !is_strict && self.module.has_html_dda {
            return None;
        }
        let right_is_undefined = is_undefined(self, &it.right);
        let ty = self.type_of(&it.left);
        if (right_is_undefined || is_null(&it.right))
            && (matches!(ty, Type::Number | Type::Boolean | Type::String)
                || matches!(ty, Type::Instance(ty) if !ty.is_nullable))
            && matches!(it.left, Expression::Identifier(_))
            && self.expression(&it.left).is_simple
        {
            return Some(Ex::boolean(is_negated.to_string()).simple().pure());
        }
        if !right_is_undefined && !is_null(&it.right) || ty != Type::Any && !ty.is_optional() {
            return None;
        }
        let left = self.expression(&it.left);
        let not = if is_negated { "!" } else { "" };
        if left.ty.is_optional() && (right_is_undefined || !is_strict) {
            return Some(Ex::boolean(format!(
                "{not}{}.is_undefined()",
                left.operand()
            )));
        }
        let is_place = left.boxed.is_none()
            && !left.ty.is_optional()
            && matches!(left.kind, Kind::Variable(_) | Kind::Reference);
        let left = if is_place {
            left
        } else {
            Ex::value(
                left.stored_path()
                    .map_or_else(|| left.owned(), str::to_owned),
            )
        };
        let method = if !is_strict {
            "is_nullish"
        } else if right_is_undefined {
            "is_undefined"
        } else {
            "is_null"
        };
        Some(Ex::boolean(format!("{not}{}.{method}()", left.operand())))
    }

    /// `ApplyStringOrNumericBinaryOperator`, and the comparison operators.
    pub(super) fn binary_operator(
        &mut self,
        operator: BinaryOperator,
        left: &Ex,
        right: &Ex,
    ) -> Ex {
        use BinaryOperator as Op;
        if let Some(result) = with_literal(operator, left, right) {
            return result;
        }
        if let Some(result) = self.optional_operator(operator, left, right) {
            return result;
        }
        let is_test = operator.is_equality();
        if is_test
            && let Some(test) =
                (left.concatenation_is(right, true)).or_else(|| right.concatenation_is(left, false))
        {
            let is_negated = matches!(operator, Op::StrictInequality | Op::Inequality);
            return Ex::boolean(format!("{}{test}", if is_negated { "!" } else { "" }));
        }
        let both_strings = left.ty == Type::String && right.ty == Type::String;
        let both_numbers = left.ty == Type::Number && right.ty == Type::Number;
        let native = |symbol: &str| format!("{} {symbol} {}", left.operand(), right.operand());
        let runtime = |name: &str| format!("js::{name}({}, {})?", left.passing(), right.passing());
        let generic =
            |name: &str| format!("js::{name}({}, {})?", left.as_operand(), right.as_operand());
        let compare = |symbol: &str, name: &str| {
            if let Some(result) = compared(symbol, left, right) {
                result
            } else if both_numbers {
                Ex::boolean(native(symbol))
            } else if both_strings {
                let (left, right) = (left.string_place(), right.string_place());
                Ex::boolean(format!("{left} {symbol} {right}"))
            } else {
                Ex::boolean(generic(name)).simple()
            }
        };
        match operator {
            Op::LessThan => return compare("<", "is_less_than"),
            Op::GreaterThan => return compare(">", "is_greater_than"),
            Op::LessEqualThan => return compare("<=", "is_less_than_or_equal"),
            Op::GreaterEqualThan => return compare(">=", "is_greater_than_or_equal"),
            Op::StrictEquality | Op::StrictInequality | Op::Equality | Op::Inequality => {
                let is_strict = matches!(operator, Op::StrictEquality | Op::StrictInequality);
                let is_negated = matches!(operator, Op::StrictInequality | Op::Inequality);
                let not = if is_negated { "!" } else { "" };
                if both_strings {
                    let symbol = if is_negated { "!=" } else { "==" };
                    let (left, right) = (left.string_place(), right.string_place());
                    return Ex::boolean(format!("{left} {symbol} {right}"));
                }
                if let Some(result) = compared(if is_negated { "!=" } else { "==" }, left, right) {
                    return result;
                }
                if left.ty == right.ty && left.ty != Type::Any {
                    return Ex::boolean(native(if is_negated { "!=" } else { "==" }));
                }
                if is_strict
                    && let Some((value, text)) = right
                        .text
                        .as_ref()
                        .map(|text| (left, text))
                        .or_else(|| left.text.as_ref().map(|text| (right, text)))
                {
                    let test = match value.stored_path() {
                        Some(path) => format!("{not}{path}.is_text({text})"),
                        None => format!("{not}js::is_text({}, {text})", value.passing()),
                    };
                    return Ex::boolean(test);
                }
                // The other operand runs no code, so it can come after.
                if is_strict
                    && let Some((path, other)) = left
                        .stored_path()
                        .filter(|_| right.is_pure)
                        .map(|path| (path, right))
                        .or_else(|| {
                            let path = right.stored_path().filter(|_| left.is_pure);
                            path.map(|path| (path, left))
                        })
                {
                    let other = other.as_operand();
                    return Ex::boolean(format!("{not}{path}.is_strictly_equal({other})"));
                }
                return Ex::boolean(if is_strict {
                    format!(
                        "{not}js::is_strictly_equal({}, {})",
                        left.as_operand(),
                        right.as_operand()
                    )
                } else {
                    format!("{not}{}", generic("is_loosely_equal"))
                });
            }
            Op::In => {
                let (key, reference) = match left.ty {
                    Type::Number => (left.code.clone(), ""),
                    Type::String => (left.string_owned(), "&"),
                    _ => (left.owned(), "&"),
                };
                return Ex::boolean(format!(
                    "{{ let key = {key}; js::has_property({}, {reference}key)? }}",
                    right.by_ref()
                ));
            }
            Op::Instanceof => {
                let (left, right) = (left.passing(), right.passing());
                let test = format!("js::instanceof_at({left}, {right}, js::instance_site!())?");
                return Ex::boolean(test).simple();
            }
            _ => {}
        }
        let ty = binary_type(operator, left.ty, right.ty);
        if ty == Type::String {
            return self.added(left, right);
        }
        let name = match operator {
            Op::Addition => "add",
            Op::Subtraction => "subtract",
            Op::Multiplication => "multiply",
            Op::Division => "divide",
            Op::Remainder => "remainder",
            Op::Exponential => "exponentiate",
            Op::ShiftLeft => "left_shift",
            Op::ShiftRight => "signed_right_shift",
            Op::ShiftRightZeroFill => "unsigned_right_shift",
            Op::BitwiseAnd => "bitwise_and",
            Op::BitwiseOR => "bitwise_or",
            _ => "bitwise_xor",
        };
        if ty != Type::Number {
            return Ex::value(match operator {
                Op::Addition => generic(name),
                _ => runtime(name),
            });
        }
        if both_numbers {
            return number_operator(operator, left, right);
        }
        let is_bigint = |it: &Ex| matches!(it.ty, Type::BigInt(_));
        if left.ty == Type::Any && right.ty == Type::Any
            || left.ty == Type::Boolean
            || right.ty == Type::Boolean
            || is_bigint(left)
            || is_bigint(right)
        {
            // `>>>`, whose result is a Number whatever its operands.
            return Ex::number(format!("js::to_number(&{})?", runtime(name))).simple();
        }
        // The other operand can't be a BigInt either.
        let convert = |operand: &Ex| match operand.ty {
            Type::Number => operand.clone(),
            _ => Ex::number(format!("js::number_operand({})?", operand.passing())).simple(),
        };
        if left.ty == Type::Number || right.is_pure || matches!(right.kind, Kind::Variable(_)) {
            return number_operator(operator, &convert(left), &convert(right));
        }
        // Both are evaluated before the left one is converted.
        let (x, y) = (self.temporary("left"), self.temporary("right"));
        let result = number_operator(
            operator,
            &Ex::number(format!("js::number_operand(&{x})?")).simple(),
            &convert(&Ex {
                ty: right.ty,
                ..Ex::value(y.clone())
            }),
        );
        let right = match right.ty {
            Type::Number => right.code.clone(),
            _ => right.owned(),
        };
        Ex::number(format!(
            "{{ let {x} = {}; let {y} = {right}; {} }}",
            left.owned(),
            result.code
        ))
    }

    /// An operator of which an operand is a primitive value of one type, or `undefined`.
    fn optional_operator(&mut self, operator: BinaryOperator, left: &Ex, right: &Ex) -> Option<Ex> {
        use BinaryOperator as Op;
        if !left.ty.is_optional() && !right.ty.is_optional() {
            return None;
        }
        let has_same = left.ty.defined() == right.ty.defined();
        let are_numbers = has_same && left.ty.defined() == Type::Number;
        match operator {
            Op::StrictEquality | Op::StrictInequality | Op::Equality | Op::Inequality
                if has_same =>
            {
                let is_negated = matches!(operator, Op::StrictInequality | Op::Inequality);
                // Only an optional type can be compared with the other.
                let (left, right) = if left.ty.is_optional() {
                    (left, right)
                } else {
                    (right, left)
                };
                let symbol = if is_negated { "!=" } else { "==" };
                if let Some(Integer::Optional(left)) = &left.integer {
                    let right = match &right.integer {
                        Some(Integer::Optional(code)) if right.ty == Type::OptionalNumber => {
                            Some(code.clone())
                        }
                        _ => right.whole(),
                    };
                    if let Some(right) = right {
                        return Some(Ex::boolean(format!("{left} {symbol} {right}")));
                    }
                }
                let (left, right) = (
                    left.string_place(),
                    match right.ty {
                        Type::BigInt(_) => format!("js::OptionalBigInt::of({})", right.code),
                        _ => right.string_place(),
                    },
                );
                Some(Ex::boolean(format!("{left} {symbol} {right}")))
            }
            Op::StrictEquality
            | Op::StrictInequality
            | Op::Equality
            | Op::Inequality
            | Op::In
            | Op::Instanceof => None,
            // Next to a String, addition gives "undefined".
            Op::Addition if !are_numbers => None,
            _ if !are_numbers
                && left.ty != Type::OptionalNumber
                && right.ty != Type::OptionalNumber =>
            {
                None
            }
            // As an operand, `undefined` is NaN.
            _ if !are_numbers => {
                let number = |it: &Ex| match it.ty {
                    Type::OptionalNumber => it.defined(),
                    _ => it.clone(),
                };
                Some(self.binary_operator(operator, &number(left), &number(right)))
            }
            _ => Some(self.binary_operator(operator, &left.defined(), &right.defined())),
        }
    }

    fn logical(&mut self, it: &LogicalExpression<'a>, whole: Type) -> Ex {
        if let Some(result) = self.logical_instance(it, whole) {
            return result;
        }
        let left = self.expression(&it.left);
        let right = self.expression(&it.right);
        if left.ty == Type::Boolean && right.ty == Type::Boolean {
            let operator = match it.operator {
                LogicalOperator::And => "&&",
                LogicalOperator::Or => "||",
                LogicalOperator::Coalesce => return left,
            };
            return Ex::boolean(format!("{} {operator} {}", left.operand(), right.operand()));
        }
        let ty = if left.ty.defined() == right.ty.defined() || left.ty.is_optional() {
            whole
        } else {
            Type::Any
        };
        let name = self.temporary("left");
        let bound = Ex {
            code: name.clone(),
            ..left.clone()
        };
        let bound = Ex {
            ty: left.ty,
            kind: Kind::Owned,
            is_simple: true,
            is_pure: true,
            boxed: None,
            integer: None,
            word: None,
            tag: None,
            path: None,
            is_spread: false,
            is_slice: false,
            ..bound
        };
        let tag = left.tag.as_ref().zip(right.as_tag());
        let tag = tag.map(|(left_tag, right)| {
            let bound = tag_as(left.ty, name.clone());
            let test = match it.operator {
                LogicalOperator::And => bound.condition(),
                LogicalOperator::Or => format!("!{}", bound.condition()),
                LogicalOperator::Coalesce => format!("{name}.is_undefined()"),
            };
            format!("{{ let {name} = {left_tag}; if {test} {{ {right} }} else {{ {name} }} }}")
        });
        let test = match it.operator {
            LogicalOperator::And => bound.condition(),
            LogicalOperator::Or => format!("!{}", bound.condition()),
            LogicalOperator::Coalesce if left.ty.is_optional() => {
                format!("{name}.is_undefined()")
            }
            LogicalOperator::Coalesce if matches!(left.ty, Type::Any | Type::Undefined) => {
                format!("{name}.is_nullish()")
            }
            LogicalOperator::Coalesce => return left,
        };
        let unit = left.unit.clone().filter(|_| {
            it.operator == LogicalOperator::Coalesce && right.text.as_deref() == Some("\"\"")
        });
        Ex {
            ty,
            tag,
            unit: unit.map(|unit| Unit {
                or_empty: true,
                ..unit
            }),
            ..Ex::value(format!(
                "{{ let {name} = {}; if {test} {{ {} }} else {{ {} }} }}",
                left.represented_as(left.ty),
                right.represented_as(ty),
                bound.represented_as(ty)
            ))
        }
    }

    fn yield_expression(&mut self, it: &YieldExpression<'a>) -> Ex {
        let delegated = it.argument.as_ref().filter(|_| it.delegate);
        if self.body.runs_loop {
            let run = if let Some(values) = delegated {
                self.delegated_loop(values)
            } else {
                let value = match &it.argument {
                    Some(argument) => self.expression(argument),
                    None => Ex::undefined(),
                };
                let value = value.represented_as(self.body.yields.unwrap_or(Type::Any));
                Some(format!("loop_body.run({value})"))
            };
            return match run {
                Some(run) => self.resumed(run),
                None => self.unsupported(it.span, "this `yield*` can't be compiled to Rust"),
            };
        }
        if let Some(resumed) = delegated.and_then(|values| self.delegated(it, values)) {
            return self.resumed(resumed + ".await");
        }
        if let Some(ty) = self.body.yields {
            let value = match &it.argument {
                Some(argument) => self.expression(argument),
                None => Ex::undefined(),
            };
            let value = value.represented_as(ty);
            let mut resumed = if self.body.is_async {
                let yielded = format!("coroutine.async_yield_into(&yields, {value})");
                self.keeping(it.node_id.get(), &yielded)
            } else {
                format!("coroutine.yield_into(&yields, {value})")
            };
            resumed.push_str(".await");
            return self.resumed(resumed);
        }
        let value = match &it.argument {
            Some(argument) if it.delegate => self.iterable(argument, self.body.is_async).owned(),
            Some(argument) => self.expression(argument).owned(),
            None => "js::Value::Undefined".to_owned(),
        };
        let method = match (self.body.is_async, it.delegate) {
            (false, false) => "yield_value",
            (false, true) => "yield_delegate",
            (true, false) => "async_yield_value",
            (true, true) => "async_yield_delegate",
        };
        let mut resumed = format!("coroutine.{method}({value})");
        // Loops go through the others without an object, so those yield often and need this least.
        if self.body.is_async || !self.body.is_direct {
            resumed = self.keeping(it.node_id.get(), &resumed);
        }
        self.resumed(resumed + ".await")
    }

    /// Lowers `yield*` of a call of a generator that needs no object, or of the items of a list or
    /// collection, to a future.
    fn delegated(&mut self, it: &YieldExpression<'a>, values: &Expression<'a>) -> Option<String> {
        let is_async = self.body.is_async;
        let prefix = if is_async { "async_" } else { "" };
        let future = if let Some((body, _)) = self.generating(values, is_async, Runs::Inside) {
            format!("coroutine.{prefix}delegate_to({body})")
        } else {
            let (.., items) = self.module.analysis.iterated(values)?;
            if items == Items::Entries {
                return None;
            }
            let ty = self.body.yields;
            let items = self.iteration_of(values, ty.unwrap_or(Type::Any))?;
            match ty {
                Some(_) => format!("coroutine.{prefix}yield_items(&yields, {items})"),
                None => format!("coroutine.{prefix}yield_values({items})"),
            }
        };
        Some(if is_async {
            self.keeping(it.node_id.get(), &future)
        } else {
            future
        })
    }

    /// The value that a generator goes on with, given how it was resumed.
    fn resumed(&self, mut resumed: String) -> Ex {
        // `return` goes through the patterns around this, and what it closes there can throw.
        for iterator in self.patterns.iter().rev() {
            resumed = format!("{iterator}.close_on_return({resumed})");
        }
        Ex::value(format!("{resumed}?"))
    }

    /// `NamedEvaluation`: lowers an expression, naming it if it is an anonymous function.
    /// `key` is Rust code for a `js::PropertyKey`.
    pub(super) fn named(&mut self, expression: &Expression<'a>, key: &str) -> Ex {
        if let Some(function) = self.typed_function(expression, key) {
            return function;
        }
        match expression {
            Expression::FunctionExpression(function) => {
                let code = self.function(function, key, crate::methods::is_method(function));
                if self.is_on_stack(function.node_id.get()) {
                    return Ex::value(code);
                }
                Ex::value(format!("js::Value::Object({code})"))
            }
            Expression::ArrowFunctionExpression(function) => {
                let code = self.arrow(function, key);
                if self.is_on_stack(function.node_id.get()) {
                    return Ex::value(code);
                }
                Ex::value(format!("js::Value::Object({code})"))
            }
            Expression::ClassExpression(class) => self.class(class, key),
            Expression::ParenthesizedExpression(it) => self.named(&it.expression, key),
            expression => self.expression(expression),
        }
    }
}

/// What `delete super.key` ends with.
const NO_SUPER: &str =
    "return Err(js::reference_error(\"Unsupported reference to 'super'\").into())";

/// The key of a name with a prefix.
fn prefixed(prefix: &str, key: &str) -> String {
    match key.strip_prefix("js::key!(\"") {
        Some(rest) => format!("js::key!(\"{prefix} {rest}"),
        None => format!("{key}.prefixed(\"{prefix}\")"),
    }
}

/// The name of a method: getters and setters have a prefix.
pub(super) fn accessor_name(kind: ObjectMethodKind, key: &str) -> String {
    match kind {
        ObjectMethodKind::Method => key.to_owned(),
        ObjectMethodKind::Get => prefixed("get", key),
        ObjectMethodKind::Set => prefixed("set", key),
    }
}

/// The runtime's functions for a call of a method that is called like one of `String`'s: for the
/// method, and for the call of it.
fn common_method(it: &CallExpression<'_>) -> Option<(&'static str, &'static str)> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    if it.arguments.iter().any(oxc_ast::ast::Argument::is_spread) {
        return None;
    }
    let call = match (member.property.name.as_str(), it.arguments.len()) {
        ("slice", 0..=2) => "slice",
        ("indexOf", 1 | 2) => "index_of",
        ("includes", 1) => "includes",
        ("charAt", 1) => "char_at",
        ("charCodeAt", 1) => "char_code_at",
        ("codePointAt", 1) => "code_point_at",
        ("startsWith", 1) => "starts_with",
        ("endsWith", 1) => "ends_with",
        ("substring", 1 | 2) => "substring",
        ("toLowerCase", 0) => "to_lower_case",
        ("toUpperCase", 0) => "to_upper_case",
        ("trim", 0) => "trim",
        ("trimStart", 0) => "trim_start",
        ("trimEnd", 0) => "trim_end",
        _ => return None,
    };
    let of = match call {
        "slice" | "index_of" | "includes" => "CommonMethod::of_either",
        _ => "CommonMethod::of_text",
    };
    Some((of, call))
}

/// The Rust type of an element that `DataView`s call `int32`, `uint8` or `float64`.
fn view_number(element: &str) -> String {
    let bits = element.trim_start_matches(char::is_alphabetic);
    format!("{}{bits}", &element[..1])
}

/// The runtime's function for a call of a method that is called like one of `DataView`'s.
fn view_method(it: &CallExpression<'_>) -> Option<&'static str> {
    let Expression::StaticMemberExpression(member) = &it.callee else {
        return None;
    };
    if it.arguments.is_empty() || it.arguments.iter().any(oxc_ast::ast::Argument::is_spread) {
        return None;
    }
    Some(match member.property.name.as_str() {
        "getInt8" => "get_int8",
        "getUint8" => "get_uint8",
        "getInt16" => "get_int16",
        "getUint16" => "get_uint16",
        "getInt32" => "get_int32",
        "getUint32" => "get_uint32",
        "getFloat32" => "get_float32",
        "getFloat64" => "get_float64",
        "setInt8" => "set_int8",
        "setUint8" => "set_uint8",
        "setInt16" => "set_int16",
        "setUint16" => "set_uint16",
        "setInt32" => "set_int32",
        "setUint32" => "set_uint32",
        "setFloat32" => "set_float32",
        "setFloat64" => "set_float64",
        _ => return None,
    })
}

/// The expression that an argument evaluates.
pub(super) fn argument_expression<'l, 'a>(
    argument: &'l oxc_ast::ast::Argument<'a>,
) -> &'l Expression<'a> {
    match argument {
        oxc_ast::ast::Argument::SpreadElement(spread) => &spread.argument,
        argument => argument.to_expression(),
    }
}

/// Compares a String, or what may be `undefined` instead, with a literal.
fn with_literal(operator: BinaryOperator, left: &Ex, right: &Ex) -> Option<Ex> {
    use BinaryOperator as Op;
    let is_string = |it: &Ex| it.ty.defined() == Type::String;
    match (&left.text, &right.text) {
        (_, Some(text)) if is_string(left) => left.compared_with(operator, text),
        (Some(text), _) if is_string(right) => {
            let flipped = match operator {
                Op::LessThan => Op::GreaterThan,
                Op::GreaterThan => Op::LessThan,
                Op::LessEqualThan => Op::GreaterEqualThan,
                Op::GreaterEqualThan => Op::LessEqualThan,
                other => other,
            };
            right.compared_with(flipped, text)
        }
        _ => {
            let (left, right) = match (&left.unit, &right.unit) {
                (Some(left), Some(right)) if left.or_empty == right.or_empty => {
                    (&left.code, &right.code)
                }
                _ => (left.tag.as_ref()?, right.tag.as_ref()?),
            };
            let symbol = match operator {
                Op::StrictEquality | Op::Equality => "==",
                Op::StrictInequality | Op::Inequality => "!=",
                _ => return None,
            };
            Some(Ex::boolean(format!("{left} {symbol} {right}")))
        }
    }
}

/// `Number::add` and so on, for two `f64`s.
fn number_operator(operator: BinaryOperator, left: &Ex, right: &Ex) -> Ex {
    use BinaryOperator as Op;
    let is_pure = left.is_pure && right.is_pure;
    let native =
        |symbol: &str| Ex::number(format!("{} {symbol} {}", left.operand(), right.operand()));
    let signed = |symbol: &str| {
        let (left, right) = (left.to_int32(), right.to_int32());
        Ex::integer(Integer::Signed(format!("{left} {symbol} {right}")))
    };
    let count = match right.integer {
        Some(Integer::Literal(value)) => (literal_to_uint32(value) & 31).to_string(),
        _ => format!("({} & 31)", right.to_uint32()),
    };
    let result = match operator {
        Op::Addition => native("+"),
        Op::Subtraction => native("-"),
        Op::Multiplication => native("*"),
        Op::Division => native("/"),
        Op::Remainder if left.is_whole() && right.whole().is_some() => Ex::number(format!(
            "js::integer_remainder({}, {})",
            left.to_whole(),
            right.to_whole()
        ))
        .simple(),
        Op::Remainder
            if let Some(Integer::Optional(code)) = &left.integer
                && let Some(right) = right.whole() =>
        {
            Ex::number(format!("{code}.remainder({right})")).simple()
        }
        Op::Remainder => Ex::number(format!(
            "js::number_remainder({}, {})",
            left.code, right.code
        ))
        .simple(),
        Op::Exponential => Ex::number(format!(
            "js::number_exponentiate({}, {})",
            left.code, right.code
        ))
        .simple(),
        Op::ShiftLeft => Ex::integer(Integer::Signed(format!("{} << {count}", left.to_int32()))),
        Op::ShiftRight => Ex::integer(Integer::Signed(format!("{} >> {count}", left.to_int32()))),
        Op::ShiftRightZeroFill => Ex::integer(Integer::Unsigned(format!(
            "{} >> {count}",
            left.to_uint32()
        ))),
        Op::BitwiseAnd => signed("&"),
        Op::BitwiseOR => signed("|"),
        _ => signed("^"),
    };
    if is_pure { result.pure() } else { result }
}

/// What a Rust function returned.
pub(super) fn returned(ty: Type, code: String) -> Ex {
    match ty {
        Type::Integer => Ex::wide(code),
        Type::OptionalInteger => Ex::optional_integer(code),
        Type::Tag => tag_as(Type::String, code),
        Type::OptionalTag => tag_as(Type::OptionalString, code),
        Type::Number => Ex::number(code).simple(),
        Type::Boolean => Ex::boolean(code).simple(),
        Type::BigInt(width) => Ex::bigint(width, code),
        ty if ty.is_optional() => Ex::optional(ty, code),
        Type::String => Ex::string(code),
        Type::Instance(ty) => Ex::instance(code, ty),
        ty => Ex::of(ty, code),
    }
}

/// The method of `js::Visited` for a method that calls a function for the elements of an array.
fn visiting_method(name: &str, has_initial: bool) -> Option<&'static str> {
    Some(match (name, has_initial) {
        ("every", false) => "every",
        ("filter", false) => "filter",
        ("find", false) => "find",
        ("findIndex", false) => "find_index",
        ("findLast", false) => "find_last",
        ("findLastIndex", false) => "find_last_index",
        ("flatMap", false) => "flat_map",
        ("forEach", false) => "for_each",
        ("map", false) => "map",
        ("reduce", _) => "reduce",
        ("reduceRight", _) => "reduce_right",
        ("some", false) => "some",
        ("sort", false) => "sort",
        _ => return None,
    })
}

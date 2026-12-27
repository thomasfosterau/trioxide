//! Functions without objects that programs keep in variables, fields and lists, or pass to other
//! functions: structs with a pointer to the code and what that captured.

use std::fmt::Write as _;

use oxc_ast::ast::{CallExpression, Expression};
use oxc_syntax::symbol::SymbolId;

use super::{
    Body, Ex, Kind, Lowerer, awaits,
    expression::{argument_expression, returned},
    function::{Code, function_kind, length},
    quote,
    structs::{lent, public},
};
use crate::{
    analysis::{Capture, FrameId, Storage, Type, Variable},
    declared::untyped_name,
    structs::{Field, Form, InstanceType, Part, Passed, Results, StructId, THIS, parameter_field},
};

/// The type of the parameter for the coroutine that awaits a call.
pub(super) const CALLER: &str = "::std::option::Option<&js::Coroutine>";

/// A variable that an object of a literal holds for its functions, which are Rust functions.
#[derive(Debug)]
pub(super) struct Held {
    pub capture: Capture,
    /// The name and type of the field with it.
    pub field: String,
    pub rust: String,
    /// Code that shows it to the collector.
    pub links: String,
    pub is_copied: bool,
}

/// A Rust literal for how many arguments a call passes.
fn f64_literal(count: usize) -> String {
    format!("{count}_f64")
}

impl<'a> Lowerer<'_, 'a> {
    /// Declares the structs for functions.
    pub(super) fn function_structs(&self) -> String {
        let mut out = String::new();
        for (index, it) in self.module.analysis.structs.all.iter().enumerate() {
            if it.module != self.place || it.form != Form::Function || it.called.is_some() {
                continue;
            }
            let (name, public) = (self.type_name(it.id(index)), public(it));
            let (types, returns) = self.signature(it.id(index));
            let mut header = String::new();
            if it.is_cyclic {
                let _ = write!(header, "{public}header: js::Header,");
            }
            if it.is_opened {
                let _ = write!(
                    header,
                    "{public}face: js::Face, {public}about: &'static js::FunctionAbout,"
                );
            }
            let is_own = self.has_own_code(it.id(index));
            let held = self.held.get(&it.id(index)).filter(|_| is_own);
            let held = held.map_or(&[][..], Vec::as_slice);
            if is_own {
                for held in held {
                    let _ = write!(header, "{}: {},", held.field, held.rust);
                }
            } else {
                let _ = write!(
                    header,
                    "{public}captures: js::Captures,
                    {public}code: fn(&js::Captures, {types}) -> js::Completion<{returns}>,",
                    types = types.join(", "),
                );
            }
            let _ = write!(out, "\n{public}struct {name} {{ {header} }}\n");
            let is_passed_on = self.is_passed_on(it.id(index));
            if it.is_foreign {
                out.push_str(&self.foreign_function(it.id(index), &types, is_passed_on));
            }
            if is_passed_on {
                let names = (0..types.len()).map(|it| format!("it_{it}"));
                let names: Vec<String> = names.collect();
                let named = names.iter().zip(&types);
                let named: Vec<String> = named.map(|(it, ty)| format!("{it}: {ty}")).collect();
                let code = self.code_of(it.id(index), "self");
                let code_of_it = self.code_of(it.id(index), "it");
                let _ = write!(
                    out,
                    "\nimpl {name} {{
                        {public}fn closure(&self) -> impl Fn({}) -> js::Completion<{returns}> + '_ {{
                            |{}| Ok({code}, {})?)
                        }}
                        {public}fn called<'a>(
                            it: &'a js::Nullable<Self>, source: &'a str,
                        ) -> impl Fn({}) -> js::Completion<{returns}> + 'a {{
                            move |{}| {{
                                let it = it.callable(source)?;
                                Ok({code_of_it}, {})?)
                            }}
                        }}
                    }}\n",
                    types.join(", "),
                    named.join(", "),
                    names.join(", "),
                    types.join(", "),
                    named.join(", "),
                    names.join(", "),
                );
            }
            if it.is_cyclic {
                let links = if is_own {
                    held.iter().map(|it| it.links.as_str()).collect()
                } else {
                    "links.captures(&self.captures);".to_owned()
                };
                let face = if it.is_opened {
                    "links.face(&self.face);"
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "\nimpl js::Cyclic for {name} {{
                        fn header(&self) -> &js::Header {{ &self.header }}
                        fn trace(&self, links: &mut js::Links<'_, '_>) {{ {links} {face} }}
                    }}\n"
                );
            }
            if it.is_opened {
                out.push_str(&self.faced_function(it.id(index)));
            }
        }
        out
    }

    /// Whether functions of a kind are structs with fields for what the only one captures, instead
    /// of a pointer to its code.
    fn has_own_code(&self, id: StructId) -> bool {
        let structure = self.structure(id).0;
        let on_stack = &self.graph.0[structure.module].analysis.on_stack;
        let is_struct = |it| !on_stack.functions.contains(&it);
        structure.only.is_some_and(is_struct) && !self.gives_called(id)
    }

    /// The start of a call of the function of a kind that `function` holds: what is called, and
    /// what it captures.
    pub(super) fn code_of(&self, id: StructId, function: &str) -> String {
        if self.has_own_code(id) {
            let reference = if function == "self" { "" } else { "&" };
            format!("{}({reference}{function}", self.maker(id))
        } else {
            format!("({function}.code)(&{function}.captures")
        }
    }

    /// Says how the objects of functions call those.
    fn faced_function(&self, id: StructId) -> String {
        let fields = &self.structure(id).0.fields;
        let mut passed = String::new();
        if let Some(Type::Instance(ty)) = Self::receiver_type(&fields[THIS]) {
            let _ = write!(
                passed,
                ", &js::method_receiver::<{}>(&call.this)?",
                self.type_name(ty.of)
            );
        }
        for (index, field) in fields[parameter_field(0)..].iter().enumerate() {
            let reference = if field.ty.is_copied() { "" } else { "&" };
            let _ = match field.ty {
                Type::Any | Type::Unknown => write!(passed, ", call.borrowed({index})"),
                ty => write!(
                    passed,
                    ", {reference}js::fitting::<{}>(call.borrowed({index}), \"{index}\")?",
                    self.representation(ty)
                ),
            };
        }
        if self.structure(id).0.counts_arguments {
            passed.push_str(", call.argument_count()");
        }
        let caller = if self.gives_called(id) { ", None" } else { "" };
        let call = format!("(this.code)(&this.captures{passed}{caller})?");
        let result = self.seen_from(id, call).handed().owned();
        let name = self.type_name(id);
        format!(
            "\nimpl js::Standing for {name} {{
                fn object(this: &js::Instance<Self>) -> js::Object {{ js::function_face(this) }}
                fn behind(value: &js::Value) -> ::std::option::Option<js::Instance<Self>> {{
                    js::function_known(value)
                }}
            }}
            impl js::FacedFunction for {name} {{
                fn face(&self) -> &js::Face {{ &self.face }}
                fn about(&self) -> &'static js::FunctionAbout {{ self.about }}
                fn call(this: &js::Instance<Self>, call: &js::Call<'_>) -> js::Completion {{
                    Ok({result})
                }}
            }}\n"
        )
    }

    /// Makes a function of a kind of any value, whose code calls that. `types` are those of what
    /// calls pass.
    fn foreign_function(&self, id: StructId, types: &[String], is_passed_on: bool) -> String {
        let (structure, _) = self.structure(id);
        let (name, public) = (self.type_name(id), public(structure));
        let fields = &structure.fields;
        let first = usize::from(Self::receiver_type(&fields[THIS]).is_some());
        let named = types.iter().enumerate();
        let named: Vec<String> = named.map(|(it, ty)| format!("it_{it}: {ty}")).collect();
        let named = named.join(", ");
        let arguments = fields[parameter_field(0)..].iter().enumerate();
        let arguments = arguments.map(|(index, field)| {
            let name = format!("it_{}", index + first);
            let value = if field.ty.is_copied() {
                returned(field.ty, name)
            } else {
                Ex {
                    ty: field.ty,
                    ..Ex::reference(name)
                }
            };
            value.handed().owned()
        });
        let arguments: Vec<String> = arguments.collect();
        let mut arguments = format!("&[{}]", arguments.join(", "));
        let count = fields.len() - parameter_field(0);
        if structure.counts_arguments && count > 0 {
            let _ = write!(
                arguments,
                "[..(it_{} as usize).min({count})]",
                first + count
            );
        }
        let call = |source: &str| {
            let call = format!("js::call_function(value, {arguments}, {source})?");
            Ex::value(call).represented_as(fields[0].ty)
        };
        // What another function returns can be any value.
        let result = |source: &str| match call(source) {
            code if self.gives_called(id) => format!("Ok(js::Called::value({code}))"),
            code => format!("Ok({code})"),
        };
        let code = result("\"\"");
        let (mut header, mut known) = (String::new(), "");
        if structure.is_cyclic {
            header.push_str("header: js::Header::new(),");
        }
        if structure.is_opened {
            known = "if let Some(known) = js::function_known(value) { return js::Nullable::of(known); }";
            header.push_str(
                "face: ::std::default::Default::default(),
                about: const { &js::FunctionAbout {
                    kind: js::FunctionKind::Method, name: || js::key!(\"\"), length: 0,
                } },",
            );
        }
        let mut out = format!(
            "\nimpl {name} {{
                {public}fn foreign(value: &js::Value) -> js::Nullable<Self> {{
                    {known}
                    if value.is_undefined() {{ return js::Nullable::UNDEFINED; }}
                    if value.as_callable().is_none() {{ return js::Nullable::NULL; }}
                    js::Nullable::of(js::Instance::new({name} {{ {header}
                        captures: js::Captures::new([], [value], []),
                        code: |call, {named}| {{ let [value] = call.values(); {code} }}
                    }}))
                }}\n"
        );
        if is_passed_on {
            let (_, returns) = self.signature(id);
            let _ = write!(
                out,
                "{public}fn foreign_closure<'a>(
                    value: &'a js::Value, source: &'a str,
                ) -> impl Fn({}) -> js::Completion<{returns}> + 'a {{
                    move |{named}| {}
                }}\n",
                types.join(", "),
                result("source")
            );
        }
        out.push_str("}\n");
        out
    }

    /// What goes to a parameter of type `ty`. If that holds functions of a kind, any other value
    /// becomes one.
    pub(super) fn as_function(&self, value: &Ex, ty: Type) -> Ex {
        match (ty, value.ty) {
            (Type::Instance(to), from)
                if !matches!(from, Type::Instance(_) | Type::Undefined)
                    && value.code != "js::Value::Undefined"
                    && self.structure(to.of).0.is_foreign =>
            {
                let to = InstanceType {
                    is_nullable: true,
                    ..to
                };
                let value = value.clone().handed();
                Ex::instance(
                    format!("{}::foreign({})", self.type_name(to.of), value.by_ref()),
                    to,
                )
            }
            _ => value.clone(),
        }
    }

    /// Whether parameters whose functions stay on the stack are of a kind.
    fn is_passed_on(&self, id: StructId) -> bool {
        self.graph.0.iter().any(|module| {
            let analysis = &module.analysis;
            let mut parameters = analysis.on_stack.parameters.iter();
            parameters.any(|it| analysis.variables[it].ty.structure() == Some(id))
        })
    }

    /// The Rust types of what calls pass to a function of a kind, and of what it returns.
    fn signature(&self, of: StructId) -> (Vec<String>, String) {
        let fields = &self.structure(of).0.fields;
        let types = Self::receiver_type(&fields[THIS])
            .into_iter()
            .chain(fields[parameter_field(0)..].iter().map(|field| field.ty));
        let mut types: Vec<String> = types.map(|ty| self.passed_type(ty)).collect();
        if self.structure(of).0.counts_arguments {
            types.push("f64".to_owned());
        }
        if !self.gives_called(of) {
            return (types, self.representation(fields[0].ty));
        }
        types.push(CALLER.to_owned());
        (types, self.called_type(of))
    }

    /// Whether calls of a kind of function give a `js::Called` or `js::CalledAs`.
    pub(super) fn gives_called(&self, of: StructId) -> bool {
        self.structure(of).0.settles || self.names.async_kinds.contains(&of)
    }

    /// Which of these.
    fn called_type(&self, of: StructId) -> String {
        self.called_as(self.settled_type(of))
    }

    /// The same for functions that return this.
    pub(super) fn called_as(&self, returns: Type) -> String {
        match returns {
            Type::Any | Type::Unknown | Type::Undefined => "js::Called".to_owned(),
            ty => format!("js::CalledAs::<{}>", self.representation(ty)),
        }
    }

    /// The type of what the promises are for that a kind of function returns.
    pub(super) fn settled_type(&self, of: StructId) -> Type {
        match self.structure(of).0.fields[0].ty {
            Type::Unknown | Type::Undefined => Type::Any,
            ty => ty,
        }
    }

    /// The value of a call of a kind of function for code that sees its promise, given the code of
    /// the call.
    pub(super) fn seen_from(&self, of: StructId, call: String) -> Ex {
        if !self.gives_called(of) {
            return returned(self.structure(of).0.fields[0].ty, call);
        }
        Ex::value(match self.settled_type(of) {
            Type::Any => format!("{call}.returned()?"),
            ty => {
                let value = returned(ty, "value".to_owned()).handed().owned();
                format!("{call}.into_task()?.object(|value| {value})")
            }
        })
    }

    /// Code for what a function of the kind `of` returns with `value`, which has a promise.
    pub(super) fn settled_result(&mut self, value: &Expression<'a>, of: StructId) -> String {
        let ty = self.settled_type(of);
        let name = self.called_type(of);
        let task = match awaits::called_kind(&self.module.analysis, value) {
            Some((call, from)) if self.structure(from).0.settles => {
                if self.settled_type(from) == ty {
                    return self.call_of_kind(call, "caller").unwrap_or_default();
                }
                self.call(call)
            }
            _ => {
                if let Some(call) = self.called_last(value, ty) {
                    let outer = self.passed_on.replace(call.node_id.get());
                    let called = self.call(call);
                    self.passed_on = outer;
                    return called.code;
                }
                self.passed_task(value)
            }
        };
        format!("{name}::task({}{})", task.code, self.turned(task.ty, ty))
    }

    /// The call that `value` is, if that calls an async function directly whose promise is for a value
    /// of type `ty`. The caller of the function that returns it can await that.
    fn called_last<'e>(
        &self,
        value: &'e Expression<'a>,
        ty: Type,
    ) -> Option<&'e CallExpression<'a>> {
        let Expression::CallExpression(it) = value.get_inner_expression() else {
            return None;
        };
        let (analysis, id) = (&self.module.analysis, it.node_id.get());
        let (place, function) = analysis.called(self.place, id)?;
        let direct = &self.graph.0[place].analysis.direct[&function];
        let is_async = direct.is_async() && !direct.is_generator() && !direct.is_value();
        let is_same = match direct.result() {
            Type::Unknown | Type::Undefined => ty == Type::Any,
            result => result == ty,
        };
        let is_known = analysis.gives_task(id) && self.names.passed_on.contains(&(place, function));
        (is_async && is_same && is_known).then_some(it)
    }

    /// Code after that for a `js::Task` for something of type `from`, which makes it one for what is
    /// of type `ty`.
    pub(super) fn turned(&self, from: Type, ty: Type) -> String {
        let from = match from {
            Type::Unknown | Type::Undefined => Type::Any,
            ty => ty,
        };
        let value = returned(from, "value".to_owned());
        match ty {
            _ if from == ty => String::new(),
            Type::Any => format!(".turned_any(|value| Ok({}))", value.handed().owned()),
            ty => {
                let value = value.represented_as(ty);
                format!(".turned(|value| Ok({value})){}", self.tracing(ty))
            }
        }
    }

    /// The Rust type of a parameter whose functions stay on the stack: one of its own for each
    /// function, so that `rustc` can make calls of it part of the code, where that ends. `symbol`
    /// is the parameter, of the module at `place`.
    pub(super) fn callable_type(&self, place: usize, symbol: SymbolId, ty: Type) -> String {
        let on_stack = &self.graph.0[place].analysis.on_stack;
        let form = if on_stack.any_function.contains(&symbol) {
            "dyn"
        } else {
            "impl"
        };
        let Type::Instance(ty) = ty else {
            return format!("&{form} js::Callable");
        };
        let (types, returns) = self.signature(ty.of);
        format!(
            "&{form} Fn({}) -> js::Completion<{returns}>",
            types.join(", ")
        )
    }

    /// The type of the `this` that calls pass, if a function of the kind uses it.
    fn receiver_type(field: &Field) -> Option<Type> {
        matches!(field.ty, Type::Instance(_)).then_some(field.ty)
    }

    /// The Rust type of a parameter of such a function.
    fn passed_type(&self, ty: Type) -> String {
        let reference = if ty.is_copied() { "" } else { "&" };
        format!("{reference}{}", self.representation(ty))
    }

    /// Whether a function is the one in a field that the program only calls.
    pub(super) fn is_called(&self, it: &Expression<'a>) -> bool {
        let structs = &self.module.analysis.structs;
        let ty = structs.types.get(&it.node_id());
        Code::of(it).is_some() && ty.is_some_and(|ty| structs.all[ty.of.0].called.is_some())
    }

    /// Lowers the functions of an object literal that become Rust functions. Returns what the
    /// object holds for them.
    pub(super) fn called_functions(&mut self, parts: &[Part<'_, 'a>], of: StructId) -> Vec<String> {
        let functions = parts.iter().filter_map(|part| match part {
            Part::Property(_, value) if self.is_called(value) => Some(*value),
            _ => None,
        });
        let functions: Vec<&Expression<'a>> = functions.collect();
        if functions.is_empty() {
            return Vec::new();
        }
        let analysis = &self.module.analysis;
        let frames = functions.iter().map(|it| analysis.frame_of[&it.node_id()]);
        let frames: Vec<_> = frames.collect();
        self.holders.extend(frames.iter().map(|it| (*it, of)));
        let values = if self.structure(of).0.has_captures {
            self.hold_captures(&frames, of)
        } else {
            self.held.insert(of, Vec::new());
            Vec::new()
        };
        for it in functions {
            self.typed_function(it, "");
        }
        values.into_iter().map(|(_, value)| value).collect()
    }

    /// Has the instances of a struct hold what these functions capture. Returns the names of the
    /// fields, and code for the values.
    fn hold_captures(&mut self, frames: &[FrameId], of: StructId) -> Vec<(String, String)> {
        let analysis = &self.module.analysis;
        let names = self.structure(of).1;
        let mut held: Vec<Held> = Vec::new();
        let mut values = Vec::new();
        for frame in frames {
            for &capture in &analysis.frames[frame.0].captures {
                if held.iter().any(|it| it.capture == capture) || self.is_itself(capture, of) {
                    continue;
                }
                let name = self.captured_name(capture);
                let mut field = name.clone();
                while names.has(&field) || held.iter().any(|it| it.field == field) {
                    field.push('_');
                }
                let (it, value) = self.hold(capture, &name, field);
                values.push((it.field.clone(), value));
                held.push(it);
            }
        }
        self.held.insert(of, held);
        values
    }

    /// Whether this is the constant that holds the only object of this kind, for functions in it.
    pub(super) fn is_itself(&self, capture: Capture, of: StructId) -> bool {
        let structs = &self.module.analysis.structs;
        let literal = match capture {
            Capture::Symbol(symbol) => structs.itselves.get(&symbol),
            _ => None,
        };
        let ty = literal.and_then(|it| structs.types.get(it));
        ty.is_some_and(|it| it.of == of)
    }

    /// How an object holds a variable, and code for its value there.
    fn hold(&self, capture: Capture, name: &str, field: String) -> (Held, String) {
        let copy = format!("{name}.clone()");
        let variable = match capture {
            Capture::Symbol(symbol) => self.variable(symbol),
            _ => None,
        };
        let (rust, links, is_copied, value) = if let Some(ty) = self.captured_instance(capture) {
            let is_cyclic = self.structure(ty.of).0.is_cyclic;
            let links = format!("links.instance(self.{field}.as_nullable());");
            let links = if is_cyclic { links } else { String::new() };
            (self.representation(Type::Instance(ty)), links, false, copy)
        } else if let Some(it) = variable.filter(|it| it.storage == Storage::Cell) {
            let ty = self.representation(it.stored());
            let value = format!("::std::cell::Cell::new({name}.get())");
            let ty = format!("::std::cell::Cell<{ty}>");
            (ty, String::new(), false, value)
        } else if !self.is_fixed(capture) {
            let links = format!("links.binding(&self.{field});");
            ("js::Binding".to_owned(), links, false, copy)
        } else if let Some(it) = variable.filter(|it| it.ty != Type::Any) {
            let value = Ex {
                ty: it.ty,
                ..Ex::reference(name.to_owned())
            };
            let is_copied = it.ty.is_copied();
            let value = value.represented_as(it.ty);
            (self.representation(it.ty), String::new(), is_copied, value)
        } else {
            let links = format!("links.any(&self.{field});");
            ("js::Value".to_owned(), links, false, copy)
        };
        let held = Held {
            capture,
            field,
            rust,
            links,
            is_copied,
        };
        (held, value)
    }

    /// A function expression that has no object. One that is [called](Self::is_called) becomes a
    /// Rust function, and nothing is its value.
    /// `key` is code for its name.
    pub(super) fn typed_function(&mut self, it: &Expression<'a>, key: &str) -> Option<Ex> {
        let code = Code::of(it)?;
        let analysis = &self.module.analysis;
        let (id, scoping) = (it.node_id(), &self.module.scoping);
        let ty = *analysis.structs.types.get(&id)?;
        let function = analysis.direct.get(&id)?;
        let (structure, names) = self.structure(ty.of);
        let settles = structure.settles;
        let counts_arguments = structure.counts_arguments;
        let called = structure.called;
        let called = called.map(|it| (it, names.new.clone(), public(structure)));
        let (is_cyclic, is_opened) = (structure.is_cyclic, structure.is_opened);
        let receiver = Self::receiver_type(&structure.fields[THIS]);
        let uses_this = analysis.structs.receivers.contains_key(&id);
        let fields: Vec<Type> = structure.fields.iter().map(|field| field.ty).collect();
        let frame = analysis.frame_of[&id];
        let is_on_stack = self.is_on_stack(id);
        let around = if is_on_stack {
            self.captured_around(id)
        } else {
            String::new()
        };
        let has_own_code = self.has_own_code(ty.of);
        let held = if has_own_code {
            self.holders.insert(frame, ty.of);
            self.hold_captures(&[frame], ty.of)
        } else {
            Vec::new()
        };
        let is_async = function.is_async();
        let kinds = &self.names.async_kinds;
        let is_of_async = self.gives_called(ty.of);
        let passes_on = awaits::passed_on(self.module, id).is_some_and(|it| kinds.contains(&it));
        let passes_on = passes_on && is_of_async && !settles;
        let body = Body {
            is_async,
            is_started: is_async,
            passes_on,
            settles: (settles && !is_async).then_some(ty.of),
            is_passed: is_on_stack || matches!(called, Some((Passed::Instance, ..))),
            returns: fields[0],
            receiver: receiver.filter(|_| uses_this),
            is_counted: function.counts_arguments,
            ..Body::PLAIN
        };
        let mut signature = Vec::new();
        // What an async function borrows, which has to last until it is done.
        let mut borrowed = Vec::new();
        if let Some(ty) = receiver {
            let name = if uses_this { "this" } else { "_" };
            signature.push(format!("{name}: {}", self.passed_type(ty)));
            if uses_this {
                borrowed.push("this".to_owned());
            }
        }
        let is_uncalled = analysis.structs.uncalled.contains(&id);
        let code = self.in_function(frame, body, |this| {
            let mut out = String::new();
            if is_uncalled {
                let given = fields[parameter_field(0)..].iter();
                signature.extend(given.map(|given| format!("_: {}", this.passed_type(*given))));
                return "js::uncalled()".to_owned();
            }
            if !borrowed.is_empty() {
                this.kept.names.push("held_this".to_owned());
            }
            if is_async && !analysis.frames[frame.0].captures.is_empty() {
                match called {
                    None => this.kept.names.push("call".to_owned()),
                    Some((Passed::Nothing, ..)) => {}
                    Some((Passed::Object, ..)) => borrowed.push("call".to_owned()),
                    Some((Passed::Instance, ..)) => borrowed.push("this".to_owned()),
                }
                if called.is_some() {
                    let names = borrowed.iter().map(|it| format!("held_{it}"));
                    this.kept.names.extend(names);
                }
            }
            for (index, given) in fields[parameter_field(0)..].iter().enumerate() {
                let symbol = function.parameters().get(index).copied();
                let Some(symbol) = symbol.filter(|it| !scoping.symbol_is_unused(*it)) else {
                    signature.push(format!("_: {}", this.passed_type(*given)));
                    continue;
                };
                let variable = this.variable(symbol);
                let is_same = variable.is_some_and(|it| it.stored() == *given && it.is_held());
                let is_reference = analysis.by_reference.contains(&symbol);
                if !is_async && is_same && is_reference != given.is_copied() {
                    let name = this.name(Capture::Symbol(symbol));
                    let is_mutated = scoping.symbol_is_mutated(symbol);
                    let mutable = if is_mutated { "mut " } else { "" };
                    signature.push(format!("{mutable}{name}: {}", this.passed_type(*given)));
                    continue;
                }
                let name = this.temporary(&format!("argument_{index}"));
                signature.push(format!("{name}: {}", this.passed_type(*given)));
                if !given.is_copied() {
                    borrowed.push(name.clone());
                    this.kept.names.push(format!("held_{name}"));
                }
                let value = if given.is_copied() {
                    returned(*given, name)
                } else {
                    Ex {
                        ty: *given,
                        ..Ex::reference(name)
                    }
                };
                this.declare_argument(symbol, &value, &mut out);
            }
            out.push_str(&this.code(None, None, code));
            out
        });
        if counts_arguments {
            let is_read = function.counts_arguments && !is_uncalled;
            let name = if is_read { "argument_count" } else { "_" };
            signature.push(format!("{name}: f64"));
        }
        if is_of_async {
            signature.push(format!("caller: {CALLER}"));
        }
        let called_type = self.called_type(ty.of);
        if is_on_stack {
            let (_, returns) = self.signature(ty.of);
            let code = format!(
                "|{}| -> js::Completion<{returns}> {{ {around} {code} }}",
                signature.join(", ")
            );
            return Some(Ex {
                is_closure: true,
                ..Ex::instance(code, ty)
            });
        }
        if let Some((passed, name, public)) = called {
            let passed = match passed {
                Passed::Nothing => String::new(),
                Passed::Object => {
                    let of = self.holders[&frame];
                    format!("call: &{}<{}>,", of.instance(), self.type_name(of))
                }
                Passed::Instance => {
                    let this = self.receiver_of(self.own_frame())?;
                    format!(
                        "this: &{}<{}>,",
                        this.of.instance(),
                        self.type_name(this.of)
                    )
                }
            };
            let (_, returns) = self.signature(ty.of);
            let code = if is_async {
                started(&code, String::new(), &borrowed, Some(&called_type))
            } else {
                code
            };
            let item = format!(
                "\n{public}fn {name}({passed} {}) -> js::Completion<{returns}> {{
                    let _depth = js::Depth::enter()?; {code}
                }}\n",
                signature.join(", ")
            );
            self.items.push_str(&item);
            return None;
        }
        if has_own_code {
            let (name, new) = (self.type_name(ty.of), self.maker(ty.of));
            let public = public(self.structure(ty.of).0);
            let returns = self.representation(fields[0]);
            let item = format!(
                "\n{public}fn {}(call: &{name}, {}) -> js::Completion<{returns}> {{
                    let _depth = js::Depth::enter()?; {code}
                }}\n",
                new.rsplit("::").next().unwrap_or_default(),
                signature.join(", ")
            );
            self.items.push_str(&item);
            let values = held.into_iter();
            let mut values: Vec<_> = values.map(|(name, it)| format!("{name}: {it}")).collect();
            if is_cyclic {
                values.push("header: js::Header::new()".to_owned());
            }
            let code = format!("js::Instance::new({name} {{ {} }})", values.join(", "));
            return Some(Ex::instance(code, ty));
        }
        let captures = &analysis.frames[frame.0].captures;
        let code = if is_async {
            let mut kept = String::new();
            if !captures.is_empty() {
                let values = self.captured_values(captures).len();
                let instances = self.captured_instances(captures).len();
                let bindings = captures.len() - values - instances;
                let _ = write!(
                    kept,
                    "let call = call.owned::<{bindings}, {values}, {instances}>(); "
                );
            }
            started(&code, kept, &borrowed, is_of_async.then_some(&*called_type))
        } else if is_of_async && !passes_on && !settles {
            format!("Ok(js::Called::value((|| -> js::Completion<js::Value> {{ {code} }})()?))")
        } else {
            code
        };
        let name = self.type_name(ty.of);
        let mut header = String::new();
        if is_cyclic {
            header.push_str("header: js::Header::new(),");
        }
        if is_opened {
            let (kind, length) = match it.get_inner_expression() {
                Expression::FunctionExpression(it) => (
                    function_kind(it, crate::methods::is_method(it)),
                    length(&it.params),
                ),
                Expression::ArrowFunctionExpression(it) => {
                    let kind = if it.r#async { "Async" } else { "Method" };
                    (kind, length(&it.params))
                }
                _ => return None,
            };
            let _ = write!(
                header,
                "face: ::std::default::Default::default(),
                about: const {{ &js::FunctionAbout {{
                    kind: js::FunctionKind::{kind}, name: || {key}, length: {length},
                }} }},"
            );
        }
        let code = format!(
            "js::Instance::new({name} {{ {header}
                captures: js::Captures::new({}, [{}], [{}]),
                code: |call, {}| {{ let _depth = js::Depth::enter()?; {code} }} }})",
            self.captured_bindings(captures),
            self.captured_values(captures).join(", "),
            self.captured_instances(captures).join(", "),
            signature.join(", ")
        );
        Some(Ex::instance(code, ty))
    }

    /// A function of the kind `of` that resolves or rejects a promise without an object, which the
    /// variable `promise` refers to.
    pub(super) fn settling_function(
        &self,
        of: StructId,
        promised: StructId,
        promise: &str,
        is_reject: bool,
    ) -> String {
        let structure = self.structure(of).0;
        let (types, _) = self.signature(of);
        let ty = structure.fields[parameter_field(0)].ty;
        let at = usize::from(Self::receiver_type(&structure.fields[THIS]).is_some());
        let signature: Vec<String> = types
            .iter()
            .enumerate()
            .map(|(index, ty)| {
                let name = if index == at { "value" } else { "_" };
                format!("{name}: {ty}")
            })
            .collect();
        let value = if ty.is_copied() {
            returned(ty, "value".to_owned())
        } else {
            Ex {
                ty,
                ..Ex::reference("value".to_owned())
            }
        };
        let to = self.promised_type(promised);
        let settle = if is_reject {
            format!("reject({})", value.handed().owned())
        } else if to == Type::Any {
            format!("resolve_any({})", value.handed().owned())
        } else {
            format!("resolve({})", value.represented_as(to))
        };
        let result = if self.gives_called(of) {
            "js::Called::value(js::Value::Undefined)".to_owned()
        } else {
            Ex::undefined().represented_as(structure.fields[0].ty)
        };
        let mut header = String::new();
        if structure.is_cyclic {
            header.push_str("header: js::Header::new(),");
        }
        if structure.is_opened {
            header.push_str(
                "face: ::std::default::Default::default(),
                about: const { &js::FunctionAbout {
                    kind: js::FunctionKind::Method, name: || js::key!(\"\"), length: 1,
                } },",
            );
        }
        format!(
            "js::Instance::new({} {{ {header}
                captures: js::Captures::new([], [], [js::Kept::of_cyclic({promise}.as_nullable())]),
                code: |call, {}| {{
                    let [promise] = call.instances::<1>();
                    promise.instance::<js::Promised<{}>>().{settle};
                    Ok({result})
                }} }})",
            self.type_name(of),
            signature.join(", "),
            self.representation(to),
        )
    }

    /// A call of a function that has no object.
    pub(super) fn function_call(&mut self, it: &CallExpression<'a>) -> Option<Ex> {
        let (ty, returns) = self.module.analysis.called_value(it)?;
        if !self.gives_called(ty.of) {
            return Some(returned(returns, self.call_of_kind(it, "")?));
        }
        let id = it.node_id.get();
        let settled = self.settled_type(ty.of);
        if self.module.analysis.is_joined(id) {
            let code = self.call_of_kind(it, "None")?;
            let task = Ex::value(format!("{code}.into_task()?{}", self.tracing(settled)));
            return Some(Ex {
                ty: settled,
                ..task
            });
        }
        if self.awaited.contains(&id) {
            let called = self.call_of_kind(it, "Some(coroutine.handle())")?;
            let method = match settled {
                Type::Any => "call_value",
                _ => "call_as",
            };
            let future = self.keeping(id, &format!("coroutine.{method}({called})"));
            return Some(returned(settled, format!("{future}.await?")));
        }
        let code = self.call_of_kind(it, "None")?;
        Some(self.seen_from(ty.of, code))
    }

    /// Whether a function that is called stays in the field that it was read from until the call
    /// returns, as do the instances around that field.
    fn stays_in_field(&self, callee: &Expression<'a>) -> bool {
        let object = match callee {
            Expression::StaticMemberExpression(it) if !it.optional => &it.object,
            Expression::PrivateFieldExpression(it) if !it.optional => &it.object,
            Expression::ThisExpression(_) => return true,
            Expression::Identifier(it) => {
                let variable = self.symbol(it).and_then(|it| self.variable(it));
                return variable.is_some_and(|it| it.storage == Storage::Local);
            }
            _ => return false,
        };
        let node = callee.node_id();
        self.module.analysis.unchanged.contains(&node) && self.stays_in_field(object)
    }

    /// The code of a call of a function that has no object. If its kind can be async, `caller` is
    /// the coroutine that awaits the call.
    pub(super) fn call_of_kind(&mut self, it: &CallExpression<'a>, caller: &str) -> Option<String> {
        let (ty, _) = self.module.analysis.called_value(it)?;
        let fields = &self.structure(ty.of).0.fields;
        let has_this = Self::receiver_type(&fields[THIS]).is_some();
        let parameters: Vec<Type> = fields.iter().map(|field| field.ty).collect();
        let parameters = &parameters[parameter_field(0)..];
        let arguments = it.arguments.iter().map(argument_expression);
        let arguments: Vec<&Expression<'a>> = arguments.collect();
        let source = quote(&self.describe(&it.callee));
        let (structure, names) = self.structure(ty.of);
        let method = structure.called;
        let counts_arguments = structure.counts_arguments;
        let method = method.map(|it| (it, self.item(structure.module, &names.new)));

        let mut code = String::from("{ ");
        let (this, mut callee) = if method.is_some() {
            let (this, _) = self.receiver(it, &arguments, &mut code)?;
            (Some(this), Ex::reference(String::new()))
        } else if has_this {
            let (this, callee) = self.receiver_and_function(it, &arguments, &mut code)?;
            (Some(this), callee)
        } else {
            (None, self.expression(&it.callee))
        };
        let is_closure = callee.is_closure;
        let mut is_nullable =
            !is_closure && matches!(callee.ty, Type::Instance(ty) if ty.is_nullable);
        self.keep(&mut callee, &arguments);
        // Something could take it out of where it is while it runs.
        let is_kept = matches!(callee.kind, Kind::Variable(_) | Kind::Reference) && callee.is_pure;
        let function = if is_kept && !(is_nullable && it.optional) {
            callee.code
        } else {
            let stays = callee.kind == Kind::Reference && self.stays_in_field(&it.callee);
            let (value, known) = if stays {
                (callee.code, "known_ref")
            } else {
                (callee.owned(), "known")
            };
            let name = self.temporary("callee");
            let _ = write!(code, "let {name} = {value};");
            if is_nullable && it.optional {
                let stop = self.stop_chain();
                let _ = write!(
                    code,
                    "if {name}.is_nullish() {{ {stop} }} let {name} = {name}.{known}();"
                );
                is_nullable = false;
            }
            name
        };
        let mut passed = Vec::new();
        let operands = self.operands(&arguments);
        for (index, parameter) in parameters.iter().enumerate() {
            let undefined = Ex::undefined();
            let argument = operands.get(index).unwrap_or(&undefined);
            passed.push(passed_as(argument, *parameter));
        }
        let count = counts_arguments.then(|| f64_literal(arguments.len()));
        let extra = operands.get(parameters.len()..).unwrap_or_default();
        let extra = extra.iter().filter(|it| !it.is_pure);
        let extra: Vec<String> = extra
            .map(|it| format!("{{ let _ = {}; }}", it.code))
            .collect();
        let is_plain = extra.is_empty() && !(is_nullable && operands.iter().any(|it| !it.is_pure));
        let called = |function: &str, passed: &[String]| {
            let caller = Some(caller.to_owned()).filter(|it| !it.is_empty());
            let caller: Vec<String> = count.iter().cloned().chain(caller).collect();
            if is_closure {
                let passed = passed.iter().chain(&caller).map(String::as_str);
                return format!("{function}({})?", passed.collect::<Vec<_>>().join(", "));
            }
            if let Some((given, method)) = &method {
                let object = this.as_deref().unwrap_or_default();
                let given = match given {
                    Passed::Nothing => None,
                    Passed::Instance | Passed::Object => Some(object.to_owned()),
                };
                let this = this.iter().filter(|_| has_this);
                let passed = given.iter().chain(this).chain(passed).chain(&caller);
                let passed = passed.map(String::as_str);
                return format!("{method}({})?", passed.collect::<Vec<_>>().join(", "));
            }
            let start = self.code_of(ty.of, function);
            let passed = std::iter::once(&start).chain(&this).chain(passed);
            let passed = passed.chain(&caller).map(String::as_str);
            let passed: Vec<&str> = passed.collect();
            format!("{})?", passed.join(", "))
        };
        let look = format!("let function = {function}.callable({source})?;");
        let _ = match (is_plain, is_nullable) {
            (true, false) => write!(code, "{} }}", called(&function, &passed)),
            (true, true) => write!(code, "{look} {} }}", called("function", &passed)),
            (false, _) => {
                // What is passed is evaluated before the function is looked at.
                let names: Vec<String> = (0..passed.len())
                    .map(|index| self.temporary(&format!("passed_{index}")))
                    .collect();
                let mut patterns = names.clone();
                patterns.resize(names.len() + extra.len(), "_".to_owned());
                passed.extend(extra);
                let (function, look) = if is_nullable {
                    ("function", &*look)
                } else {
                    (&*function, "")
                };
                write!(
                    code,
                    "match ({},) {{ ({},) => {{ {look} {} }} }} }}",
                    passed.join(", "),
                    patterns.join(", "),
                    called(function, &names)
                )
            }
        };
        Some(code)
    }

    /// A Rust closure that calls the function of type `ty` that `function` holds, for a method of a
    /// list. See [`Self::closure`].
    pub(super) fn closure_of_kind(
        &mut self,
        function: &str,
        ty: InstanceType,
        given: &[Type],
        is_lent: &dyn Fn(usize) -> bool,
        whole: &Ex,
        (results, returns): (Results, Type),
    ) -> String {
        let fields = &self.structure(ty.of).0.fields;
        let parameters: Vec<Type> = fields[parameter_field(0)..]
            .iter()
            .map(|it| it.ty)
            .collect();
        let mut signature = Vec::new();
        let mut passed = vec![self.code_of(ty.of, function)];
        for (index, ty) in given.iter().enumerate() {
            let mut representation = self.representation(*ty);
            if is_lent(index) {
                representation.insert(0, '&');
            }
            let Some(parameter) = parameters.get(index) else {
                signature.push(format!("_: {representation}"));
                continue;
            };
            let name = self.temporary(&format!("argument_{index}"));
            signature.push(format!("{name}: {representation}"));
            let value = match ty {
                ty if !is_lent(index) => returned(*ty, name),
                ty if ty.is_copied() => returned(*ty, format!("(*{name})")),
                ty => lent(*ty, name),
            };
            passed.push(passed_as(&value.simple(), *parameter));
        }
        for (index, parameter) in parameters.iter().enumerate().skip(given.len()) {
            // `sort` doesn't pass its array.
            let undefined = Ex::undefined();
            let is_whole = index == given.len() && results != Results::Number;
            passed.push(passed_as(
                if is_whole { whole } else { &undefined },
                *parameter,
            ));
        }
        if self.structure(ty.of).0.counts_arguments {
            let count = given.len() + usize::from(results != Results::Number);
            passed.push(f64_literal(count));
        }
        if self.gives_called(ty.of) {
            passed.push("None".to_owned());
        }
        let code = format!("{})?", passed.join(", "));
        let value = self.seen_from(ty.of, code);
        let value = match results {
            Results::Condition => value.condition(),
            Results::Nothing => format!("{{ let _ = {}; js::Value::Undefined }}", value.code),
            Results::Value | Results::Number => value.represented_as(returns),
        };
        let returns = self.representation(returns);
        let signature = signature.join(", ");
        format!("|{signature}| -> js::Completion<{returns}> {{ Ok({value}) }}")
    }

    /// A closure that starts an async function for each element of a list, whose promises are
    /// `js::Task`s. It takes what [`closure`](Self::closure) does. What the function captures is
    /// kept in a variable, which goes in `out`. Also returns the type of what the promises are for.
    pub(super) fn async_closure(
        &mut self,
        it: &Expression<'a>,
        given: &[Type],
        is_lent: &dyn Fn(usize) -> bool,
        whole: &Ex,
        out: &mut String,
    ) -> Option<(String, Type)> {
        let analysis = &self.module.analysis;
        let (id, scoping) = (it.node_id(), &self.module.scoping);
        let code = Code::of(it)?;
        let function = &analysis.direct[&id];
        let frame = analysis.frame_of[&id];
        let captures = &analysis.frames[frame.0].captures;
        let returns = function.result();
        let mut kept = String::new();
        if !captures.is_empty() {
            let (bindings, values, instances) = (
                self.captured_bindings(captures),
                self.captured_values(captures),
                self.captured_instances(captures),
            );
            let name = self.temporary("captures");
            let (values_count, instances_count) = (values.len(), instances.len());
            let _ = write!(
                out,
                "let {name} = js::Captures::new({bindings}, [{}], [{}]);",
                values.join(", "),
                instances.join(", ")
            );
            let _ = write!(
                kept,
                "let call = {name}.owned::<{}, {values_count}, {instances_count}>(); ",
                captures.len() - values_count - instances_count
            );
        }
        let whole_index = given.len();
        let mut types: Vec<(Type, bool)> = given.iter().copied().zip((0..).map(is_lent)).collect();
        types.push((whole.ty, false));
        let body = Body {
            is_async: true,
            is_started: true,
            returns,
            ..Body::PLAIN
        };
        let mut signature = Vec::new();
        let mut borrowed = Vec::new();
        let code = self.in_function(frame, body, |this| {
            let mut out = String::new();
            if !captures.is_empty() {
                this.kept.names.push("call".to_owned());
            }
            for (index, (ty, is_lent)) in types.into_iter().enumerate() {
                let is_whole = index == whole_index;
                let mut representation = this.representation(ty);
                if is_lent {
                    representation.insert(0, '&');
                }
                let symbol = function.parameters().get(index).copied();
                let Some(symbol) = symbol.filter(|it| !scoping.symbol_is_unused(*it)) else {
                    if !is_whole {
                        signature.push(format!("_: {representation}"));
                    }
                    continue;
                };
                let name = this.temporary(&format!("argument_{index}"));
                if is_whole {
                    let _ = write!(kept, "let {name} = {}; ", whole.code);
                } else {
                    signature.push(format!("{name}: {representation}"));
                }
                let value = if ty.is_copied() {
                    if is_lent {
                        let _ = write!(kept, "let {name} = *{name}; ");
                    }
                    returned(ty, name)
                } else {
                    borrowed.push((name.clone(), is_lent));
                    this.kept.names.push(format!("held_{name}"));
                    Ex {
                        ty,
                        ..Ex::reference(name)
                    }
                };
                this.declare_argument(symbol, &value, &mut out);
            }
            out.push_str(&this.code(None, None, code));
            out
        });
        let any = match returns {
            Type::Any | Type::Unknown => "_any",
            _ => "",
        };
        let tracing = self.tracing(returns);
        let task = if code.contains("coroutine") {
            let mut lent = String::new();
            for (name, is_lent) in &borrowed {
                let clone = if *is_lent { ".clone()" } else { "" };
                let _ = write!(kept, "let held_{name} = {name}{clone}; ");
                let _ = write!(lent, "let {name} = &held_{name}; ");
            }
            format!(
                "js::Task::start{any}(move |coroutine| async move {{ {lent} {code} }}){tracing}"
            )
        } else {
            for (name, _) in borrowed.iter().filter(|(_, is_lent)| !is_lent) {
                let _ = write!(kept, "let {name} = &{name}; ");
            }
            format!("js::Task::run{any}(async {{ {code} }}){tracing}")
        };
        let closure = format!(
            "|{}| {{ let _depth = js::Depth::enter()?; {kept} Ok({task}) }}",
            signature.join(", ")
        );
        Some((closure, returns))
    }

    /// Declares the variable of a parameter that gets `value`, which is a reference unless its type
    /// is copied.
    fn declare_argument(&mut self, symbol: SymbolId, value: &Ex, out: &mut String) {
        let variable = self.variable(symbol);
        self.declare_early(symbol, out);
        let is_reference = self.module.analysis.by_reference.contains(&symbol);
        if is_reference && variable.is_some_and(Variable::is_held) {
            let name = self.name(Capture::Symbol(symbol));
            let is_same = variable.is_some_and(|it| it.stored() == value.ty);
            let code = if is_same && !value.ty.is_copied() {
                value.code.clone()
            } else if let (Type::Mixed(_), Some(Type::Instance(ty))) =
                (value.ty, variable.map(|it| it.ty))
            {
                value.declared_part(ty)
            } else {
                let ty = variable.map_or(Type::Any, |it| it.ty);
                format!("&{}", self.as_function(value, ty).represented_as(ty))
            };
            let _ = writeln!(out, "let {name} = {code};");
        } else {
            self.declare(symbol, &value.clone().simple(), out);
        }
    }

    /// Evaluates the object of `object.method(…)`, whose function uses `this`, in `code`. Returns
    /// what to pass as `this`, and the function.
    fn receiver_and_function(
        &mut self,
        it: &CallExpression<'a>,
        arguments: &[&Expression<'a>],
        code: &mut String,
    ) -> Option<(String, Ex)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let mut field = self.instance_field(&member.object, &member.property.name)?;
        let (name, ty) = self.receiver(it, arguments, code)?;
        field.object = ty;
        let function = field.get(&name);
        Some((name, self.narrowed(function, member.node_id.get())))
    }

    /// Evaluates the object of `object.method(…)` in `code`, and returns the variable with it.
    fn receiver(
        &mut self,
        it: &CallExpression<'a>,
        arguments: &[&Expression<'a>],
        code: &mut String,
    ) -> Option<(String, InstanceType)> {
        let (object, is_optional, property) = match &it.callee {
            Expression::StaticMemberExpression(it) => {
                (&it.object, it.optional, it.property.name.to_string())
            }
            Expression::PrivateFieldExpression(it) => (
                &it.object,
                it.optional,
                format!("#{}", untyped_name(&it.field.name)),
            ),
            _ => return None,
        };
        let mut object = self.object_of(object, is_optional);
        self.keep(&mut object, arguments);
        let Type::Instance(ty) = object.ty else {
            return None;
        };
        // As for the function.
        let is_kept = matches!(object.kind, Kind::Variable(_) | Kind::Reference) && object.is_pure;
        let name = self.temporary("receiver");
        let value = if is_kept && !ty.is_nullable {
            object.by_ref()
        } else {
            format!("&{}", object.owned())
        };
        let _ = write!(code, "let {name} = {value};");
        if ty.is_nullable {
            let property = quote(&property);
            let _ = write!(code, "let {name} = {name}.reading({property})?;");
        }
        let ty = InstanceType {
            is_nullable: false,
            ..ty
        };
        Some((name, ty))
    }
}

/// Starts the code of an async function, which uses the references `borrowed` and what `kept`
/// makes for it. If calls can be awaited without a promise, they give a `called`.
fn started(code: &str, mut kept: String, borrowed: &[String], called: Option<&str>) -> String {
    if !code.contains("coroutine") {
        return match called {
            Some(called) => format!("Ok({called}::run(async {{ {code} }}))"),
            None => format!("js::async_function_run(async {{ {code} }})"),
        };
    }
    let mut lent = String::new();
    for name in borrowed {
        let _ = write!(kept, "let held_{name} = {name}.clone(); ");
        let _ = write!(lent, "let {name} = &held_{name}; ");
    }
    let body = format!("move |coroutine| async move {{ {lent} {code} }}");
    match called {
        Some(called) => format!("{kept} Ok({called}::suspends(caller, {body}))"),
        None => format!("{kept} js::async_function_start({body})"),
    }
}

/// An argument for a parameter of type `ty` of a function that has no object.
pub(super) fn passed_as(argument: &Ex, ty: Type) -> String {
    match (ty, argument.ty) {
        (ty, _) if ty.is_copied() => argument.represented_as(ty),
        (Type::Instance(to), Type::Instance(from)) if to == from => argument.by_ref(),
        (Type::Mixed(to), Type::Mixed(from)) if to == from => argument.by_ref(),
        (Type::BuiltIn(to), Type::BuiltIn(from)) if to == from => argument.own_ref(),
        (Type::String, Type::String) | (Type::OptionalString, Type::OptionalString) => {
            argument.string_ref()
        }
        (Type::Any, _) => argument.clone().mixed_handed().by_ref(),
        (ty, _) => format!("&{}", argument.represented_as(ty)),
    }
}

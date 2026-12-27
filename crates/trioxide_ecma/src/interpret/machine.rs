//! Runs compiled source text.

use std::rc::Rc;

use super::{
    code::{
        BinaryOp, Code, Compiled, HandlerKind, Layout, LayoutKind, MethodKind, Op, Place, Prefix,
        SuperBase, Target, Template, VariableKind,
    },
    declarations, evaluate_directly, is_eval,
};
use crate::{
    Abrupt, Binding, Call, Callee, Completion, Coroutine, Disposables, FieldDefinition,
    FunctionKind, Iterator, Object, PrivateElement, PrivateName, PropertyEnumerator, PropertyKey,
    StatementCompletion, StringBuilder, Throw, Value, builtins::regexp::regexp_create,
    environment::Slot, error, realm::intrinsics, sloppy,
};

/// A scope that code runs in.
#[derive(Debug, Clone)]
pub(super) struct Scope {
    pub(super) binding: Binding,
    pub(super) layout: Rc<Layout>,
}

impl Scope {
    fn name(&self, slot: u16) -> Rc<str> {
        self.layout.variables.borrow()[usize::from(slot)]
            .name
            .clone()
    }

    /// The value of a variable.
    fn get(&self, slot: u16) -> Completion {
        match self.layout.kind {
            LayoutKind::Single => self.binding.get(&self.name(slot)),
            LayoutKind::Outside => crate::call(&self.accessor(slot, 0), &Value::Undefined, &[]),
            _ => match self.binding.slot(slot.into()).initialized() {
                Some(value) => Ok(value),
                None => self.binding.slot(slot.into()).get(&self.name(slot)),
            },
        }
    }

    /// The same, if that only takes looking at a slot.
    #[inline]
    fn peek(&self, slot: u16) -> Option<Value> {
        let is_plain = self.layout.kind == LayoutKind::Slots;
        is_plain.then(|| self.binding.slot(slot.into()).initialized())?
    }

    /// Assigns a variable that isn't constant.
    pub(super) fn set(&self, slot: u16, value: Value) -> Completion<()> {
        match self.layout.kind {
            LayoutKind::Single => self.binding.set(&self.name(slot), value),
            LayoutKind::Outside => {
                crate::call(&self.accessor(slot, 1), &Value::Undefined, &[value]).map(drop)
            }
            _ => {
                let own = self.binding.slot(slot.into());
                if own.initialized().is_none() {
                    return own.set(&self.name(slot), value);
                }
                own.set("", value)
            }
        }
    }

    /// One of the functions of a compiled function's variable.
    fn accessor(&self, slot: u16, which: usize) -> Value {
        self.binding.slot(usize::from(slot) * 2 + which).value()
    }
}

/// Why the code stopped running for now.
pub(super) enum Exit {
    Return(Value),
    Throw(Throw),
    /// The parameters of a generator are bound.
    Start,
    Await(Value),
    Yield(Value),
    Delegate(Value),
    CloseIterator(Box<Iterator>, Abrupt),
    Dispose(Rc<Disposables>, StatementCompletion),
}

/// An abrupt completion.
#[derive(Debug, Clone)]
enum Exiting {
    Throw(Value),
    Return(Value),
    /// To a target in the handler with this number.
    Leave(u16, Target),
}

impl Exiting {
    /// The completion, for operations that only look at its type.
    fn to_abrupt(&self) -> Abrupt {
        match self {
            Self::Throw(value) => Abrupt::Throw(value.clone()),
            Self::Return(value) => Abrupt::Return(value.clone()),
            Self::Leave(..) => Abrupt::Break(0),
        }
    }

    /// What is left of the completion after an operation that can replace it by an error.
    fn after(self, completion: StatementCompletion) -> Self {
        match completion {
            Err(Abrupt::Throw(value)) => Self::Throw(value),
            _ => self,
        }
    }
}

impl From<Throw> for Exiting {
    fn from(throw: Throw) -> Self {
        Self::Throw(throw.into_value())
    }
}

#[derive(Debug, Clone, Copy)]
struct Handler {
    kind: HandlerKind,
    target: Target,
    depths: Depths,
}

/// How many of everything there were when a handler was added.
#[derive(Debug, Clone, Copy)]
struct Depths {
    stack: usize,
    scopes: usize,
    iterators: usize,
    enumerators: usize,
    lists: usize,
    references: usize,
    completions: usize,
    disposables: usize,
    classes: usize,
}

/// A variable that was found by its name.
#[derive(Debug, Clone)]
pub(super) enum Reference {
    Slot(Scope, u16, VariableKind),
    Single(Binding, VariableKind),
    /// A property of the object of a `with` statement.
    With(Value),
    /// One that a direct `eval` declared.
    Evaluated(Value),
    /// A global variable, and whether there was one.
    Global(bool),
}

impl Reference {
    /// The value of a variable in a scope, which isn't a property of an object.
    pub(super) fn variable(&self, key: &PropertyKey) -> Option<Completion> {
        match self {
            Self::Slot(scope, slot, _) => Some(scope.get(*slot)),
            Self::Single(binding, _) => Some(binding.get(&key.to_js_string().to_string())),
            _ => None,
        }
    }
}

/// The elements of a class that is being defined.
#[derive(Default)]
struct ClassBuilder {
    fields: Vec<FieldDefinition>,
    methods: Vec<(PrivateName, PrivateElement)>,
    static_methods: Vec<(PrivateName, PrivateElement)>,
    statics: Vec<Static>,
}

enum Static {
    Field(FieldDefinition),
    Block(Object),
}

/// A function's code in progress.
pub(super) struct Machine {
    code: Rc<Code>,
    next: usize,
    stack: Vec<Value>,
    scopes: Vec<Scope>,
    function: Option<Object>,
    this: Value,
    arguments: Box<[Value]>,
    new_target: Option<Object>,
    handlers: Vec<Handler>,
    iterators: Vec<Iterator>,
    enumerators: Vec<PropertyEnumerator>,
    lists: Vec<Vec<Option<Value>>>,
    references: Vec<(Reference, u32)>,
    /// What `finally` blocks go on with, and the script's value before them.
    completions: Vec<(Option<Exiting>, Value)>,
    disposables: Vec<Rc<Disposables>>,
    classes: Vec<ClassBuilder>,
    /// The value of a script so far.
    completion: Value,
    /// What the code goes on with after it was suspended, if not with a value.
    resumed: Option<Exiting>,
    /// Whether the code goes on with a value.
    takes_value: bool,
}

impl Machine {
    pub(super) fn new(code: Rc<Code>, scopes: Vec<Scope>) -> Self {
        Self {
            code,
            next: 0,
            stack: Vec::with_capacity(16),
            scopes,
            function: None,
            this: Value::Undefined,
            arguments: Box::default(),
            new_target: None,
            handlers: Vec::new(),
            iterators: Vec::new(),
            enumerators: Vec::new(),
            lists: Vec::new(),
            references: Vec::new(),
            completions: Vec::new(),
            disposables: Vec::new(),
            classes: Vec::new(),
            completion: Value::Undefined,
            resumed: None,
            takes_value: false,
        }
    }

    fn of(call: &Call<'_>) -> Self {
        let captures = crate::function::captures_of(call.function).expect("made here");
        let (first, scopes) = captures.split_first().expect("made here");
        let code: Rc<Code> = first.held().expect("made here");
        let scopes = scopes.iter().zip(code.outer.iter());
        let mut all = Vec::with_capacity(scopes.len() + 4);
        all.extend(scopes.map(|(binding, layout)| Scope {
            binding: binding.clone(),
            layout: layout.clone(),
        }));
        let this = if code.is_strict || code.is_arrow || matches!(call.this, Value::Object(_)) {
            call.this.clone()
        } else {
            sloppy::this_value(call.this)
        };
        Self {
            function: Some(call.function.clone()),
            this,
            arguments: call.arguments.into(),
            new_target: call.new_target.cloned(),
            ..Self::new(code, all)
        }
    }

    /// Runs the code of a script or `eval`.
    pub(super) fn run_script(mut self) -> Completion {
        match self.run() {
            Exit::Return(value) => Ok(value),
            Exit::Throw(throw) => Err(throw),
            _ => unreachable!("scripts can't suspend"),
        }
    }

    fn depths(&self) -> Depths {
        Depths {
            stack: self.stack.len(),
            scopes: self.scopes.len(),
            iterators: self.iterators.len(),
            enumerators: self.enumerators.len(),
            lists: self.lists.len(),
            references: self.references.len(),
            completions: self.completions.len(),
            disposables: self.disposables.len(),
            classes: self.classes.len(),
        }
    }

    fn restore(&mut self, depths: Depths) {
        self.stack.truncate(depths.stack);
        self.scopes.truncate(depths.scopes);
        self.iterators.truncate(depths.iterators);
        self.enumerators.truncate(depths.enumerators);
        self.lists.truncate(depths.lists);
        self.references.truncate(depths.references);
        self.completions.truncate(depths.completions);
        self.disposables.truncate(depths.disposables);
        self.classes.truncate(depths.classes);
    }

    /// Runs until the code ends or suspends.
    pub(super) fn run(&mut self) -> Exit {
        let mut exiting = self.resumed.take();
        loop {
            if let Some(exiting) = exiting.take()
                && let Some(exit) = self.unwind(exiting)
            {
                return exit;
            }
            match self.execute() {
                Ok(Exit::Return(value)) => exiting = Some(Exiting::Return(value)),
                Ok(exit) => return exit,
                Err(throw) => exiting = Some(throw.into()),
            }
        }
    }

    /// Goes on after the code suspended.
    pub(super) fn resume(&mut self, with: StatementCompletion<Value>) {
        match with {
            Ok(value) if self.takes_value => self.stack.push(value),
            Err(Abrupt::Throw(value)) => self.resumed = Some(Exiting::Throw(value)),
            Err(Abrupt::Return(value)) => self.resumed = Some(Exiting::Return(value)),
            // What was interrupted goes on.
            Ok(_) | Err(Abrupt::Break(_) | Abrupt::Continue(_)) => {}
        }
    }

    /// Finds where the code goes on after an abrupt completion.
    fn unwind(&mut self, mut exiting: Exiting) -> Option<Exit> {
        loop {
            let floor = match exiting {
                Exiting::Leave(handler, _) => handler.into(),
                _ => 0,
            };
            if self.handlers.len() <= floor {
                return match exiting {
                    Exiting::Throw(value) => Some(Exit::Throw(Throw::new(value))),
                    Exiting::Return(value) => Some(Exit::Return(value)),
                    Exiting::Leave(_, target) => {
                        let mark = self.handlers.last().expect("there is a mark to go to");
                        let depths = mark.depths;
                        self.restore(depths);
                        self.next = target as usize;
                        None
                    }
                };
            }
            let handler = self.handlers.pop().expect("there is one");
            self.restore(handler.depths);
            match (handler.kind, &exiting) {
                (HandlerKind::Catch, Exiting::Throw(value)) => {
                    self.stack.push(value.clone());
                    self.next = handler.target as usize;
                    return None;
                }
                (HandlerKind::Catch | HandlerKind::Mark | HandlerKind::Step, _) => {}
                (HandlerKind::Finally, _) => {
                    let completion = std::mem::take(&mut self.completion);
                    self.completions.push((Some(exiting), completion));
                    self.next = handler.target as usize;
                    return None;
                }
                (HandlerKind::Iterator, _) => {
                    let iterator = self.iterators.pop().expect("the handler's");
                    if !iterator.done {
                        let closed = iterator.close_after(Err(exiting.to_abrupt()));
                        exiting = exiting.after(closed);
                    }
                }
                (HandlerKind::AsyncIterator, _) => {
                    let iterator = self.iterators.pop().expect("the handler's");
                    if !iterator.done {
                        let abrupt = exiting.to_abrupt();
                        self.resumed = Some(exiting);
                        self.takes_value = false;
                        return Some(Exit::CloseIterator(Box::new(iterator), abrupt));
                    }
                }
                (HandlerKind::Disposables, _) => {
                    let resources = self.disposables.pop().expect("the handler's");
                    let disposed = resources.dispose(Err(exiting.to_abrupt()));
                    exiting = exiting.after(disposed);
                }
                (HandlerKind::AsyncDisposables, _) => {
                    let resources = self.disposables.pop().expect("the handler's");
                    let abrupt = exiting.to_abrupt();
                    self.resumed = Some(exiting);
                    self.takes_value = false;
                    return Some(Exit::Dispose(resources, Err(abrupt)));
                }
            }
        }
    }

    fn pop(&mut self) -> Value {
        self.stack.pop().expect("the compiler balances the stack")
    }

    fn top(&self) -> &Value {
        self.stack.last().expect("the compiler balances the stack")
    }

    fn top_mut(&mut self) -> &mut Value {
        self.stack
            .last_mut()
            .expect("the compiler balances the stack")
    }

    fn below(&self, depth: usize) -> &Value {
        &self.stack[self.stack.len() - 1 - depth]
    }

    /// Takes the last values.
    fn take(&mut self, count: usize) -> Vec<Value> {
        self.stack.split_off(self.stack.len() - count)
    }

    fn pop_key(&mut self) -> Completion<PropertyKey> {
        let key = self.pop();
        crate::to_property_key(&key)
    }

    fn pop_object(&mut self) -> Object {
        match self.pop() {
            Value::Object(object) => object,
            _ => unreachable!("the compiler knows that this is an object"),
        }
    }

    fn object_below(&self, depth: usize) -> &Object {
        match self.below(depth) {
            Value::Object(object) => object,
            _ => unreachable!("the compiler knows that this is an object"),
        }
    }

    fn pop_list(&mut self) -> Vec<Value> {
        let list = self.lists.pop().expect("the compiler balances lists");
        list.into_iter().map(Option::unwrap_or_default).collect()
    }

    fn jump(&mut self, target: Target) {
        self.next = target as usize;
    }

    /// The text that an error shows, such as the callee of a call.
    fn text(&self, index: u32) -> String {
        match self.code.values.get(index as usize) {
            Some(Value::String(text)) => text.to_string(),
            _ => String::new(),
        }
    }

    /// A new scope for a layout.
    fn slots(layout: Rc<Layout>) -> Scope {
        let variables = layout.variables.borrow();
        let binding = Binding::scope(0, variables.len());
        for (slot, variable) in variables.iter().enumerate() {
            if variable.kind == VariableKind::Var {
                binding.slot(slot).initialize(Value::Undefined);
            }
        }
        drop(variables);
        Scope { binding, layout }
    }

    fn slot(&self, place: Place) -> Slot<'_> {
        self.scope(place).binding.slot(place.slot.into())
    }

    fn scope(&self, place: Place) -> &Scope {
        &self.scopes[usize::from(place.scope)]
    }

    /// `ResolveBinding`.
    fn resolve(&self, key: &PropertyKey) -> Completion<Reference> {
        let name = key.to_js_string().to_string();
        for scope in self.scopes.iter().rev() {
            match scope.layout.kind {
                LayoutKind::Slots | LayoutKind::Single | LayoutKind::Outside => {
                    if let Some((slot, kind)) = scope.layout.position(&name) {
                        return Ok(Reference::Slot(scope.clone(), slot, kind));
                    }
                }
                LayoutKind::With => {
                    let object = scope.binding.value();
                    if has_with_binding(&object, key)? {
                        return Ok(Reference::With(object));
                    }
                }
                LayoutKind::Evaluated | LayoutKind::EvaluatedParameters => {
                    let object = scope.binding.value();
                    if crate::has_property(&object, &key.to_value())? {
                        return Ok(Reference::Evaluated(object));
                    }
                }
            }
        }
        if let Some(variable) = declarations::script_variable(key) {
            return Ok(variable);
        }
        let global = &intrinsics().global;
        Ok(Reference::Global(global.has_property(key)?))
    }

    fn get(&self, reference: &Reference, key: &PropertyKey) -> Completion {
        let name = || key.to_js_string().to_string();
        match reference {
            Reference::Slot(scope, slot, _) => scope.get(*slot),
            Reference::Single(binding, _) => binding.get(&name()),
            Reference::With(object) => {
                if !crate::has_property(object, &key.to_value())? {
                    if self.code.is_strict {
                        return Err(not_defined(key));
                    }
                    return Ok(Value::Undefined);
                }
                crate::get_v(object, key)
            }
            Reference::Evaluated(object) => crate::get_v(object, key),
            Reference::Global(true) => crate::get_global(key),
            Reference::Global(false) => Err(not_defined(key)),
        }
    }

    fn put(&self, reference: &Reference, key: &PropertyKey, value: Value) -> Completion<()> {
        let name = || key.to_js_string().to_string();
        let kind = match reference {
            Reference::Slot(.., kind) | Reference::Single(_, kind) => *kind,
            _ => VariableKind::Var,
        };
        if kind == VariableKind::FunctionName && !self.code.is_strict {
            return Ok(());
        }
        if matches!(kind, VariableKind::Const | VariableKind::FunctionName) {
            self.get(reference, key)?;
            return crate::assign_to_constant();
        }
        let global;
        let object = match reference {
            Reference::Slot(scope, slot, _) => return scope.set(*slot, value),
            Reference::Single(binding, _) => return binding.set(&name(), value),
            Reference::With(object) | Reference::Evaluated(object) => object,
            Reference::Global(exists) => {
                if !exists && self.code.is_strict {
                    return Err(not_defined(key));
                }
                global = Value::from(&intrinsics().global);
                &global
            }
        };
        if !matches!(reference, Reference::Global(false))
            && !crate::has_property(object, &key.to_value())?
            && self.code.is_strict
        {
            return Err(not_defined(key));
        }
        self.put_value(object, key, value)
    }

    fn put_value(&self, object: &Value, key: &PropertyKey, value: Value) -> Completion<()> {
        if self.code.is_strict {
            crate::put_value(object, key, value)
        } else {
            sloppy::put_value(object, key, value)
        }
    }

    fn function(&self, index: u32, name: Option<&PropertyKey>) -> Object {
        let compiled = &self.code.functions[index as usize];
        make_function(compiled, name, &self.scopes)
    }

    fn call(&mut self, count: u16, source: u32) -> Completion {
        let first = self.stack.len() - usize::from(count);
        let (before, arguments) = self.stack.split_at(first);
        if let [.., this, Value::Object(callee)] = before
            && callee.is_callable()
        {
            // Nothing else uses this stack while the function runs.
            let result = callee.call(this, arguments);
            self.stack.truncate(first - 2);
            return result;
        }
        let arguments = self.take(count.into());
        self.call_with(&arguments, source)
    }

    fn call_with(&mut self, arguments: &[Value], source: u32) -> Completion {
        let (function, this) = (self.pop(), self.pop());
        if let Value::Object(callee) = &function
            && callee.is_callable()
        {
            return callee.call(&this, arguments);
        }
        let callee = Callee { function, this };
        crate::evaluate_call(&callee, arguments, &self.text(source))
    }

    /// A direct `eval`.
    fn evaluate(&mut self, arguments: &[Value], source: u32) -> Completion {
        if !is_eval(self.below(0)) {
            return self.call_with(arguments, source);
        }
        self.take(2);
        let source = arguments.first().cloned().unwrap_or_default();
        let Value::String(source) = source else {
            return Ok(source);
        };
        evaluate_directly(&source, self.code.is_strict, self.scopes.clone())
    }

    /// Runs instructions until one leaves the code.
    #[expect(clippy::too_many_lines, reason = "one arm per instruction")]
    fn execute(&mut self) -> Completion<Exit> {
        let code = self.code.clone();
        loop {
            let op = code.ops[self.next];
            self.next += 1;
            match op {
                Op::Undefined => self.stack.push(Value::Undefined),
                Op::Null => self.stack.push(Value::Null),
                Op::Boolean(value) => self.stack.push(value.into()),
                Op::Number(value) => self.stack.push(Value::number(value)),
                Op::Value(index) => self.stack.push(code.values[index as usize].clone()),
                Op::Key(index) => self.stack.push(code.keys[index as usize].to_value()),
                Op::RegExp(index) => {
                    let regexp = &code.regexps[index as usize];
                    self.stack.push(regexp_create(regexp));
                }
                Op::Template(index) => {
                    let object = template_object(&code.templates[index as usize]);
                    self.stack.push(object);
                }
                Op::Pop => drop(self.pop()),
                Op::Dup => self.stack.push(self.top().clone()),
                Op::Pick(depth) => self.stack.push(self.below(depth.into()).clone()),
                Op::Pull(depth) => {
                    let at = self.stack.len() - 1 - usize::from(depth);
                    let value = self.stack.remove(at);
                    self.stack.push(value);
                }
                Op::Push(depth) => {
                    let value = self.pop();
                    let at = self.stack.len() - usize::from(depth);
                    self.stack.insert(at, value);
                }

                Op::GetSlot(place) => {
                    let scope = self.scope(place);
                    let value = match scope.peek(place.slot) {
                        Some(value) => value,
                        None => scope.get(place.slot)?,
                    };
                    self.stack.push(value);
                }
                Op::SetSlot(place) => self.scope(place).set(place.slot, self.top().clone())?,
                Op::InitializeSlot(place) => {
                    let value = self.pop();
                    let scope = self.scope(place);
                    if scope.layout.kind == LayoutKind::Single {
                        scope.binding.initialize(value);
                    } else {
                        self.slot(place).initialize(value);
                    }
                }
                Op::AssignConstant(place) => {
                    self.scope(place).get(place.slot)?;
                    crate::assign_to_constant::<()>()?;
                }
                Op::Resolve(name) => {
                    let reference = self.resolve(&code.keys[name as usize])?;
                    self.references.push((reference, name));
                }
                Op::GetReference => {
                    let (reference, name) = self.references.pop().expect("resolved before");
                    let value = self.get(&reference, &code.keys[name as usize])?;
                    self.stack.push(value);
                }
                Op::PeekReference => {
                    let (reference, name) = self.references.last().expect("resolved before");
                    let value = self.get(reference, &code.keys[*name as usize])?;
                    self.stack.push(value);
                }
                Op::TypeofReference => {
                    let (reference, name) = self.references.pop().expect("resolved before");
                    let value = match reference {
                        Reference::Global(false) => Value::Undefined,
                        reference => self.get(&reference, &code.keys[name as usize])?,
                    };
                    self.stack.push(crate::typeof_operator(&value));
                }
                Op::PutReference => {
                    let (reference, name) = self.references.pop().expect("resolved before");
                    self.put(&reference, &code.keys[name as usize], self.top().clone())?;
                }
                Op::CallReference => {
                    let (reference, name) = self.references.pop().expect("resolved before");
                    let function = self.get(&reference, &code.keys[name as usize])?;
                    self.stack.push(match reference {
                        Reference::With(object) => object,
                        _ => Value::Undefined,
                    });
                    self.stack.push(function);
                }
                Op::DeleteReference => {
                    let (reference, name) = self.references.pop().expect("resolved before");
                    let key = &code.keys[name as usize];
                    let deleted = match reference {
                        Reference::Slot(..) | Reference::Single(..) => false,
                        Reference::With(object) | Reference::Evaluated(object) => {
                            sloppy::delete_property(&object, key)?
                        }
                        Reference::Global(_) => sloppy::delete_global(key)?,
                    };
                    self.stack.push(deleted.into());
                }
                Op::PushScope(layout) => {
                    let layout = code.layouts[layout as usize].clone();
                    self.scopes.push(Self::slots(layout));
                }
                Op::PushWith(layout) => {
                    let value = self.pop();
                    if value.is_nullish() {
                        return Err(error::type_error(
                            "Cannot convert undefined or null to object",
                        ));
                    }
                    let object = crate::to_object(&value)?;
                    self.scopes.push(Scope {
                        binding: Binding::new(object.into()),
                        layout: code.layouts[layout as usize].clone(),
                    });
                }
                Op::PushEvaluated(layout) => self.scopes.push(Scope {
                    binding: Binding::new(Object::create(None).into()),
                    layout: code.layouts[layout as usize].clone(),
                }),
                Op::PushSingle(layout) => {
                    let value = self.pop();
                    self.scopes.push(Scope {
                        binding: Binding::new(value),
                        layout: code.layouts[layout as usize].clone(),
                    });
                }
                Op::PopScope => drop(self.scopes.pop()),
                Op::CopyScope => {
                    let scope = self.scopes.last_mut().expect("a loop's scope");
                    let copy = Self::slots(scope.layout.clone());
                    for slot in 0..scope.layout.variables.borrow().len() {
                        if let Some(value) = scope.binding.slot(slot).initialized() {
                            copy.binding.slot(slot).initialize(value);
                        }
                    }
                    *scope = copy;
                }

                Op::ThisSlot(place) => {
                    let scope = self.scope(place);
                    let value = if scope.layout.kind == LayoutKind::Outside {
                        scope.get(place.slot)?
                    } else if let Some(value) = self.slot(place).initialized() {
                        value
                    } else {
                        Binding::uninitialized().this()?
                    };
                    self.stack.push(value);
                }
                Op::GlobalThis => self.stack.push((&intrinsics().global).into()),
                Op::KeepContext => self.keep_context(),
                Op::Argument(index) => {
                    let argument = self.arguments.get(usize::from(index));
                    self.stack.push(argument.cloned().unwrap_or_default());
                }
                Op::RestArguments(from) => {
                    let rest = self.arguments.iter().skip(from.into()).cloned();
                    self.stack.push(crate::create_array_from_list(rest).into());
                }
                Op::Arguments {
                    mapped,
                    first,
                    count,
                } => {
                    let object = if mapped {
                        let first = usize::from(first);
                        let scopes = &self.scopes[first..first + usize::from(count)];
                        let parameters: Vec<_> =
                            scopes.iter().map(|it| Some(&it.binding)).collect();
                        let function = self.function.as_ref().expect("functions have arguments");
                        sloppy::create_mapped_arguments_object(
                            function,
                            &self.arguments,
                            &parameters,
                        )
                    } else {
                        crate::create_unmapped_arguments_object(&self.arguments)
                    };
                    self.stack.push(object.into());
                }
                Op::Start => {
                    self.takes_value = false;
                    return Ok(Exit::Start);
                }

                Op::PopReference => drop(self.references.pop()),
                Op::Binary(op) => {
                    let right = self.pop();
                    let left = self.pop();
                    self.stack.push(binary(op, &left, &right)?);
                }
                Op::Plus => {
                    let value = self.pop();
                    self.stack.push(crate::to_number(&value)?.into());
                }
                Op::Minus => {
                    let value = self.pop();
                    self.stack.push(crate::unary_minus(&value)?);
                }
                Op::Not => {
                    let value = self.pop();
                    self.stack.push((!crate::to_boolean(&value)).into());
                }
                Op::BitwiseNot => {
                    let value = self.pop();
                    self.stack.push(crate::bitwise_not(&value)?);
                }
                Op::Typeof => {
                    let value = self.pop();
                    self.stack.push(crate::typeof_operator(&value));
                }
                Op::ToNumeric => {
                    let value = self.pop();
                    self.stack.push(crate::to_numeric(&value)?);
                }
                Op::ToText => {
                    let value = self.pop();
                    if matches!(value, Value::Symbol(_)) {
                        crate::to_string(&value)?;
                    }
                    self.stack.push(crate::to_string(&value)?.into());
                }
                Op::Increment => {
                    let value = self.pop();
                    self.stack.push(crate::increment(&value)?);
                }
                Op::Decrement => {
                    let value = self.pop();
                    self.stack.push(crate::decrement(&value)?);
                }

                Op::GetNamed(key) => {
                    let access = &code.accesses[key as usize];
                    let object = self.top();
                    let value = match access.site(&code) {
                        Some(site) => crate::get_v_at(object, site),
                        None => crate::get_v(object, access.key(&code)),
                    }?;
                    *self.top_mut() = value;
                }
                Op::PutNamed(key) => {
                    let access = &code.accesses[key as usize];
                    let value = self.pop();
                    let object = self.top();
                    match access.site(&code) {
                        Some(site) if code.is_strict => {
                            crate::put_value_at(object, site, value.clone())?;
                        }
                        Some(site) => sloppy::put_value_at(object, site, value.clone())?,
                        None => self.put_value(object, access.key(&code), value.clone())?,
                    }
                    *self.top_mut() = value;
                }
                Op::GetElement => {
                    let key = self.pop();
                    let object = self.pop();
                    self.stack.push(crate::get_element(&object, &key)?);
                }
                Op::PutElement => {
                    let value = self.pop();
                    let key = self.pop();
                    let object = self.pop();
                    if code.is_strict {
                        crate::put_element(&object, &key, value.clone())?;
                    } else {
                        sloppy::put_element(&object, &key, value.clone())?;
                    }
                    self.stack.push(value);
                }
                Op::ToElementKey => {
                    let key = self.pop();
                    let key = crate::element_key(self.top(), key)?;
                    self.stack.push(key);
                }
                Op::ToPropertyKey => {
                    let key = self.pop_key()?;
                    self.stack.push(key.to_value());
                }
                Op::Delete => {
                    let key = self.pop();
                    let object = self.pop();
                    if object.is_nullish() {
                        crate::get_element(&object, &key)?;
                    }
                    let key = crate::to_property_key(&key)?;
                    let deleted = if code.is_strict {
                        crate::delete_property(&object, &key)?
                    } else {
                        sloppy::delete_property(&object, &key)?
                    };
                    self.stack.push(deleted.into());
                }
                Op::DeleteSuper => {
                    return Err(error::reference_error("Unsupported reference to 'super'"));
                }
                Op::SuperBase => {
                    let function = self.pop();
                    let home = function.as_object().map(crate::function::home_object);
                    let home = home.unwrap_or_default();
                    self.stack.push(crate::super_base(&home)?);
                }
                Op::GetSuper(kind) => {
                    let key = self.pop_key()?;
                    let base = self.pop();
                    let this = self.pop();
                    if kind == SuperBase::Outside {
                        let value = call_outside(&base, 0, &[key.to_value()])?;
                        self.stack.push(value);
                        continue;
                    }
                    self.stack.push(crate::get_super(&base, &key, &this)?);
                }
                Op::PutSuper(kind) => {
                    let value = self.pop();
                    let key = self.pop_key()?;
                    let base = self.pop();
                    let this = self.pop();
                    if kind == SuperBase::Outside {
                        call_outside(&base, 1, &[key.to_value(), value.clone()])?;
                        self.stack.push(value);
                        continue;
                    }
                    if code.is_strict {
                        crate::put_super(&base, &key, value.clone(), &this)?;
                    } else {
                        sloppy::put_super(&base, &key, value.clone(), &this)?;
                    }
                    self.stack.push(value);
                }
                Op::GetPrivate => {
                    let name = self.pop();
                    let object = self.pop();
                    self.stack.push(match name {
                        Value::Object(_) => call_outside(&name, 0, &[object])?,
                        name => crate::private_get(&object, PrivateName::of_value(&name))?,
                    });
                }
                Op::PutPrivate => {
                    let value = self.pop();
                    let name = self.pop();
                    let object = self.pop();
                    if matches!(name, Value::Object(_)) {
                        call_outside(&name, 1, &[object, value.clone()])?;
                    } else {
                        let name = PrivateName::of_value(&name);
                        crate::private_set(&object, name, value.clone())?;
                    }
                    self.stack.push(value);
                }
                Op::InPrivate => {
                    let object = self.pop();
                    let name = self.pop();
                    self.stack.push(match name {
                        Value::Object(_) => call_outside(&name, 2, &[object])?,
                        name => crate::private_in(PrivateName::of_value(&name), &object)?.into(),
                    });
                }
                Op::NewPrivateName(text) => {
                    let name = PrivateName::new(&self.text(text));
                    self.stack.push(name.to_value());
                }

                Op::Call(count, source) => {
                    let result = self.call(count, source)?;
                    self.stack.push(result);
                }
                Op::New(count, source) => {
                    let arguments = self.take(count.into());
                    let constructor = self.pop();
                    let result = crate::evaluate_new(&constructor, &arguments, &self.text(source))?;
                    self.stack.push(result);
                }
                Op::CallList(source) => {
                    let arguments = self.pop_list();
                    let result = self.call_with(&arguments, source)?;
                    self.stack.push(result);
                }
                Op::NewList(source) => {
                    let arguments = self.pop_list();
                    let constructor = self.pop();
                    let result = crate::evaluate_new(&constructor, &arguments, &self.text(source))?;
                    self.stack.push(result);
                }
                Op::Evaluate(count, source) => {
                    let arguments = self.take(count.into());
                    let result = self.evaluate(&arguments, source)?;
                    self.stack.push(result);
                }
                Op::EvaluateList(source) => {
                    let arguments = self.pop_list();
                    let result = self.evaluate(&arguments, source)?;
                    self.stack.push(result);
                }
                Op::SuperConstructor => {
                    let parent = crate::super_constructor(self.top())?;
                    self.stack.push(parent);
                }
                Op::SuperCall(this) => {
                    let arguments = self.pop_list();
                    let new_target = self.pop();
                    let parent = self.pop();
                    let constructor = self.pop();
                    let result =
                        crate::class::super_call(&constructor, &parent, &arguments, &new_target)?;
                    if self.slot(this).initialized().is_some() {
                        return Err(error::reference_error(
                            "Super constructor may only be called once",
                        ));
                    }
                    // `set` can't be used, as there is no value yet.
                    self.slot(this).initialize_shared(result.clone());
                    if let (Value::Object(object), Value::Object(constructor)) =
                        (&result, &constructor)
                    {
                        crate::initialize_instance_elements(object, constructor)?;
                    }
                    self.stack.push(result);
                }
                Op::Import { has_options } => {
                    let options = has_options.then(|| self.pop());
                    let specifier = self.pop();
                    let promise = crate::module::import_registered(&specifier, options.as_ref())?;
                    self.stack.push(promise);
                }

                Op::StartList => self.lists.push(Vec::new()),
                Op::PushItem => {
                    let value = self.pop();
                    self.list().push(Some(value));
                }
                Op::PushHole => self.list().push(None),
                Op::PushArguments => {
                    let arguments = self.arguments.clone();
                    self.list().extend(arguments.into_iter().map(Some));
                }
                Op::PushSpread(source) => {
                    let iterable = self.pop();
                    let values = crate::iterable_to_list(&iterable, &self.text(source))?;
                    self.list().extend(values.into_iter().map(Some));
                }
                Op::ArrayFromList => {
                    let list = self.lists.pop().expect("the compiler balances lists");
                    let array = crate::create_array_from_literal(list);
                    self.stack.push(array.into());
                }
                Op::RestObject => {
                    let mut excluded = Vec::new();
                    for key in self.pop_list() {
                        excluded.push(crate::to_property_key(&key)?);
                    }
                    let source = self.pop();
                    self.stack.push(crate::rest_object(&source, &excluded)?);
                }

                Op::NewObject => self.stack.push(Object::new().into()),
                Op::Literal(index) => {
                    let literal = &code.literals[index as usize];
                    let first = self.stack.len() - literal.keys.len();
                    let object = literal.make(self.stack.drain(first..));
                    self.stack.push(object.into());
                }
                Op::DefineNamed(key) => {
                    let value = self.pop();
                    let key = code.keys[key as usize].clone();
                    self.object_below(0).literal_property(key, value);
                }
                Op::DefineElement => {
                    let value = self.pop();
                    let key = self.pop_key()?;
                    crate::create_data_property_or_throw(self.object_below(0), &key, value)?;
                }
                Op::CopyProperties => {
                    let source = self.pop();
                    crate::copy_data_properties(self.object_below(0), &source, &[])?;
                }
                Op::SetPrototype => {
                    let value = self.pop();
                    crate::set_literal_prototype(self.object_below(0), &value)?;
                }
                Op::DefineMethod(kind, enumerable) => {
                    let function = self.pop_object();
                    let key = self.pop_key()?;
                    let object = self.object_below(0);
                    match kind {
                        MethodKind::Method => {
                            crate::define_method(object, &key, &function, enumerable)?;
                        }
                        MethodKind::Getter => {
                            crate::define_getter(object, &key, &function, enumerable)?;
                        }
                        MethodKind::Setter => {
                            crate::define_setter(object, &key, &function, enumerable)?;
                        }
                    }
                }
                Op::RequireCoercible(source) => {
                    crate::require_object_coercible(self.top(), &self.text(source), "")?;
                }
                Op::Concatenate(count) => {
                    let mut text = StringBuilder::default();
                    for part in self.take(count.into()) {
                        text.push(&crate::to_string(&part)?);
                    }
                    self.stack.push(text.finish().into());
                }

                Op::Function(index) => {
                    let function = self.function(index, None);
                    self.stack.push(function.into());
                }
                Op::FunctionForKey(index, prefix) => {
                    let key = crate::to_property_key(self.top())?;
                    let key = match prefix {
                        Prefix::None => key,
                        Prefix::Get => key.prefixed("get"),
                        Prefix::Set => key.prefixed("set"),
                    };
                    let function = self.function(index, Some(&key));
                    self.stack.push(function.into());
                }
                Op::StartClass {
                    constructor,
                    is_derived,
                    named_by_key,
                } => {
                    let parent = is_derived.then(|| self.pop());
                    let compiled = &code.functions[constructor as usize];
                    let name = if named_by_key {
                        crate::to_property_key(self.top())?
                    } else {
                        compiled.code.name.clone()
                    };
                    let captures = captures(compiled, &self.scopes);
                    let (constructor, prototype) = crate::class::class_create(
                        &name,
                        parent,
                        compiled.code.length,
                        captures,
                        enter,
                    )?;
                    self.stack.push(constructor.into());
                    self.stack.push(prototype.into());
                    self.classes.push(ClassBuilder::default());
                }
                Op::Field {
                    is_static,
                    has_initializer,
                    is_private,
                } => {
                    let initializer = has_initializer.then(|| self.pop_object());
                    let key = self.pop();
                    if let Some(initializer) = &initializer {
                        let home = self.object_below(usize::from(is_static));
                        crate::make_method(initializer, home);
                    }
                    let field = if is_private {
                        FieldDefinition::private(PrivateName::of_value(&key), initializer)
                    } else {
                        FieldDefinition::new(crate::to_property_key(&key)?, initializer)
                    };
                    let class = self.class();
                    if is_static {
                        class.statics.push(Static::Field(field));
                    } else {
                        class.fields.push(field);
                    }
                }
                Op::PrivateMethod { is_static, kind } => {
                    let function = self.pop_object();
                    let name = PrivateName::of_value(&self.pop()).clone();
                    crate::make_method(&function, self.object_below(usize::from(is_static)));
                    let class = self.class();
                    let methods = if is_static {
                        &mut class.static_methods
                    } else {
                        &mut class.methods
                    };
                    add_private_method(methods, name, kind, function.into());
                }
                Op::StaticBlock => {
                    let function = self.pop_object();
                    crate::make_method(&function, self.object_below(1));
                    self.class().statics.push(Static::Block(function));
                }
                Op::SetElements => {
                    let class = self.classes.last_mut().expect("a class is being defined");
                    let fields = std::mem::take(&mut class.fields);
                    let methods = std::mem::take(&mut class.methods);
                    crate::set_class_elements(self.object_below(1), fields, methods);
                }
                Op::FinishClass => {
                    self.pop();
                    let class = self.classes.pop().expect("a class is being defined");
                    let constructor = self.object_below(0).clone();
                    for (name, method) in class.static_methods {
                        crate::private_method_or_accessor_add(&constructor, &name, method)?;
                    }
                    for element in class.statics {
                        match element {
                            Static::Field(field) => field.define(&constructor)?,
                            Static::Block(block) => {
                                block.call(&(&constructor).into(), &[])?;
                            }
                        }
                    }
                }

                Op::Jump(target) => self.jump(target),
                Op::JumpIfTrue(target) => {
                    if crate::to_boolean(&self.pop()) {
                        self.jump(target);
                    }
                }
                Op::JumpIfFalse(target) => {
                    if !crate::to_boolean(&self.pop()) {
                        self.jump(target);
                    }
                }
                Op::JumpKeepTrue(target) => {
                    if crate::to_boolean(self.top()) {
                        self.jump(target);
                    } else {
                        self.pop();
                    }
                }
                Op::JumpKeepFalse(target) => {
                    if crate::to_boolean(self.top()) {
                        self.pop();
                    } else {
                        self.jump(target);
                    }
                }
                Op::JumpKeepDefined(target) => {
                    if self.top().is_nullish() {
                        self.pop();
                    } else {
                        self.jump(target);
                    }
                }
                Op::JumpUnlessUndefined(target) => {
                    if self.top().is_undefined() {
                        self.pop();
                    } else {
                        self.jump(target);
                    }
                }
                Op::ShortCircuit(count, target) => {
                    if self.top().is_nullish() {
                        self.take(count.into());
                        self.jump(target);
                    }
                }

                Op::Iterate(source) => {
                    let iterable = self.pop();
                    let iterator = crate::get_iterator(&iterable, &self.text(source))?;
                    self.iterators.push(iterator);
                }
                Op::IterateAsync(source) => {
                    let iterable = self.pop();
                    let iterator = crate::get_async_iterator(&iterable, &self.text(source))?;
                    self.iterators.push(iterator);
                }
                Op::NextOr(target) => match self.iterator().step_value()? {
                    Some(value) => self.stack.push(value),
                    None => self.jump(target),
                },
                Op::StartNext => {
                    let started = self.iterator().start_next();
                    let result = self.fail_iterator(started)?;
                    self.stack.push(result);
                }
                Op::CompleteNext(target) => {
                    let result = self.pop();
                    let completed = self.iterator().complete_next(&result);
                    if let Some(value) = self.fail_iterator(completed)? {
                        self.stack.push(value);
                    } else {
                        self.iterator().done = true;
                        self.jump(target);
                    }
                }
                Op::NextOrUndefined => {
                    let value = self.iterator().next_or_undefined()?;
                    self.stack.push(value);
                }
                Op::RestItems => {
                    let rest = self.iterator().rest()?;
                    self.stack.push(rest);
                }
                Op::CloseIterator => {
                    let iterator = self.iterators.pop().expect("the compiler balances them");
                    if !iterator.done {
                        iterator.close()?;
                    }
                }
                Op::Enumerate => {
                    let object = self.pop();
                    let keys = crate::enumerate_object_properties(&object)?;
                    self.enumerators.push(keys);
                }
                Op::NextKeyOr(target) => {
                    let keys = self.enumerators.last_mut().expect("in a loop");
                    match keys.step_value()? {
                        Some(key) => self.stack.push(key),
                        None => self.jump(target),
                    }
                }
                Op::PopEnumerator => drop(self.enumerators.pop()),

                Op::PushHandler(kind, target) => {
                    let mut depths = self.depths();
                    if kind == HandlerKind::Step {
                        depths.stack -= 1;
                    }
                    self.handlers.push(Handler {
                        kind,
                        target,
                        depths,
                    });
                }
                Op::PopHandler => drop(self.handlers.pop()),
                Op::Finally => {
                    let completion = std::mem::take(&mut self.completion);
                    self.completions.push((None, completion));
                }
                Op::EndFinally => {
                    let (exiting, completion) =
                        self.completions.pop().expect("a finally block began");
                    self.completion = completion;
                    if let Some(exiting) = exiting
                        && let Some(exit) = self.unwind(exiting)
                    {
                        return leave(exit);
                    }
                }
                Op::Leave(handler, target) => {
                    if let Some(exit) = self.unwind(Exiting::Leave(handler, target)) {
                        return leave(exit);
                    }
                }
                Op::Return => {
                    let value = self.pop();
                    let exit = self.unwind(Exiting::Return(value));
                    if let Some(exit) = exit {
                        return leave(exit);
                    }
                }
                Op::Throw => return Err(Throw::new(self.pop())),
                Op::SetCompletion => self.completion = self.pop(),
                Op::GetCompletion => {
                    let value = self.completion.clone();
                    self.stack.push(value);
                }
                Op::StartDisposables => self.disposables.push(Rc::default()),
                Op::Using { is_async } => {
                    let resources = self.disposables.last().expect("the scope has them");
                    if is_async {
                        resources.await_using(self.top())?;
                    } else {
                        resources.using(self.top())?;
                    }
                }
                Op::Dispose { is_async } => {
                    let resources = self.disposables.pop().expect("the scope has them");
                    if is_async {
                        self.takes_value = false;
                        return Ok(Exit::Dispose(resources, Ok(())));
                    }
                    if let Err(Abrupt::Throw(value)) = resources.dispose(Ok(())) {
                        return Err(Throw::new(value));
                    }
                }

                Op::Await => {
                    self.takes_value = true;
                    return Ok(Exit::Await(self.pop()));
                }
                Op::Yield => {
                    self.takes_value = true;
                    return Ok(Exit::Yield(self.pop()));
                }
                Op::YieldDelegate => {
                    self.takes_value = true;
                    return Ok(Exit::Delegate(self.pop()));
                }

                Op::DeclareVariable(name) => {
                    let key = &code.keys[name as usize];
                    declarations::declare(key, None, code.destination, &self.scopes)?;
                }
                Op::DeclareFunction(name) => {
                    let function = self.pop();
                    let key = &code.keys[name as usize];
                    declarations::declare(key, Some(function), code.destination, &self.scopes)?;
                }
                Op::InitializeScript(name) => {
                    let value = self.pop();
                    declarations::initialize_script(&code.keys[name as usize], value);
                }
                Op::PutVariable(name) => {
                    let value = self.pop();
                    let key = &code.keys[name as usize];
                    declarations::put(key, value, code.destination, &self.scopes)?;
                }
            }
        }
    }

    fn keep_context(&self) {
        let scope = &self.scopes[self.code.outer.len()].binding;
        let context = self.code.context;
        if let Some(slot) = context.this
            && self.code.kind != FunctionKind::DerivedClass
        {
            scope.slot(slot.into()).initialize(self.this.clone());
        }
        if let Some(slot) = context.new_target {
            scope
                .slot(slot.into())
                .initialize(self.new_target.as_ref().into());
        }
        if let Some(slot) = context.function {
            scope
                .slot(slot.into())
                .initialize(self.function.as_ref().into());
        }
    }

    fn list(&mut self) -> &mut Vec<Option<Value>> {
        self.lists.last_mut().expect("the compiler balances lists")
    }

    fn class(&mut self) -> &mut ClassBuilder {
        self.classes.last_mut().expect("a class is being defined")
    }

    fn iterator(&mut self) -> &mut Iterator {
        self.iterators.last_mut().expect("in a loop or pattern")
    }

    /// An iterator that failed isn't closed.
    fn fail_iterator<T>(&mut self, completion: Completion<T>) -> Completion<T> {
        if completion.is_err() {
            self.iterator().done = true;
        }
        completion
    }
}

/// Leaves [`Machine::execute`] after everything was unwound.
fn leave(exit: Exit) -> Completion<Exit> {
    match exit {
        // Nothing handles it.
        Exit::Throw(throw) => Err(throw),
        exit => Ok(exit),
    }
}

/// Calls one of a list of functions that compiled code made for what only it can do.
fn call_outside(functions: &Value, which: usize, arguments: &[Value]) -> Completion {
    let function = crate::get_v(functions, &PropertyKey::from(&*which.to_string()))?;
    crate::call(&function, &Value::Undefined, arguments)
}

fn not_defined(key: &PropertyKey) -> Throw {
    error::reference_error(&format!("{} is not defined", key.to_js_string()))
}

/// `HasBinding` of the environment of a `with` statement.
fn has_with_binding(object: &Value, key: &PropertyKey) -> Completion<bool> {
    if !crate::has_property(object, &key.to_value())? {
        return Ok(false);
    }
    let blocked = crate::get_v(object, &crate::Symbol::unscopables().into())?;
    Ok(!matches!(blocked, Value::Object(_)) || !crate::to_boolean(&crate::get_v(&blocked, key)?))
}

fn binary(op: BinaryOp, left: &Value, right: &Value) -> Completion {
    Ok(match op {
        BinaryOp::LooselyEqual => crate::is_loosely_equal(left, right)?.into(),
        BinaryOp::LooselyUnequal => (!crate::is_loosely_equal(left, right)?).into(),
        BinaryOp::StrictlyEqual => crate::is_strictly_equal(left, right).into(),
        BinaryOp::StrictlyUnequal => (!crate::is_strictly_equal(left, right)).into(),
        BinaryOp::Less => crate::is_less_than(left, right)?.into(),
        BinaryOp::LessOrEqual => crate::is_less_than_or_equal(left, right)?.into(),
        BinaryOp::Greater => crate::is_greater_than(left, right)?.into(),
        BinaryOp::GreaterOrEqual => crate::is_greater_than_or_equal(left, right)?.into(),
        BinaryOp::Add => crate::add(left, right)?,
        BinaryOp::Subtract => crate::subtract(left, right)?,
        BinaryOp::Multiply => crate::multiply(left, right)?,
        BinaryOp::Divide => crate::divide(left, right)?,
        BinaryOp::Remainder => crate::remainder(left, right)?,
        BinaryOp::Exponentiate => crate::exponentiate(left, right)?,
        BinaryOp::ShiftLeft => crate::left_shift(left, right)?,
        BinaryOp::ShiftRight => crate::signed_right_shift(left, right)?,
        BinaryOp::ShiftRightUnsigned => crate::unsigned_right_shift(left, right)?,
        BinaryOp::Or => crate::bitwise_or(left, right)?,
        BinaryOp::Xor => crate::bitwise_xor(left, right)?,
        BinaryOp::And => crate::bitwise_and(left, right)?,
        BinaryOp::In => crate::has_property(right, left)?.into(),
        BinaryOp::Instanceof => crate::instanceof_operator(left, right)?.into(),
    })
}

fn template_object(template: &Template) -> Value {
    if let Some(object) = &*template.object.borrow() {
        return object.clone();
    }
    let object = crate::class::template_object_of(template.strings.iter().cloned());
    template.object.replace(Some(object.clone()));
    object
}

fn add_private_method(
    methods: &mut Vec<(PrivateName, PrivateElement)>,
    name: PrivateName,
    kind: MethodKind,
    function: Value,
) {
    let other = methods.iter_mut().find(|(own, _)| *own == name);
    match (kind, other) {
        (MethodKind::Getter, Some((_, PrivateElement::Accessor(getter, _)))) => *getter = function,
        (MethodKind::Setter, Some((_, PrivateElement::Accessor(_, setter)))) => *setter = function,
        (MethodKind::Method, _) => methods.push((name, PrivateElement::Method(function))),
        (MethodKind::Getter, _) => {
            methods.push((name, PrivateElement::Accessor(function, Value::Undefined)));
        }
        (MethodKind::Setter, _) => {
            methods.push((name, PrivateElement::Accessor(Value::Undefined, function)));
        }
    }
}

/// What a function captures: its code and the scopes around it.
fn captures(compiled: &Compiled, scopes: &[Scope]) -> Box<[Binding]> {
    let first = std::iter::once(compiled.captured.clone());
    let scopes = scopes.iter().take(compiled.code.outer.len());
    first
        .chain(scopes.map(|scope| scope.binding.clone()))
        .collect()
}

/// `InstantiateFunctionObject`.
pub(super) fn make_function(
    compiled: &Compiled,
    name: Option<&PropertyKey>,
    scopes: &[Scope],
) -> Object {
    let code = &compiled.code;
    let name = name.unwrap_or(&code.name);
    let captures = captures(compiled, scopes);
    crate::function::function_create_here(code.kind, name, code.length, captures, enter)
}

/// The code of every function made here.
pub(super) fn enter(call: &Call<'_>) -> Completion {
    let mut machine = Machine::of(call);
    let code = machine.code.clone();
    if code.is_async && !code.is_generator {
        return crate::async_function_start(move |coroutine| drive(machine, coroutine));
    }
    if code.is_generator {
        return match machine.run() {
            Exit::Throw(throw) => Err(throw),
            Exit::Start if code.is_async => {
                crate::async_generator_start(call, move |coroutine| drive(machine, coroutine))
            }
            Exit::Start => crate::generator_start(call, move |coroutine| drive(machine, coroutine)),
            _ => unreachable!("generators start first"),
        };
    }
    let result = match machine.run() {
        Exit::Return(value) => value,
        Exit::Throw(throw) => return Err(throw),
        _ => unreachable!("only code in async functions and generators suspends"),
    };
    // Whoever constructs it throws the errors about anything else that this returns.
    if code.kind != FunctionKind::DerivedClass || !matches!(result, Value::Undefined) {
        return Ok(result);
    }
    let slot = code.context.this;
    let this = slot.and_then(|slot| {
        let scope = &machine.scopes[code.outer.len()].binding;
        scope.slot(slot.into()).initialized()
    });
    Ok(this.unwrap_or_default())
}

/// Runs code that can suspend.
async fn drive(mut machine: Machine, coroutine: Coroutine) -> StatementCompletion<Value> {
    let is_generator = machine.code.is_generator;
    let is_async = machine.code.is_async;
    loop {
        let resumed = match machine.run() {
            Exit::Return(value) => return Ok(value),
            Exit::Throw(throw) => return Err(throw.into()),
            Exit::Start => Ok(Value::Undefined),
            Exit::Await(value) => coroutine.await_value(value).await.map_err(Into::into),
            Exit::Yield(value) if is_generator && is_async => {
                coroutine.async_yield_value(value).await
            }
            Exit::Yield(value) => coroutine.yield_value(value).await,
            Exit::Delegate(value) if is_async => coroutine.async_yield_delegate(value).await,
            Exit::Delegate(value) => coroutine.yield_delegate(value).await,
            Exit::CloseIterator(iterator, abrupt) => iterator
                .close_after_async(&coroutine, Err(abrupt))
                .await
                .map(|()| Value::Undefined),
            Exit::Dispose(resources, completion) => resources
                .dispose_async(&coroutine, completion)
                .await
                .map(|()| Value::Undefined),
        };
        machine.resume(resumed);
    }
}

//! What source text is compiled to before it runs: instructions for a stack machine.

use std::{
    cell::{Cell, RefCell},
    fmt,
    rc::Rc,
};

use super::declarations::Destination;
use crate::{
    Binding, FunctionKind, Instance, JsString, Nullable, Object, PropertyKey, Site, Value,
    builtins::regexp::RegExp, properties::Shape,
};

/// The body of a script, `eval` or function.
pub(super) struct Code {
    pub(super) name: PropertyKey,
    pub(super) kind: FunctionKind,
    /// The function's `length`.
    pub(super) length: u32,
    pub(super) is_strict: bool,
    /// An arrow function, or code run by `eval`: `this` is a variable around it.
    pub(super) is_arrow: bool,
    pub(super) is_async: bool,
    pub(super) is_generator: bool,
    /// The source text, for `Function.prototype.toString`.
    pub(super) source: JsString,
    pub(super) ops: Vec<Op>,
    pub(super) keys: Vec<PropertyKey>,
    /// The reads and assignments of properties with fixed names.
    pub(super) accesses: Vec<Access>,
    pub(super) values: Vec<Value>,
    pub(super) literals: Vec<Literal>,
    pub(super) functions: Vec<Compiled>,
    pub(super) layouts: Vec<Rc<Layout>>,
    pub(super) regexps: Vec<Rc<RegExp>>,
    pub(super) templates: Vec<Template>,
    /// The scopes around it, outermost first, as far as it is compiled for them.
    pub(super) outer: Rc<[Rc<Layout>]>,
    /// Where the function's own `this`, `new.target` and function object go, if code in it that
    /// isn't its own needs them.
    pub(super) context: Context,
    /// Where the variables of a script or `eval` go.
    pub(super) destination: Destination,
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Code")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// An object literal whose keys are all fixed.
#[derive(Debug)]
pub(super) struct Literal {
    pub(super) keys: Vec<PropertyKey>,
    /// The shape its objects have, once it made one. Stays empty if a key is an array index, or
    /// there twice.
    shape: Cell<Option<&'static Shape>>,
}

impl Literal {
    pub(super) fn new(keys: Vec<PropertyKey>) -> Self {
        Self {
            keys,
            shape: Cell::new(None),
        }
    }

    /// The literal's object.
    pub(super) fn make(&self, values: impl Iterator<Item = Value>) -> Object {
        if self.shape.get().is_none() {
            self.shape.set(Shape::of_keys(&self.keys, false));
        }
        if let Some(shape) = self.shape.get() {
            return Object::with_values(shape, values);
        }
        let object = Object::new();
        for (key, value) in self.keys.iter().zip(values) {
            object.literal_property(key.clone(), value);
        }
        object
    }
}

/// A read or assignment of a property with a fixed name.
#[derive(Debug)]
pub(super) struct Access {
    /// The index of its key.
    key: u32,
    /// How often it ran, up to `OFTEN`.
    uses: Cell<u8>,
    site: Cell<Option<&'static Site>>,
}

/// How often an access runs before it remembers where its property is.
const OFTEN: u8 = 8;
/// How many accesses of a thread can do so, as what they remember is never freed.
const MAX_SITES: usize = 4096;

thread_local! {
    /// How many accesses do.
    static SITES: Cell<usize> = const { Cell::new(0) };
}

impl Access {
    pub(super) fn new(key: u32) -> Self {
        Self {
            key,
            uses: Cell::new(0),
            site: Cell::new(None),
        }
    }

    pub(super) fn key<'c>(&self, code: &'c Code) -> &'c PropertyKey {
        &code.keys[self.key as usize]
    }

    /// Where the property was before, once this ran often.
    #[inline]
    pub(super) fn site(&self, code: &Code) -> Option<&'static Site> {
        self.site.get().or_else(|| self.count(code))
    }

    #[inline(never)]
    fn count(&self, code: &Code) -> Option<&'static Site> {
        let uses = self.uses.get();
        if uses < OFTEN {
            self.uses.set(uses + 1);
            return None;
        }
        let count = SITES.get();
        if count >= MAX_SITES || matches!(self.key(code), PropertyKey::Index(_)) {
            return None;
        }
        SITES.set(count + 1);
        self.site.set(Some(Site::of(self.key(code).clone())));
        self.site.get()
    }
}

/// Code that functions can be made of.
#[derive(Debug, Clone)]
pub(super) struct Compiled {
    pub(super) code: Rc<Code>,
    /// The same, as a function captures it.
    pub(super) captured: Binding,
}

impl Compiled {
    pub(super) fn new(code: Code) -> Self {
        let code = Rc::new(code);
        let captured = Binding::holding(Nullable::of(Instance::from_rc(code.clone())));
        Self { code, captured }
    }

    /// The code of a function that runs here.
    pub(super) fn of(function: &Object) -> Option<Rc<Code>> {
        let first = crate::function::captures_of(function)?.first()?;
        first.held()
    }
}

/// The slots of a function's first scope that hold what isn't a variable.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Context {
    pub(super) this: Option<u16>,
    pub(super) new_target: Option<u16>,
    pub(super) function: Option<u16>,
}

/// The strings of a tagged template, and the object that was made of them.
#[derive(Debug)]
pub(super) struct Template {
    pub(super) strings: Vec<(Option<JsString>, JsString)>,
    pub(super) object: RefCell<Option<Value>>,
}

/// The variables of a scope.
#[derive(Debug)]
pub(super) struct Layout {
    pub(super) kind: LayoutKind,
    /// Grows while the code in the scope is compiled.
    pub(super) variables: RefCell<Vec<Variable>>,
    /// Set for the first scope of a function that isn't an arrow function.
    pub(super) function: Option<FunctionScope>,
    /// Whether this is the outermost scope with the variables of a function's body.
    pub(super) starts_variables: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LayoutKind {
    /// Variables in slots.
    Slots,
    /// One variable that is a binding of its own.
    Single,
    /// The variables of a compiled function: two slots for each, with the functions that read and
    /// assign it.
    Outside,
    /// The object of a `with` statement.
    With,
    /// An object with the variables that direct `eval`s in the body of a sloppy function declare.
    Evaluated,
    /// The same for `eval`s in its parameters.
    EvaluatedParameters,
}

/// What code directly in a function can use besides variables.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct FunctionScope {
    /// `new.target`.
    pub(super) has_target: bool,
    /// `super.x`.
    pub(super) has_super: bool,
    /// `super()`.
    pub(super) is_derived: bool,
    /// The initialiser of a field, where `arguments` isn't allowed.
    pub(super) is_initializer: bool,
}

#[derive(Debug, Clone)]
pub(super) struct Variable {
    pub(super) name: Rc<str>,
    pub(super) kind: VariableKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VariableKind {
    /// `var`, a parameter or a function at the top of one. Starts as `undefined`.
    Var,
    /// `let` or a class.
    Let,
    Const,
    /// The name of a function expression inside of it. Assigning it only throws in strict code.
    FunctionName,
    /// The parameter of a `catch`, if it is a plain name: `eval` can declare a `var` like it.
    Catch,
}

impl Layout {
    pub(super) fn new(kind: LayoutKind) -> Self {
        Self {
            kind,
            variables: RefCell::default(),
            function: None,
            starts_variables: false,
        }
    }

    pub(super) fn position(&self, name: &str) -> Option<(u16, VariableKind)> {
        let variables = self.variables.borrow();
        let slot = variables.iter().position(|it| &*it.name == name)?;
        Some((index(slot), variables[slot].kind))
    }

    /// Declares a variable, or finds the one with that name.
    pub(super) fn declare(&self, name: &str, kind: VariableKind) -> u16 {
        if let Some((slot, _)) = self.position(name) {
            return slot;
        }
        let mut variables = self.variables.borrow_mut();
        variables.push(Variable {
            name: name.into(),
            kind,
        });
        index(variables.len() - 1)
    }
}

/// An index in an instruction. Code that needs larger ones doesn't fit in memory in practice.
pub(super) fn index(index: usize) -> u16 {
    u16::try_from(index).unwrap_or(u16::MAX)
}

/// Where a variable is that is found before the code runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    /// The index of its scope, counted from the outermost.
    pub(super) scope: u16,
    pub(super) slot: u16,
}

/// A place in the code to jump to.
pub(super) type Target = u32;

/// An instruction. Comments show the stack before and after, its top on the right.
#[derive(Debug, Clone, Copy)]
pub(super) enum Op {
    // Values.
    Undefined,
    Null,
    Boolean(bool),
    Number(f64),
    /// A string or `BigInt`.
    Value(u32),
    Key(u32),
    RegExp(u32),
    Template(u32),
    Pop,
    Dup,
    /// Copies the value that is this far below the top.
    Pick(u8),
    /// Moves the value that is this far below the top to the top.
    Pull(u8),
    /// Moves the top below this many values.
    Push(u8),

    // Variables.
    GetSlot(Place),
    /// value → value
    SetSlot(Place),
    /// value →
    InitializeSlot(Place),
    /// Throws, as the variable is constant, unless it has no value yet.
    AssignConstant(Place),
    /// Finds a variable by its name, for one of the next instructions.
    Resolve(u32),
    /// Takes the variable that was found, and pushes its value.
    GetReference,
    /// The same, but keeps it.
    PeekReference,
    /// `undefined` for one that doesn't exist.
    TypeofReference,
    /// value → value
    PutReference,
    /// → this function
    CallReference,
    /// → boolean
    DeleteReference,
    PushScope(u32),
    /// object →
    PushWith(u32),
    PushEvaluated(u32),
    /// value →; a scope of a single variable
    PushSingle(u32),
    PopScope,
    /// Replaces the innermost scope by a copy, for the next iteration of a loop.
    CopyScope,

    // What a function has.
    /// `this` from a slot, which a derived class's constructor may not have set yet.
    ThisSlot(Place),
    GlobalThis,
    /// Fills the slots of the code's [`Context`].
    KeepContext,
    Argument(u16),
    RestArguments(u16),
    /// → object; whether they change with the parameters, which are the scopes from this one on
    Arguments {
        mapped: bool,
        first: u16,
        count: u16,
    },
    /// Suspends a generator before its body.
    Start,

    // Operators.
    /// Forgets the variable that was found.
    PopReference,
    Binary(BinaryOp),
    Plus,
    Minus,
    Not,
    BitwiseNot,
    Typeof,
    ToNumeric,
    ToText,
    Increment,
    Decrement,

    // Properties.
    /// object → value; the index of an [`Access`]
    GetNamed(u32),
    /// object value → value; the index of an [`Access`]
    PutNamed(u32),
    /// object key → value
    GetElement,
    /// object key value → value
    PutElement,
    /// object key → object key; the key of a property that is read or assigned later
    ToElementKey,
    /// value → key
    ToPropertyKey,
    /// object key → boolean
    Delete,
    DeleteSuper,
    /// function → base
    SuperBase,
    /// this base key → value
    GetSuper(SuperBase),
    /// this base key value → value
    PutSuper(SuperBase),
    /// object name → value
    GetPrivate,
    /// object name value → value
    PutPrivate,
    /// name object → boolean
    InPrivate,
    /// → name
    NewPrivateName(u32),

    // Calls.
    /// this function arguments… → value; the text is for errors
    Call(u16, u32),
    New(u16, u32),
    /// The same with the arguments in a list.
    CallList(u32),
    NewList(u32),
    /// A direct `eval`, if the function is the original one.
    Evaluate(u16, u32),
    EvaluateList(u32),
    /// function → function parent, which `super(…)` constructs
    SuperConstructor,
    /// function parent new.target → object; the arguments are in a list, and `this` goes to the slot
    SuperCall(Place),
    /// specifier [options] → promise
    Import {
        has_options: bool,
    },

    // Lists: arguments, elements of arrays, keys.
    StartList,
    /// value →
    PushItem,
    PushHole,
    /// All arguments of the function.
    PushArguments,
    /// iterable →
    PushSpread(u32),
    /// → array
    ArrayFromList,
    /// source → object
    RestObject,

    // Objects.
    NewObject,
    /// values… → object; the index of a [`Literal`]
    Literal(u32),
    /// object value → object
    DefineNamed(u32),
    /// object key value → object
    DefineElement,
    /// object source → object
    CopyProperties,
    /// object value → object
    SetPrototype,
    /// object key function → object
    DefineMethod(MethodKind, bool),
    /// value → value
    RequireCoercible(u32),
    /// Joins this many texts.
    Concatenate(u16),

    // Functions and classes.
    /// → function
    Function(u32),
    /// key → key function
    FunctionForKey(u32, Prefix),
    /// The parent, if there is one → constructor prototype
    StartClass {
        constructor: u32,
        is_derived: bool,
        /// The name is the key below.
        named_by_key: bool,
    },
    /// key [initializer] →
    Field {
        is_static: bool,
        has_initializer: bool,
        is_private: bool,
    },
    /// name function →
    PrivateMethod {
        is_static: bool,
        kind: MethodKind,
    },
    /// function →
    StaticBlock,
    /// constructor prototype → constructor prototype; what instances get
    SetElements,
    /// constructor prototype → constructor; runs static initialisers
    FinishClass,

    // Jumps.
    Jump(Target),
    /// value →
    JumpIfTrue(Target),
    JumpIfFalse(Target),
    /// These keep the value if they jump.
    JumpKeepTrue(Target),
    JumpKeepFalse(Target),
    JumpKeepDefined(Target),
    /// value → value; or takes it if it is `undefined`
    JumpUnlessUndefined(Target),
    /// For `?.`: takes this many values if the top is `null` or `undefined`.
    ShortCircuit(u8, Target),

    // Iteration.
    /// iterable →; the text is for errors
    Iterate(u32),
    IterateAsync(u32),
    /// → value, or jumps at the end
    NextOr(Target),
    /// → promise of a result
    StartNext,
    /// result → value, or jumps at the end
    CompleteNext(Target),
    /// → value
    NextOrUndefined,
    /// → array
    RestItems,
    /// Closes the innermost iterator, unless it is done, and takes it.
    CloseIterator,
    /// object →
    Enumerate,
    NextKeyOr(Target),
    PopEnumerator,

    // Completions.
    /// Starts something that abrupt completions stop at.
    PushHandler(HandlerKind, Target),
    PopHandler,
    /// Enters a `finally` block after a normal completion.
    Finally,
    EndFinally,
    /// Goes on at the handler with this number.
    Leave(u16, Target),
    Return,
    Throw,
    SetCompletion,
    GetCompletion,
    /// value → value; adds a resource
    Using {
        is_async: bool,
    },
    StartDisposables,
    Dispose {
        is_async: bool,
    },

    // Suspending.
    Await,
    Yield,
    YieldDelegate,

    // Declarations of scripts and `eval`.
    DeclareVariable(u32),
    /// function →
    DeclareFunction(u32),
    /// value →; `let`, `const` and classes of scripts
    InitializeScript(u32),
    /// Assigns a `var` from the function with its name in a block.
    PutVariable(u32),
}

const _: () = assert!(size_of::<Op>() <= 16);

impl Op {
    /// Whether functions or other code can keep the scopes that there are at this instruction.
    pub(super) fn can_capture(&self) -> bool {
        matches!(
            self,
            Self::Function(_)
                | Self::FunctionForKey(..)
                | Self::StartClass { .. }
                | Self::Evaluate(..)
                | Self::EvaluateList(_)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BinaryOp {
    LooselyEqual,
    LooselyUnequal,
    StrictlyEqual,
    StrictlyUnequal,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Exponentiate,
    ShiftLeft,
    ShiftRight,
    ShiftRightUnsigned,
    Or,
    Xor,
    And,
    In,
    Instanceof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MethodKind {
    Method,
    Getter,
    Setter,
}

/// What `super` starts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SuperBase {
    Object,
    /// Functions of compiled code that read and assign what its `super` has.
    Outside,
}

/// What comes before a property's key in the name of its function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Prefix {
    None,
    Get,
    Set,
}

/// What happens when something ends abruptly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HandlerKind {
    /// Goes on at the target if a value was thrown, with that on the stack.
    Catch,
    /// Goes on at the target whatever happened.
    Finally,
    /// Closes the innermost iterator.
    Iterator,
    AsyncIterator,
    /// Disposes the innermost resources.
    Disposables,
    AsyncDisposables,
    /// Something that `break` or `continue` go to.
    Mark,
    /// The same for `continue`, with the loop's next value on the stack, which is taken before.
    Step,
}

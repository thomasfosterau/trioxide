//! Bindings of Environment Records (ECMA-262 §9.1).
//!
//! The compiler resolves every name, so there are no records at run time, only their bindings.
//! A variable no closure captures is a plain Rust variable on the stack; the rest are
//! [`Binding`]s, which every closure over the variable shares.

use std::{cell::RefCell, rc::Rc, thread::LocalKey};

use crate::{Completion, PrivateName, Throw, Value, error, trace::Tracer};

/// A binding several functions can share.
#[derive(Debug, Clone, Default)]
pub struct Binding(Rc<RefCell<Option<Value>>>);

impl Binding {
    /// `CreateMutableBinding` or `CreateImmutableBinding`: a binding without a value, which
    /// can't be used until it is initialised.
    pub fn uninitialized() -> Self {
        Self::default()
    }

    /// A binding that starts with a value.
    pub fn new(value: Value) -> Self {
        Self(Rc::new(RefCell::new(Some(value))))
    }

    /// `InitializeBinding`.
    pub fn initialize(&self, value: Value) {
        *self.0.borrow_mut() = Some(value);
    }

    /// `GetBindingValue`: throws a `ReferenceError` before initialisation.
    pub fn get(&self, name: &str) -> Completion {
        match &*self.0.borrow() {
            Some(value) => Ok(value.clone()),
            None => Err(uninitialized(name)),
        }
    }

    /// The value of a binding the compiler knows is initialised.
    pub fn value(&self) -> Value {
        self.0.borrow().clone().unwrap_or_default()
    }

    /// `SetMutableBinding`: throws a `ReferenceError` before initialisation.
    pub fn set(&self, name: &str, value: Value) -> Completion<()> {
        let mut slot = self.0.borrow_mut();
        if slot.is_none() {
            return Err(uninitialized(name));
        }
        *slot = Some(value);
        Ok(())
    }

    /// Traces what the binding refers to.
    #[cfg_attr(not(test), expect(dead_code, reason = "for the cycle collector"))]
    pub(crate) fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        tracer.cell(&self.0);
    }

    /// The private name this binding holds.
    pub fn private_name(&self) -> PrivateName {
        PrivateName::from_value(self.value())
    }

    /// One iteration's part of `CreatePerIterationEnvironment`: a new binding with the same
    /// value.
    #[must_use]
    pub fn copy(&self) -> Self {
        Self(Rc::new(RefCell::new(self.0.borrow().clone())))
    }

    /// `BindThisValue`, for the `this` of a derived class's constructor.
    pub fn bind_this(&self, this: Value) -> Completion {
        if self.0.borrow().is_some() {
            return Err(error::reference_error(
                "Super constructor may only be called once",
            ));
        }
        self.initialize(this.clone());
        Ok(this)
    }

    /// `GetThisBinding` in a derived class's constructor.
    pub fn this(&self) -> Completion {
        self.0.borrow().clone().ok_or_else(|| {
            error::reference_error(
                "Must call super constructor in derived class before accessing 'this' or \
                 returning from derived constructor",
            )
        })
    }
}

fn uninitialized(name: &str) -> Throw {
    error::reference_error(&format!("Cannot access '{name}' before initialization"))
}

/// Assigning to a `const`.
pub fn assign_to_constant<T>() -> Completion<T> {
    Err(error::type_error("Assignment to constant variable."))
}

/// A module's top-level bindings: like [`Binding`], for the statics modules keep them in.
pub trait ModuleBinding {
    /// See [`Binding::initialize`].
    fn initialize(&'static self, value: Value);
    /// See [`Binding::get`].
    fn get(&'static self, name: &str) -> Completion;
    /// See [`Binding::value`].
    fn value(&'static self) -> Value;
    /// See [`Binding::set`].
    fn set(&'static self, name: &str, value: Value) -> Completion<()>;
    /// See [`Binding::private_name`].
    fn private_name(&'static self) -> PrivateName;
    /// The binding itself, for module namespace objects.
    fn binding(&'static self) -> Binding;
}

impl ModuleBinding for LocalKey<Binding> {
    fn initialize(&'static self, value: Value) {
        self.with(|binding| binding.initialize(value));
    }

    fn get(&'static self, name: &str) -> Completion {
        self.with(|binding| binding.get(name))
    }

    fn value(&'static self) -> Value {
        self.with(Binding::value)
    }

    fn set(&'static self, name: &str, value: Value) -> Completion<()> {
        self.with(|binding| binding.set(name, value))
    }

    fn private_name(&'static self) -> PrivateName {
        self.with(Binding::private_name)
    }

    fn binding(&'static self) -> Binding {
        self.with(Clone::clone)
    }
}

/// Declares a module's top-level bindings.
#[macro_export]
macro_rules! module_environment {
    ($($name:ident),* $(,)?) => {
        ::std::thread_local! {
            $(pub static $name: $crate::Binding = $crate::Binding::uninitialized();)*
        }
    };
}

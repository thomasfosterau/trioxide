//! What objects and bindings refer to, for finding reference cycles.
//!
//! Reference counting alone never frees objects that refer to each other. Finding them takes
//! every counted reference an object holds, which [`Trace`] reports. One method does both halves
//! of the work, depending on the [`Tracer`]: it reports the references, or it drops those that
//! can change, which breaks the cycle.
//!
//! The rules for an implementation:
//!
//! - Report a reference once for each time it is counted. One that isn't reported only keeps
//!   its cycle in memory, so what can't be looked into (a Rust closure) is left out. A
//!   suspended body reports its variables through [`keeping`](crate::keeping()). One reported too
//!   often would empty an object that is in use.
//! - Report what is behind an `Rc` of its own only while nothing else shares that `Rc`.
//! - What a [`RefCell`] holds goes through [`Tracer::cell`], so that it can be dropped.

use std::{cell::RefCell, collections::VecDeque};

use crate::{
    Abrupt, Binding, Object, Property, PropertyValue, Throw, Value,
    heap::{Header, Members},
    instance::Counted,
};

/// Something that can hold counted references.
pub(crate) trait Trace {
    /// Passes every reference to `tracer`.
    fn trace(&self, tracer: &mut Tracer<'_>);
}

/// A counted reference.
#[derive(Clone, Copy)]
pub(crate) enum Reference<'a> {
    Object(&'a Object),
    Binding(&'a Binding),
    /// With its header, as only a call of one of its methods could find that.
    Instance(&'a dyn Counted, &'a Header),
}

impl<'a> Reference<'a> {
    #[inline]
    pub(crate) fn instance<T: Counted>(instance: &'a T) -> Self {
        Reference::Instance(instance, instance.header())
    }
}

/// What [`Trace::trace`] is called for.
pub(crate) enum Tracer<'a> {
    /// Reporting references.
    Visit(&'a mut dyn FnMut(Reference<'_>)),
    /// Accounting for references, which is most of what the collector does.
    Count(&'a mut Members),
    /// Emptying every [`RefCell`].
    Clear,
}

impl Tracer<'_> {
    #[inline]
    pub(crate) fn is_clearing(&self) -> bool {
        matches!(self, Self::Clear)
    }

    #[inline]
    pub(crate) fn instance(&mut self, instance: &impl Counted) {
        match self {
            Self::Visit(visit) => visit(Reference::instance(instance)),
            Self::Count(members) => {
                members.explain(instance.header(), |members| {
                    members.add(Reference::instance(instance));
                });
            }
            Self::Clear => {}
        }
    }

    #[inline]
    fn reference(&mut self, reference: Reference<'_>) {
        match self {
            Self::Visit(visit) => visit(reference),
            Self::Count(members) => {
                members.explain(reference.header(), |members| members.add(reference));
            }
            Self::Clear => {}
        }
    }

    /// Traces what a cell holds, or drops it. A cell that is borrowed is left alone: whatever
    /// borrows it keeps its object alive.
    pub(crate) fn cell<T: Trace + Default>(&mut self, cell: &RefCell<T>) {
        if !self.is_clearing() {
            if let Ok(value) = cell.try_borrow() {
                value.trace(self);
            }
            return;
        }
        // Dropped after the borrow ends.
        let _taken = cell
            .try_borrow_mut()
            .map(|mut value| std::mem::take(&mut *value));
    }
}

impl Trace for Object {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.reference(Reference::Object(self));
    }
}

impl Trace for Binding {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        if !self.holds_primitive() {
            tracer.reference(Reference::Binding(self));
        }
    }
}

impl Trace for Value {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        if let Self::Object(object) = self {
            object.trace(tracer);
        }
    }
}

impl Trace for Property {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match &self.value {
            PropertyValue::Data(value) => value.trace(tracer),
            PropertyValue::Accessor(get, set) => {
                get.trace(tracer);
                set.trace(tracer);
            }
        }
    }
}

impl Trace for Throw {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.value().trace(tracer);
    }
}

impl Trace for Abrupt {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self {
            Self::Throw(value) | Self::Return(value) => value.trace(tracer),
            Self::Break(_) | Self::Continue(_) => {}
        }
    }
}

impl<T: Trace> Trace for Option<T> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        if let Some(value) = self {
            value.trace(tracer);
        }
    }
}

impl<T: Trace, E: Trace> Trace for Result<T, E> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        match self {
            Ok(value) => value.trace(tracer),
            Err(error) => error.trace(tracer),
        }
    }
}

impl<T: Trace + ?Sized> Trace for Box<T> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        (**self).trace(tracer);
    }
}

impl<T: Trace> Trace for [T] {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        for value in self {
            value.trace(tracer);
        }
    }
}

impl<T: Trace> Trace for Vec<T> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.as_slice().trace(tracer);
    }
}

impl<T: Trace> Trace for VecDeque<T> {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        for value in self {
            value.trace(tracer);
        }
    }
}

impl<A: Trace, B: Trace> Trace for (A, B) {
    fn trace(&self, tracer: &mut Tracer<'_>) {
        self.0.trace(tracer);
        self.1.trace(tracer);
    }
}

#[cfg(test)]
mod tests {
    use super::{Reference, Tracer};
    use crate::{
        Binding, FunctionKind, Object, Value, call, create_array_from_list, function_create, get_v,
        make_method, realm::intrinsics,
    };

    /// How often `holder` reports `held`.
    fn reports(holder: &Object, held: &Object) -> usize {
        let mut count = 0;
        holder.trace_contents(&mut Tracer::Visit(&mut |reference| {
            if matches!(reference, Reference::Object(object) if object == held) {
                count += 1;
            }
        }));
        count
    }

    fn new(constructor: &str, arguments: &[Value]) -> Object {
        let global = Value::from(&intrinsics().global);
        let constructor = get_v(&global, &constructor.into()).unwrap();
        let constructor = constructor.as_object().unwrap();
        constructor.construct(arguments, constructor).unwrap()
    }

    fn method(object: &Object, name: &str, arguments: &[Value]) -> Value {
        let method = get_v(&object.into(), &name.into()).unwrap();
        call(&method, &object.into(), arguments).unwrap()
    }

    /// Whatever keeps an object must report each reference it counts, and lose those that can
    /// change when it is cleared.
    #[test]
    fn reports_every_counted_reference_once() {
        type Hold = fn(&Object) -> Object;
        let cases: &[(&str, Hold)] = &[
            ("property", |held| {
                let object = Object::new();
                object.literal_property("own".into(), held.into());
                object
            }),
            ("prototype", |held| Object::create(Some(held.clone()))),
            ("array", |held| {
                create_array_from_list([held.into(), held.into()])
            }),
            ("sparse array", |held| {
                let array = create_array_from_list([held.into()]);
                array.prevent_extensions().unwrap();
                array
            }),
            ("map", |held| {
                let map = new("Map", &[]);
                method(&map, "set", &[held.into(), held.into()]);
                map
            }),
            ("set", |held| {
                let set = new("Set", &[]);
                method(&set, "add", &[held.into()]);
                set
            }),
            ("weak map's value", |held| {
                let key = Object::new();
                let map = new("WeakMap", &[]);
                method(&map, "set", &[(&key).into(), held.into()]);
                key
            }),
            ("promise", |held| {
                let promise = crate::promise::new_promise();
                crate::promise::fulfill_promise(&promise, held.into());
                promise
            }),
            ("proxy", |held| new("Proxy", &[held.into(), held.into()])),
            ("disposable stack", |held| {
                let stack = new("DisposableStack", &[]);
                let dispose = function_create(FunctionKind::Method, &"".into(), 0, [], |_| {
                    Ok(Value::Undefined)
                });
                method(&stack, "adopt", &[held.into(), dispose.into()]);
                stack
            }),
            ("home object", |held| {
                let function = function_create(FunctionKind::Method, &"".into(), 0, [], |_| {
                    Ok(Value::Undefined)
                });
                make_method(&function, held);
                function
            }),
        ];
        for (name, hold) in cases {
            let held = Object::new();
            let holder = hold(&held);
            let counted = held.strong_count() - 1;
            assert!(counted > 0, "{name}: holds nothing");
            assert_eq!(reports(&holder, &held), counted, "{name}: reports");
            holder.trace_contents(&mut Tracer::Clear);
            assert_eq!(held.strong_count(), 1, "{name}: still held after clearing");
        }
    }

    /// References that can't change are reported but stay.
    #[test]
    fn captured_bindings_are_reported() {
        let held = Object::new();
        let binding = Binding::new((&held).into());
        let function = function_create(FunctionKind::Method, &"".into(), 0, [&binding], |_| {
            Ok(Value::Undefined)
        });
        let mut bindings = 0;
        function.trace_contents(&mut Tracer::Visit(&mut |reference| {
            if let Reference::Binding(captured) = reference {
                captured.trace_contents(&mut Tracer::Visit(&mut |reference| {
                    bindings += usize::from(
                        matches!(reference, Reference::Object(object) if *object == held),
                    );
                }));
            }
        }));
        assert_eq!(bindings, 1);
        binding.trace_contents(&mut Tracer::Clear);
        assert_eq!(held.strong_count(), 1);
    }

    /// Clearing a map must not take the entries from an iterator still over them.
    #[test]
    fn a_shared_table_is_left_alone() {
        let held = Object::new();
        let map = new("Map", &[]);
        method(&map, "set", &[1.0.into(), (&held).into()]);
        let Value::Object(iterator) = method(&map, "values", &[]) else {
            panic!("an iterator is an object");
        };
        assert_eq!(reports(&map, &held), 0);
        map.trace_contents(&mut Tracer::Clear);
        drop(map);
        let next = method(&iterator, "next", &[]);
        let value = get_v(&next, &"value".into()).unwrap();
        assert_eq!(value.as_object(), Some(&held));
    }
}

//! What Node's modules keep for an object of the program, where programs hardly see it.

/// Makes a struct something that an object of the program can keep.
macro_rules! faced {
    ($name:ident, $class:ident, [$($link:ident),*], |$this:ident, $links:ident| $more:block) => {
        thread_local! {
            static $class: trioxide_ecma::FacedClass = trioxide_ecma::FacedClass::of_literal(Vec::new());
        }

        impl trioxide_ecma::Cyclic for $name {
            fn header(&self) -> &trioxide_ecma::Header {
                &self.header
            }

            fn trace(&self, $links: &mut trioxide_ecma::Links<'_, '_>) {
                $links.face(&self.face);
                $($links.value(&self.$link);)*
                let $this = self;
                $more
            }
        }

        impl trioxide_ecma::Faced for $name {
            fn face(&self) -> &trioxide_ecma::Face {
                &self.face
            }

            fn class(&self) -> &'static std::thread::LocalKey<trioxide_ecma::FacedClass> {
                &$class
            }

            fn read(_: &trioxide_ecma::Instance<Self>, _: usize) -> trioxide_ecma::Value {
                trioxide_ecma::Value::Undefined
            }

            fn position(&self, _: &[u8]) -> Option<usize> {
                None
            }

            fn write(_: &trioxide_ecma::Instance<Self>, _: usize, _: trioxide_ecma::Value) -> trioxide_ecma::Completion<()> {
                Ok(())
            }

            fn is_assigned(&self, _: usize) -> bool {
                true
            }
        }
    };
}

/// Declares a state that an object keeps under a Symbol, where programs hardly see it.
macro_rules! state {
    ($name:ident, $key:ident, $class:ident, [$($link:ident),*], |$this:ident, $links:ident| $more:block) => {
        thread_local! {
            pub(crate) static $key: trioxide_ecma::Symbol = trioxide_ecma::Symbol::new(Some("kState".into()));
        }

        $crate::hidden::faced!($name, $class, [$($link),*], |$this, $links| $more);

        impl $name {
            /// Gives an object a state of its own.
            pub(crate) fn put_into(self, object: &trioxide_ecma::Value) -> trioxide_ecma::Instance<Self> {
                let state = trioxide_ecma::Instance::new(self);
                if let trioxide_ecma::Value::Object(object) = object {
                    let key = $key.with(Clone::clone);
                    object.define_value(key, trioxide_ecma::face(&state), trioxide_ecma::Attributes::HIDDEN);
                }
                state
            }
        }
    };
}

pub(crate) use faced;
pub(crate) use state;

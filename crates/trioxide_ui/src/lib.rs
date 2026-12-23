//! What an app compiled by `trioxide_svelte` runs on: Svelte 5's state and template blocks and
//! SvelteKit's client-side routing, in Rust.
//!
//! WASM can't reach the DOM itself, so [`dom`] calls a fixed set of functions that `host.js`
//! provides. That file is the only JavaScript of a compiled app and knows nothing about it.
//!
//! State follows Svelte's: a [`Slot`] is a signal, an object put into one becomes a deep copy
//! whose fields are signals too ([`Data::into_state`]), and effects run once per event, parents first.
//! A page runs on one thread, so everything is `Rc` and thread-local.

mod blocks;
mod data;
mod dom;
mod list;
mod router;
mod state;

// Not a crate of its own: the builder writes both runtimes' sources to the same places.
#[path = "../../trioxide_node/src/convert.rs"]
mod convert;

pub use crate::{
    blocks::{each, if_block, keyed_each, switch},
    convert::*,
    data::{Data, Fields, Function, Key, Object, js_trim, round},
    dom::{
        Event, Node, Target, attribute, bind_checked, bind_number, bind_value, class, console_log,
        dynamic_attribute, dynamic_property, dynamic_scalar, dynamic_text, dynamic_value, element,
        inside, listen, property, text, throw, title,
    },
    list::List,
    router::{App, Children, ERROR_PAGE, HttpError, Routes, Segment, pathname, run},
    state::{Derived, Slot, prop},
};

/// Declares the fields of a JS object type; the objects are [`Object`]s of it.
#[macro_export]
macro_rules! object {
    (struct $name:ident { $($field:ident: $ty:ty),* $(,)? }) => {
        struct $name {
            __state: bool,
            $($field: $crate::Slot<$ty>,)*
        }
        impl $name {
            fn new($($field: $ty),*) -> $crate::Object<Self> {
                $crate::Object::new(Self {
                    __state: false,
                    $($field: $crate::Slot::field($field, false),)*
                })
            }
        }
        impl $crate::Fields for $name {
            fn is_state(&self) -> bool {
                self.__state
            }
            fn state_copy(&self) -> Self {
                Self {
                    __state: true,
                    $($field: $crate::Slot::field(self.$field.get(), true),)*
                }
            }
        }
    };
}

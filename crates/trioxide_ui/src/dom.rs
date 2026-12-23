//! The DOM, through `host.js`.

use std::rc::Rc;

use crate::{
    Data, number_from_string, number_to_string,
    state::{effect, on_end},
};

/// The functions `host.js` provides. Strings are UTF-8 at an address with a length.
#[cfg(target_arch = "wasm32")]
mod host {
    #[link(wasm_import_module = "ui")]
    unsafe extern "C" {
        pub safe fn element(name: *const u8, length: usize) -> u32;
        pub safe fn text(value: *const u8, length: usize) -> u32;
        pub safe fn set_text(node: u32, value: *const u8, length: usize);
        pub safe fn set_attribute(
            node: u32,
            name: *const u8,
            name_length: usize,
            value: *const u8,
            length: usize,
        );
        pub safe fn remove_attribute(node: u32, name: *const u8, length: usize);
        pub safe fn set_property(node: u32, name: *const u8, length: usize, value: u32);
        /// A property if there is one of this name, else an attribute.
        pub safe fn set_scalar(
            node: u32,
            name: *const u8,
            length: usize,
            value: f64,
            is_boolean: u32,
        );
        pub safe fn set_value(node: u32, value: *const u8, length: usize);
        pub safe fn insert(parent: u32, node: u32, before: u32);
        pub safe fn remove_range(first: u32, last: u32);
        pub safe fn move_range(first: u32, last: u32, before: u32);
        pub safe fn release(node: u32);
        pub safe fn listen(node: u32, event: *const u8, length: usize, handler: u32);
        pub safe fn checked(node: u32) -> u32;
        pub safe fn prevent_default();
        pub safe fn title(value: *const u8, length: usize);
        pub safe fn log(value: *const u8, length: usize);
        pub safe fn throw(value: *const u8, length: usize) -> !;
        /// Prepares a string for `take` and returns its length.
        pub safe fn string(which: u32, node: u32) -> usize;
        pub fn take(to: *mut u8);
    }
}

/// So that what doesn't touch the DOM can be tested natively.
#[cfg(not(target_arch = "wasm32"))]
mod host {
    macro_rules! absent {
        ($($name:ident($($ty:ty),*) $(-> $ret:ty)?;)*) => {
            $(pub fn $name($(_: $ty),*) $(-> $ret)? {
                unimplemented!("there is no DOM here")
            })*
        };
    }
    absent! {
        element(*const u8, usize) -> u32;
        text(*const u8, usize) -> u32;
        set_text(u32, *const u8, usize);
        set_attribute(u32, *const u8, usize, *const u8, usize);
        remove_attribute(u32, *const u8, usize);
        set_property(u32, *const u8, usize, u32);
        set_scalar(u32, *const u8, usize, f64, u32);
        set_value(u32, *const u8, usize);
        insert(u32, u32, u32);
        remove_range(u32, u32);
        move_range(u32, u32, u32);
        release(u32);
        listen(u32, *const u8, usize, u32);
        checked(u32) -> u32;
        prevent_default();
        title(*const u8, usize);
        log(*const u8, usize);
        string(u32, u32) -> usize;
    }

    pub fn throw(text: *const u8, length: usize) -> ! {
        // SAFETY: `super::throw` passes a string.
        let text = unsafe { std::slice::from_raw_parts(text, length) };
        panic!("{}", String::from_utf8_lossy(text))
    }

    /// # Safety
    /// None: it only panics.
    pub unsafe fn take(_: *mut u8) {
        unimplemented!("there is no DOM here")
    }
}

/// Which string [`read`] gets.
#[derive(Clone, Copy)]
pub enum Text {
    Pathname = 0,
    EventKey = 1,
    Value = 2,
    /// The path of a link the host asks about.
    Link = 3,
}

pub fn read(text: Text) -> String {
    read_of(text, NONE)
}

fn read_of(text: Text, node: Node) -> String {
    let length = host::string(text as u32, node.0);
    let mut bytes = vec![0; length];
    // SAFETY: the host writes exactly the length it returned.
    unsafe { host::take(bytes.as_mut_ptr()) };
    String::from_utf8(bytes).unwrap_or_default()
}

/// An uncaught exception. The host reports it, and stops the app.
pub fn throw(error: &str) -> ! {
    host::throw(error.as_ptr(), error.len())
}

/// `console.log` of already formatted text.
pub fn console_log(line: &str) {
    host::log(line.as_ptr(), line.len());
}

/// A DOM node: its index in the host's table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node(u32);

/// "No node" for the host, whose table starts at the element the app is in.
const NONE: Node = Node(u32::MAX);

impl Node {
    fn owned(self) -> Self {
        on_end(move || host::release(self.0));
        self
    }
}

/// Where new nodes go.
#[derive(Debug, Clone, Copy)]
pub struct Target {
    parent: Node,
    before: Node,
}

impl Target {
    /// The end of the element the app is in.
    pub fn root() -> Self {
        inside(Node(0))
    }

    fn insert(self, node: Node) {
        host::insert(self.parent.0, node.0, self.before.0);
    }
}

/// The end of `node`.
pub fn inside(node: Node) -> Target {
    Target {
        parent: node,
        before: NONE,
    }
}

/// A run of siblings that a block adds, moves and removes together, between two empty texts.
#[derive(Debug, Clone, Copy)]
pub struct Range {
    first: Node,
    last: Node,
}

impl Range {
    /// An empty one. Its markers belong to the current scope.
    pub fn new(at: Target) -> Self {
        Self {
            first: text(at, ""),
            last: text(at, ""),
        }
    }

    /// Its end, seen from inside.
    pub fn end(self, at: Target) -> Target {
        Target {
            parent: at.parent,
            before: self.last,
        }
    }

    /// Just before it.
    pub fn before(self, at: Target) -> Target {
        Target {
            parent: at.parent,
            before: self.first,
        }
    }

    pub fn remove(self) {
        host::remove_range(self.first.0, self.last.0);
    }

    /// Moves it to `at`, unless it is there.
    pub fn move_to(self, at: Target) {
        host::move_range(self.first.0, self.last.0, at.before.0);
    }
}

/// Adds an element.
pub fn element(at: Target, name: &str) -> Node {
    let node = Node(host::element(name.as_ptr(), name.len())).owned();
    at.insert(node);
    node
}

/// Adds a text.
pub fn text(at: Target, value: &str) -> Node {
    let node = Node(host::text(value.as_ptr(), value.len())).owned();
    at.insert(node);
    node
}

/// Adds a text that follows `value`.
pub fn dynamic_text(at: Target, value: impl Fn() -> String + 'static) {
    let node = text(at, "");
    let mut old = String::new();
    effect(move || {
        let new = value();
        if new != old {
            host::set_text(node.0, new.as_ptr(), new.len());
            old = new;
        }
    });
}

/// Sets an attribute.
pub fn attribute(node: Node, name: &str, value: &str) {
    host::set_attribute(
        node.0,
        name.as_ptr(),
        name.len(),
        value.as_ptr(),
        value.len(),
    );
}

/// Keeps an attribute at `value`; without one it is removed.
pub fn dynamic_attribute(
    node: Node,
    name: &'static str,
    value: impl Fn() -> Option<String> + 'static,
) {
    let mut old = None;
    effect(move || {
        let new = value();
        if new != old {
            match &new {
                Some(new) => attribute(node, name, new),
                None => host::remove_attribute(node.0, name.as_ptr(), name.len()),
            }
            old = new;
        }
    });
}

/// A number or boolean given to an attribute.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scalar {
    /// A number.
    Number(f64),
    /// A boolean.
    Boolean(bool),
}

impl From<f64> for Scalar {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<bool> for Scalar {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}

/// Keeps the property `name`, or the attribute if the element has no such property, at `value`.
pub fn dynamic_scalar(
    node: Node,
    name: &'static str,
    value: impl Fn() -> Option<Scalar> + 'static,
) {
    let mut old = None;
    effect(move || {
        let new = value();
        if new != old {
            let (value, is_boolean) = match new {
                None => {
                    host::remove_attribute(node.0, name.as_ptr(), name.len());
                    old = None;
                    return;
                }
                Some(Scalar::Number(value)) => (value, 0),
                Some(Scalar::Boolean(value)) => (f64::from(u8::from(value)), 1),
            };
            host::set_scalar(node.0, name.as_ptr(), name.len(), value, is_boolean);
            old = new;
        }
    });
}

/// Sets a boolean property.
pub fn property(node: Node, name: &str, value: bool) {
    host::set_property(node.0, name.as_ptr(), name.len(), u32::from(value));
}

/// Keeps a boolean property at `value`.
pub fn dynamic_property(node: Node, name: &'static str, value: impl Fn() -> bool + 'static) {
    let mut old = None;
    effect(move || {
        let new = value();
        // The user can change `checked` too.
        if old != Some(new) || name == "checked" {
            property(node, name, new);
            old = Some(new);
        }
    });
}

/// Keeps an input's value at `value`.
pub fn dynamic_value(node: Node, value: impl Fn() -> String + 'static) {
    effect(move || set_value(node, &value()));
}

/// Keeps the document's title at `value`.
pub fn title(value: impl Fn() -> String + 'static) {
    effect(move || {
        let value = value();
        host::title(value.as_ptr(), value.len());
    });
}

/// The event being handled.
#[derive(Debug, Clone, Copy)]
pub struct Event(());

impl Event {
    /// `event.preventDefault()`.
    pub fn prevent_default(self) {
        host::prevent_default();
    }

    /// `event.key`.
    pub fn key(self) -> String {
        read(Text::EventKey)
    }
}

impl Data for Event {
    fn same(&self, _: &Self) -> bool {
        true
    }
}

type Handler = Rc<dyn Fn(Event)>;

thread_local! {
    static HANDLERS: std::cell::RefCell<Handlers> = const {
        std::cell::RefCell::new(Handlers { all: Vec::new(), free: Vec::new() })
    };
}

#[derive(Default)]
struct Handlers {
    all: Vec<Option<Handler>>,
    free: Vec<usize>,
}

/// Calls `handler` for each `event` of `node`.
pub fn listen(node: Node, event: &str, handler: impl Fn(Event) + 'static) {
    let handler: Handler = Rc::new(handler);
    let index = HANDLERS.with_borrow_mut(|handlers| {
        if let Some(index) = handlers.free.pop() {
            handlers.all[index] = Some(handler);
            index
        } else {
            handlers.all.push(Some(handler));
            handlers.all.len() - 1
        }
    });
    let id = u32::try_from(index).expect("fewer than 2^32 handlers");
    host::listen(node.0, event.as_ptr(), event.len(), id);
    on_end(move || {
        HANDLERS.with_borrow_mut(|handlers| {
            handlers.all[index] = None;
            handlers.free.push(index);
        });
    });
}

/// Handles the host's current event.
pub fn dispatch(handler: u32) {
    let handler = HANDLERS.with_borrow(|handlers| {
        let index = usize::try_from(handler).ok()?;
        handlers.all.get(index)?.clone()
    });
    if let Some(handler) = handler {
        handler(Event(()));
    }
}

/// `bind:value` of a text input.
pub fn bind_value(node: Node, get: impl Fn() -> String + 'static, set: impl Fn(String) + 'static) {
    listen(node, "input", move |_| set(read_of(Text::Value, node)));
    effect(move || set_value(node, &get()));
}

/// `bind:value` of a number input, which is `null` when empty.
pub fn bind_number(
    node: Node,
    get: impl Fn() -> Option<f64> + 'static,
    set: impl Fn(Option<f64>) + 'static,
) {
    let input = move || {
        let value = read_of(Text::Value, node);
        (!value.is_empty()).then(|| number_from_string(&value))
    };
    listen(node, "input", move |_| set(input()));
    effect(move || {
        let value = get();
        // Another way to write the same number is left alone.
        if value != input() {
            set_value(node, &value.map_or_else(String::new, number_to_string));
        }
    });
}

/// `bind:checked`.
pub fn bind_checked(node: Node, get: impl Fn() -> bool + 'static, set: impl Fn(bool) + 'static) {
    listen(node, "change", move |_| set(host::checked(node.0) != 0));
    dynamic_property(node, "checked", get);
}

fn set_value(node: Node, value: &str) {
    host::set_value(node.0, value.as_ptr(), value.len());
}

/// The value of a `class` attribute: the component's `scope` class added to `value`.
pub fn class(value: &str, scope: &str) -> Option<String> {
    match (value.is_empty(), scope.is_empty()) {
        (true, true) => None,
        (true, _) => Some(scope.to_string()),
        (_, true) => Some(value.to_string()),
        _ => Some(format!("{value} {scope}")),
    }
}

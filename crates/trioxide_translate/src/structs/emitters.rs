//! Classes that extend Node's `EventEmitter`.
//!
//! Its methods are JavaScript and get the object that stands for an instance, see
//! [`super::opened`]. The constructor only runs once there is such an object, as long as it gets no
//! options. So an instance that nothing listens to or emits from costs no more than others. The
//! properties that the constructor makes are fields of the struct, before those of the class, so
//! that the object has all of them in the order that Node has.

use oxc_ast::ast::{Argument, Expression};
use oxc_ast_visit::Visit as _;

use super::{Assigned, Candidate, Families, FieldSource, Key, Slot, Ty, Walker};
use crate::analysis::Type;

/// The class of `node:events`, as its module has it.
pub const EMITTER: &str = "EventEmitter";

/// The properties that its constructor makes. Those with symbols come after all others anyway.
pub(super) const STATE: [&str; 3] = ["_events", "_eventsCount", "_maxListeners"];

/// Whether instances inherit something with a name that isn't of the program's class.
fn is_inherited(name: &str) -> bool {
    STATE.contains(&name)
        || matches!(
            name,
            "addListener"
                | "emit"
                | "eventNames"
                | "getMaxListeners"
                | "listenerCount"
                | "listeners"
                | "off"
                | "on"
                | "once"
                | "prependListener"
                | "prependOnceListener"
                | "rawListeners"
                | "removeAllListeners"
                | "removeListener"
                | "setMaxListeners"
        )
}

/// Whether these can be passed to its constructor.
pub(super) fn can_give(arguments: &[Argument<'_>]) -> bool {
    arguments.len() <= 1 && arguments.iter().all(|it| it.as_expression().is_some())
}

impl<'a> Candidate<'a> {
    pub(super) fn emitter_state() -> impl Iterator<Item = FieldSource<'a>> {
        STATE.into_iter().map(|name| FieldSource {
            key: Key::Public(name),
            name,
            is_declared: false,
            initializer: None,
            is_definite: true,
            is_present: false,
        })
    }

    /// Whether no field takes the place of something that instances inherit, for a class that
    /// extends `EventEmitter`, directly if `is_direct`.
    pub(super) fn fits_emitter(&self, is_direct: bool) -> bool {
        let fields = self
            .fields
            .iter()
            .skip(if is_direct { STATE.len() } else { 0 });
        let mut keys = fields.map(|it| it.key);
        keys.all(|key| !matches!(key, Key::Public(name) | Key::Bound(name) if is_inherited(name)))
            && !self.methods.iter().any(
                |(key, _)| matches!(key.property(), Key::Public(name) if STATE.contains(&name)),
            )
    }
}

impl<'a> Families<'a> {
    /// The class of a line that extends `EventEmitter`, if one does.
    pub(super) fn emitter(&self, all: &[Candidate<'a>], class: usize) -> Option<usize> {
        self.line(class).find(|it| all[*it].is_emitter)
    }
}

impl<'a> Walker<'_, '_, 'a> {
    /// Whether instances of a class inherit something with a name from `EventEmitter`.
    pub(super) fn inherits_from_emitter(&self, class: usize, name: &str) -> bool {
        let (candidates, families) = (&self.context.candidates, &self.context.families);
        is_inherited(name) && families.emitter(candidates, class).is_some()
    }

    /// Goes through what the constructor of `EventEmitter` gets for an instance of `class`.
    pub(super) fn give_emitter(&mut self, class: usize, options: Option<&Expression<'a>>) {
        if let Some(options) = options {
            self.visit_expression(options);
        }
        let root = self.context.families.root(class);
        for name in STATE {
            if let Some(field) = self.context.families.slot(root, Key::Public(name)) {
                self.join(Slot::Field(root, field), Ty::OTHER);
                self.value(root, field, Assigned::Known(Type::Any));
            }
        }
    }
}

//! What happens to the tests, as a stream of events, which the reporters read.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use trioxide_ecma::{self as js, Attributes, Completion, Object, Value};

use super::options::fail_process;
use crate::{access::call, common::object, errors::MAX_SAFE_INTEGER, streams};

/// Why a test didn't have to pass.
pub(super) enum Directive {
    Skip(Value),
    Todo(Value),
}

/// Which test an event is about.
pub(super) struct About<'t> {
    pub(super) nesting: u32,
    /// Where it is, which is only known of the root: the file of the program.
    pub(super) file: Option<&'t Value>,
}

impl About<'_> {
    fn locate(&self, data: &Object) {
        if let Some(file) = self.file {
            data.define_value("line", 1, Attributes::ALL);
            data.define_value("column", 1, Attributes::ALL);
            data.define_value("file", file.clone(), Attributes::ALL);
        }
    }

    fn data<const N: usize>(&self, properties: [(&str, Value); N]) -> Object {
        let data = plain(properties);
        self.locate(&data);
        data
    }
}

/// An object without a prototype.
pub(super) fn plain<const N: usize>(properties: [(&str, Value); N]) -> Object {
    let data = Object::create(None);
    for (name, value) in properties {
        data.define_value(name, value, Attributes::ALL);
    }
    data
}

pub(super) struct TestsStream {
    readable: Value,
    waiting: RefCell<VecDeque<Value>>,
    can_push: Cell<bool>,
}

impl TestsStream {
    pub(super) fn create() -> Completion<Rc<Self>> {
        let prototype = js::get_v_at(&streams::readable_class()?.into(), js::site!("prototype"))?;
        let readable = Object::create(prototype.as_object().cloned());
        let stream = Rc::new(Self {
            readable: (&readable).into(),
            waiting: RefCell::default(),
            can_push: Cell::new(true),
        });
        let own = stream.clone();
        let read = js::native_closure("_read", move |_| own.read());
        readable.define_value("_read", read, Attributes::HIDDEN);
        let options = object([
            ("objectMode", true.into()),
            ("highWaterMark", MAX_SAFE_INTEGER.into()),
        ]);
        streams::start_readable(&stream.readable, &options.into())?;
        Ok(stream)
    }

    /// The stream that the reporters read.
    pub(super) fn readable(&self) -> &Value {
        &self.readable
    }

    fn read(&self) -> Completion {
        self.can_push.set(true);
        loop {
            let next = self.waiting.borrow_mut().pop_front();
            let Some(message) = next else { break };
            if !self.send(message)? {
                break;
            }
        }
        Ok(Value::Undefined)
    }

    fn send(&self, message: Value) -> Completion<bool> {
        if self.can_push.get() {
            let can_push = js::to_boolean(&call!(&self.readable, "push", message));
            self.can_push.set(can_push);
        } else {
            self.waiting.borrow_mut().push_back(message);
        }
        Ok(self.can_push.get())
    }

    fn tell(&self, kind: &str, data: Object) -> Completion<()> {
        self.send(object([("type", kind.into()), ("data", data.into())]).into())?;
        Ok(())
    }

    /// `test:pass`, `test:fail` and `test:complete`.
    pub(super) fn result(
        &self,
        kind: &str,
        about: &About<'_>,
        number: &Value,
        name: &Value,
        (details, directive): (Object, Option<Directive>),
    ) -> Completion<()> {
        let data = about.data([
            ("name", name.clone()),
            ("nesting", about.nesting.into()),
            ("testNumber", number.clone()),
            ("details", details.into()),
        ]);
        let reason = |reason: Value| {
            if reason.is_nullish() {
                true.into()
            } else {
                reason
            }
        };
        match directive {
            Some(Directive::Skip(why)) => data.define_value("skip", reason(why), Attributes::ALL),
            Some(Directive::Todo(why)) => data.define_value("todo", reason(why), Attributes::ALL),
            None => {}
        }
        self.tell(kind, data)
    }

    pub(super) fn plan(&self, about: &About<'_>, count: u32) -> Completion<()> {
        let data = about.data([("nesting", about.nesting.into()), ("count", count.into())]);
        self.tell("test:plan", data)
    }

    /// `test:enqueue` and `test:dequeue`.
    pub(super) fn queue(
        &self,
        event: &str,
        about: &About<'_>,
        name: &Value,
        kind: &str,
    ) -> Completion<()> {
        let data = about.data([
            ("nesting", about.nesting.into()),
            ("name", name.clone()),
            ("type", kind.into()),
        ]);
        self.tell(event, data)
    }

    pub(super) fn start(&self, about: &About<'_>, name: &Value) -> Completion<()> {
        let data = about.data([("nesting", about.nesting.into()), ("name", name.clone())]);
        self.tell("test:start", data)
    }

    pub(super) fn diagnostic(&self, about: &About<'_>, message: Value) -> Completion<()> {
        let data = about.data([
            ("nesting", about.nesting.into()),
            ("message", message),
            ("level", "info".into()),
        ]);
        self.tell("test:diagnostic", data)
    }

    /// Tells how the program ended, and ends the stream.
    pub(super) fn end(
        &self,
        file: Option<&Value>,
        is_success: bool,
        counts: Object,
        duration: f64,
    ) -> Completion<()> {
        if !is_success {
            fail_process()?;
        }
        let data = plain([
            ("success", is_success.into()),
            ("counts", counts.into()),
            ("duration_ms", duration.into()),
            ("file", file.cloned().unwrap_or_default()),
        ]);
        self.tell("test:summary", data)?;
        self.send(Value::Null)?;
        Ok(())
    }
}

//! The reporter that writes the XML of `JUnit`.

use std::{cell::RefCell, rc::Rc};

use trioxide_ecma::{self as js, Call, Completion, Value};

use super::{Event, Events, format::get_if_any, nesting_of, text_of};
use crate::{access::get, common::object, os};

fn escape_content(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

fn escape_attribute(text: &str) -> String {
    escape_content(&text.replace('\n', "").replace('"', "&quot;"))
}

/// What is in an element.
enum Child {
    Element(Rc<RefCell<Element>>),
    Comment { nesting: usize, text: String },
    Text(String),
}

struct Element {
    tag: &'static str,
    attributes: Vec<(&'static str, String)>,
    nesting: usize,
    children: Vec<Child>,
    parent: Option<Rc<RefCell<Self>>>,
}

impl Child {
    fn to_xml(&self) -> String {
        match self {
            Self::Element(element) => element.borrow().to_xml(),
            Self::Comment { nesting, text } => {
                let text = text.replace("--", "&#45;&#45;");
                format!("{}<!-- {text} -->\n", "\t".repeat(nesting + 1))
            }
            Self::Text(text) => format!("{}\n", escape_content(text)),
        }
    }

    /// Whether it is a test that has an element, or a suite that counts some.
    fn holds(&self, tag: &str, count: &str) -> bool {
        let Self::Element(element) = self else {
            return false;
        };
        let element = element.borrow();
        let has_element = element
            .children
            .iter()
            .any(|child| matches!(child, Self::Element(element) if element.borrow().tag == tag));
        let counts = |(name, value): &(&str, String)| *name == count && value != "0";
        has_element || element.attributes.iter().any(counts)
    }
}

impl Element {
    fn to_xml(&self) -> String {
        let indentation = "\t".repeat(self.nesting + 1);
        let attributes: Vec<_> = self
            .attributes
            .iter()
            .map(|(name, value)| format!("{name}=\"{}\"", escape_attribute(value)))
            .collect();
        let tag = self.tag;
        let start = format!("{indentation}<{tag} {}", attributes.join(" "));
        if self.children.is_empty() {
            return format!("{start}/>\n");
        }
        let inner: String = self.children.iter().map(Child::to_xml).collect();
        format!("{start}>\n{inner}{indentation}</{tag}>\n")
    }
}

/// An element about how a test ended.
fn note(nesting: usize, tag: &'static str, kind: String, message: String) -> Element {
    Element {
        tag,
        attributes: vec![("type", kind), ("message", message)],
        nesting,
        children: Vec::new(),
        parent: None,
    }
}

/// Tells how a test ended, which only its start is known of until then.
fn finish(test: &RefCell<Element>, event: &Event) -> Completion<()> {
    let data = &event.data;
    let details = get!(data, "details");
    let nesting = nesting_of(data)? + 1;
    let seconds = js::to_number(&get!(&details, "duration_ms"))? / 1000.0;
    let mut test = test.borrow_mut();
    let time = js::to_fixed(seconds, 6.0)?;
    test.attributes.push(("time", time.to_string()));
    let children = &test.children;
    let count = |matches: &dyn Fn(&&Child) -> bool| children.iter().filter(matches).count();
    let inner = count(&|child| !matches!(child, Child::Comment { .. }));
    if inner > 0 {
        let failures = count(&|child| child.holds("failure", "failures"));
        let skipped = count(&|child| child.holds("skipped", "skipped"));
        let host = os::host_name();
        test.tag = "testsuite";
        test.attributes.extend([
            ("disabled", "0".into()),
            ("errors", "0".into()),
            ("tests", inner.to_string()),
            ("failures", failures.to_string()),
            ("skipped", skipped.to_string()),
            ("hostname", host),
        ]);
        return Ok(());
    }
    test.tag = "testcase";
    let class = get!(data, "classname");
    let class = if class.is_nullish() {
        "test".into()
    } else {
        text_of(&class)?
    };
    test.attributes.push(("classname", class));
    let mut notes = Vec::new();
    for (kind, reason) in [
        ("skipped", get!(data, "skip")),
        ("todo", get!(data, "todo")),
    ] {
        if js::to_boolean(&reason) {
            notes.push(note(nesting, "skipped", kind.into(), text_of(&reason)?));
        }
    }
    if event.kind == "test:fail" {
        let error = get_if_any(&details, "error")?;
        let message = text_of(&get_if_any(&error, "message")?)?;
        let mut kind = get_if_any(&error, "failureType")?;
        if !js::to_boolean(&kind) {
            kind = get_if_any(&error, "code")?;
        }
        let kind = js::to_string(&kind)?.to_string();
        let options = object([
            ("colors", false.into()),
            ("breakLength", f64::INFINITY.into()),
        ]);
        let text = js::inspect_with_options(&error, &options.into())?;
        let mut failure = note(nesting, "failure", kind, message.clone());
        failure.children.push(Child::Text(text));
        notes.push(failure);
        test.attributes.push(("failure", message));
    }
    let notes = notes
        .into_iter()
        .map(|it| Child::Element(Rc::new(RefCell::new(it))));
    test.children.extend(notes);
    Ok(())
}

/// The tests that are reported.
#[derive(Default)]
struct Tree {
    roots: Vec<Child>,
    /// The test that started last and hasn't ended.
    current: Option<Rc<RefCell<Element>>>,
}

impl Tree {
    fn add(&mut self, child: Child) {
        match &self.current {
            Some(current) => current.borrow_mut().children.push(child),
            None => self.roots.push(child),
        }
    }

    fn start(&mut self, name: String, nesting: usize) {
        let test = Rc::new(RefCell::new(Element {
            tag: "testcase",
            attributes: vec![("name", name)],
            nesting,
            children: Vec::new(),
            parent: self.current.clone(),
        }));
        self.add(Child::Element(test.clone()));
        self.current = Some(test);
    }

    fn read(&mut self, event: &Event) -> Completion<()> {
        let data = &event.data;
        match event.kind.as_str() {
            "test:start" => {
                let name = js::to_string(&get!(data, "name"))?.to_string();
                self.start(name, nesting_of(data)?);
            }
            "test:pass" | "test:fail" => {
                if self.current.is_none() {
                    self.start("root".into(), 0);
                }
                let name = js::to_string(&get!(data, "name"))?.to_string();
                let nesting = nesting_of(data)?;
                let is_other = self.current.as_ref().is_some_and(|current| {
                    let current = current.borrow();
                    current.attributes[0].1 != name || current.nesting != nesting
                });
                if is_other {
                    self.start(name, nesting);
                }
                if let Some(test) = self.current.clone() {
                    if test.borrow().nesting == nesting {
                        self.current.clone_from(&test.borrow().parent);
                    }
                    finish(&test, event)?;
                }
            }
            "test:diagnostic" => {
                let nesting = nesting_of(data)?;
                let text = text_of(&get!(data, "message"))?;
                self.add(Child::Comment { nesting, text });
            }
            _ => {}
        }
        Ok(())
    }
}

/// `junit(source)`.
pub(super) fn report(call: &Call<'_>) -> Completion {
    let source = call.argument(0);
    js::async_generator(|own| async move {
        let start = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n";
        own.async_yield_value(start.into()).await?;
        own.async_yield_value("<testsuites>\n".into()).await?;
        let mut tree = Tree::default();
        let mut events = Events::of(&source)?;
        while let Some(event) = events.next(&own).await? {
            tree.read(&event)?;
        }
        for root in &tree.roots {
            own.async_yield_value(root.to_xml().into()).await?;
        }
        own.async_yield_value("</testsuites>\n".into()).await?;
        Ok(Value::Undefined)
    })
}

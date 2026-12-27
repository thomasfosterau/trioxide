//! Arrays that stand for lists.
//!
//! Code that doesn't know a kind of list, such as a function that takes `unknown`, gets the list's
//! *face*: an array whose elements are those of the list, so both sides see the same state. As for
//! instances in `face.rs`, there is at most one at a time.

use std::{any::Any, rc::Rc};

use super::List;
use crate::{
    Completion, Object, Value,
    face::Face,
    heap::{self, Header},
    instance::{Counted, Cyclic, Instance},
    trace::{Reference, Tracer},
};

/// A kind of list that arrays can stand for.
pub trait FacedList: List + Cyclic {
    /// Where a list keeps its face.
    fn face(&self) -> &Face;

    /// An element as any value.
    fn shown(element: &Self::Element) -> Value;

    /// A value that untyped code makes an element. One of another type is an error.
    fn fit(value: &Value) -> Completion<Self::Element>;
}

/// The list behind a face, of any kind.
trait BehindArray: Cyclic {
    fn known_face(&self) -> &Face;
    fn length(&self) -> u32;
    fn has(&self, index: u32) -> bool;
    fn get(&self, index: u32) -> Option<Value>;
    fn set(self: Rc<Self>, index: u32, value: &Value) -> Completion<()>;
    fn remove(&self, index: u32);
    fn set_length(self: Rc<Self>, length: u32);
}

impl<L: FacedList> BehindArray for L {
    fn known_face(&self) -> &Face {
        self.face()
    }

    fn length(&self) -> u32 {
        self.elements().length()
    }

    fn has(&self, index: u32) -> bool {
        self.elements().borrow().has(f64::from(index))
    }

    fn get(&self, index: u32) -> Option<Value> {
        let key = f64::from(index);
        let elements = self.elements();
        // Making a value of it runs none of the program's code.
        elements
            .borrow()
            .has(key)
            .then(|| L::shown(&elements.get(key)))
    }

    fn set(self: Rc<Self>, index: u32, value: &Value) -> Completion<()> {
        let value = L::fit(value)?;
        Instance::from_rc(self).set_at(f64::from(index), value);
        Ok(())
    }

    fn remove(&self, index: u32) {
        // Dropped once the list can be used again.
        let _old = self.elements().change().remove(index);
    }

    fn set_length(self: Rc<Self>, length: u32) {
        // It is one that an array can have.
        let _done = Instance::from_rc(self).set_length(f64::from(length));
    }
}

impl Counted for Rc<dyn BehindArray> {
    fn header(&self) -> &Header {
        (**self).header()
    }

    fn share(&self) -> Rc<dyn Cyclic> {
        self.clone()
    }

    fn is_only(&self) -> bool {
        Rc::strong_count(self) == 1
    }

    fn trace_contents(&self, tracer: &mut Tracer<'_>) {
        crate::instance::trace_contents(&**self, tracer);
    }
}

/// What an array that stands for a list keeps of it.
pub(crate) struct ListBehind(Rc<dyn BehindArray>);

impl ListBehind {
    pub(crate) fn length(&self) -> u32 {
        self.0.length()
    }

    pub(crate) fn has(&self, index: u32) -> bool {
        self.0.has(index)
    }

    /// The element with an index, unless that is a hole.
    pub(crate) fn get(&self, index: u32) -> Option<Value> {
        self.0.get(index)
    }

    pub(crate) fn set(&self, index: u32, value: &Value) -> Completion<()> {
        self.0.clone().set(index, value)
    }

    /// Makes an element a hole.
    pub(crate) fn remove(&self, index: u32) {
        self.0.remove(index);
    }

    pub(crate) fn set_length(&self, length: u32) {
        self.0.clone().set_length(length);
    }

    /// Makes the list hold its face, which now has something that the list doesn't.
    pub(crate) fn hold(&self, face: &Object) {
        if self.0.known_face().keep(face) {
            // The face is newer than the list.
            heap::add_candidate(Reference::instance(&self.0));
        }
    }

    pub(crate) fn trace(&self, tracer: &mut Tracer<'_>) {
        tracer.instance(&self.0);
    }
}

impl std::fmt::Debug for ListBehind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("List")
    }
}

impl Drop for ListBehind {
    fn drop(&mut self) {
        self.0.known_face().forget();
    }
}

/// The array that stands for a list.
#[must_use]
pub fn list_face<L: FacedList>(list: &Instance<L>) -> Object {
    let known = L::face(list);
    if let Some(face) = known.get() {
        return face;
    }
    let face = crate::array::array_before(ListBehind(list.clone().into_rc()));
    known.show(&face);
    face
}

/// The list that a value stands for, if it is one of this kind.
#[must_use]
pub fn list_behind<L: 'static>(value: &Value) -> Option<Instance<L>> {
    let array = value.as_object()?.as_array()?;
    let list: Rc<dyn Any> = array.list()?.0.clone();
    list.downcast().ok().map(Instance::from_rc)
}

#[cfg(test)]
mod tests {
    use super::{FacedList, list_behind, list_face};
    use crate::{
        Attributes, Completion, Object, OptionalNumber, PropertyDescriptor, PropertyKey, Value,
        face::Face,
        heap::{self, Header, collect},
        instance::{Cyclic, Instance, Links},
        key,
        list::{Elements, List},
        operations::get_element,
    };

    struct Numbers {
        header: Header,
        face: Face,
        elements: Elements<OptionalNumber>,
    }

    impl List for Numbers {
        type Element = OptionalNumber;

        fn holding(elements: Elements<OptionalNumber>) -> Self {
            Self {
                header: Header::new(),
                face: Face::default(),
                elements,
            }
        }

        fn elements(&self) -> &Elements<OptionalNumber> {
            &self.elements
        }
    }

    impl Cyclic for Numbers {
        fn header(&self) -> &Header {
            &self.header
        }

        fn trace(&self, links: &mut Links<'_, '_>) {
            links.face(&self.face);
        }
    }

    impl FacedList for Numbers {
        fn face(&self) -> &Face {
            &self.face
        }

        fn shown(element: &OptionalNumber) -> Value {
            element.value()
        }

        fn fit(value: &Value) -> Completion<OptionalNumber> {
            OptionalNumber::declared(value)
        }
    }

    fn numbers() -> Instance<Numbers> {
        Instance::collected(vec![1.0.into(), 2.0.into()])
    }

    fn number(array: &Object, index: f64) -> Option<f64> {
        match get_element(&array.into(), index).unwrap() {
            Value::Number(it) => Some(it.get()),
            _ => None,
        }
    }

    #[test]
    fn both_sides_see_the_same_elements() {
        let list = numbers();
        let array = list_face(&list);
        assert!(list_face(&list) == array, "one list has one face");
        list.push(3.0.into()).unwrap();
        assert_eq!(number(&array, 2.0), Some(3.0));
        crate::set(&array, &PropertyKey::Index(3), 4.0.into()).unwrap();
        crate::builtins::push(&array, &[5.0.into()]).unwrap();
        assert_eq!(list.length(), 5);
        assert_eq!(list.at(4.0).number().to_bits(), 5_f64.to_bits());
        assert!(array.delete(&PropertyKey::Index(1)).unwrap());
        assert!(!list.has(1.0));
        let keys = array.own_property_keys().unwrap();
        assert_eq!(
            keys,
            [
                PropertyKey::Index(0),
                PropertyKey::Index(2),
                PropertyKey::Index(3),
                PropertyKey::Index(4),
                key!("length")
            ]
        );
        crate::set(&array, &key!("length"), 1.0.into()).unwrap();
        assert_eq!(list.length(), 1);
        let behind = list_behind::<Numbers>(&(&array).into());
        assert!(behind.is_some_and(|it| it == list));
    }

    #[test]
    fn what_a_list_cannot_have_is_an_error() {
        let list = numbers();
        let array = list_face(&list);
        assert!(crate::set(&array, &PropertyKey::Index(0), "text".into()).is_err());
        assert!(array.prevent_extensions().is_err());
        let hidden = PropertyDescriptor::data(1.0.into(), Attributes::NONE);
        assert!(
            array
                .define_own_property(&PropertyKey::Index(0), hidden)
                .is_err()
        );
        assert_eq!(list.at(0.0).number().to_bits(), 1_f64.to_bits());
    }

    #[test]
    fn a_face_stays_only_while_it_matters() {
        heap::start();
        let list = numbers();
        let first = list_face(&list).downgrade();
        assert!(first.upgrade().is_none());
        crate::set(&list_face(&list), &key!("added"), 1.0.into()).unwrap();
        let has_added = list_face(&list).has_own(&key!("added"));
        assert!(has_added.unwrap());
        let weak = std::rc::Rc::downgrade(&list.clone().into_rc());
        drop(list);
        collect(true);
        assert!(weak.upgrade().is_none());
    }
}

//! Reading a chain of properties, such as `a.b.c` or `list[i].name`, without copying what is in
//! between: a copy of an object counts another reference to it, and then one less.

use crate::{
    Completion, Object, Operand, PrivateName, Site, Value, get_element, get_element_at, get_length,
    get_v_at, is_strictly_equal, is_text, is_type, known_number, private_get, to_boolean,
};

/// Where a chain of property reads has got to.
///
/// While that is where the value is stored, nothing may run that could change it. So the
/// compiler goes on with the chain at once, and what it evaluates in between runs no code of the
/// program. Each step that does run some, such as a getter, first takes a copy of the value, and
/// the chain goes on with copies.
#[derive(Debug)]
pub enum Path<'v> {
    /// A value where it is stored.
    At(&'v Value),
    /// A copy.
    Own(Value),
}

impl<'v> Path<'v> {
    /// A chain that starts with this value.
    #[inline]
    pub fn of(value: &'v Value) -> Self {
        Self::At(value)
    }

    /// The property that `site` names, as the next step.
    #[inline]
    pub fn at(self, site: &'static Site) -> Completion<Self> {
        if let Self::At(Value::Object(object)) = self
            && let Some(found) = object.peek_own(site)
        {
            return Ok(Self::At(found));
        }
        self.at_elsewhere(site)
    }

    /// The rest of [`at`](Self::at), apart so that the most common reads need no stack.
    #[inline(never)]
    fn at_elsewhere(self, site: &'static Site) -> Completion<Self> {
        if let Self::At(value @ Value::Object(object)) = self {
            if let Some(getter) = object.first_inherited_getter(site) {
                // The getter may change where the value is stored.
                let receiver = value.clone();
                return Object::call_getter(&getter, &receiver).map(Self::Own);
            }
            if let Some(found) = object.peek_elsewhere(site) {
                return Ok(Self::At(found));
            }
        }
        self.read(site).map(Self::Own)
    }

    /// The property that `site` names, as the end of the chain.
    #[inline]
    pub fn get(self, site: &'static Site) -> Completion {
        if let Self::At(Value::Object(object)) = self {
            if let Some(found) = object.peek_at(site) {
                return Ok(found.clone());
            }
            if site.is_length
                && let Some(array) = object.as_array()
            {
                return Ok(array.length().into());
            }
        }
        self.read(site)
    }

    /// The property that `site` names, which the compiler proved to be a Number.
    #[inline]
    pub fn number(self, site: &'static Site) -> Completion<f64> {
        if let Self::At(Value::Object(object)) = self
            && let Some(Value::Number(number)) = object.peek_at(site)
        {
            return Ok(number.get());
        }
        Ok(known_number(&self.get(site)?))
    }

    /// The private element `name`, as the next step.
    #[inline]
    pub fn private(self, name: &PrivateName) -> Completion<Self> {
        if let Self::At(Value::Object(object)) = self
            && let Some(found) = object.peek_private_field(name)
        {
            return Ok(Self::At(found));
        }
        private_get(&self.value(), name).map(Self::Own)
    }

    /// The private element `name`, as the end of the chain.
    #[inline]
    pub fn get_private(self, name: &PrivateName) -> Completion {
        match self {
            // This looks for a field first, and holds on to nothing that running code can change.
            Self::At(Value::Object(object)) => match object.private_field(name) {
                Some(value) => Ok(value),
                None => private_get(&object.into(), name),
            },
            Self::At(value) => private_get(value, name),
            Self::Own(value) => private_get(&value, name),
        }
    }

    /// `[property]`, as the next step.
    #[inline]
    pub fn element(self, property: impl Operand) -> Completion<Self> {
        if let Self::At(value) = self
            && let Some(found) = crate::operations::peek_element(value, property)
        {
            return Ok(Self::At(found));
        }
        self.read_element(property).map(Self::Own)
    }

    /// `[property]`, as the end of the chain.
    #[inline]
    pub fn get_element(self, property: impl Operand) -> Completion {
        if let Self::At(value) = self
            && let Some(found) = crate::operations::peek_element(value, property)
        {
            return Ok(found.clone());
        }
        self.read_element(property)
    }

    /// [`element`](Self::element) for an index that is an integer.
    #[inline]
    pub fn element_at(self, index: i64) -> Completion<Self> {
        if let Self::At(value) = self
            && let Some(found) = crate::operations::peek_element_at(value, index)
        {
            return Ok(Self::At(found));
        }
        self.read_element_at(index).map(Self::Own)
    }

    /// [`get_element`](Self::get_element) for an index that is an integer.
    #[inline]
    pub fn get_element_at(self, index: i64) -> Completion {
        if let Self::At(value) = self
            && let Some(found) = crate::operations::peek_element_at(value, index)
        {
            return Ok(found.clone());
        }
        self.read_element_at(index)
    }

    /// `.length`, as the end of the chain.
    #[inline]
    pub fn length(self) -> Completion {
        match self {
            Self::At(value) => get_length(value),
            Self::Own(value) => get_length(&value),
        }
    }

    #[inline(never)]
    fn read_element_at(self, index: i64) -> Completion {
        get_element_at(self.look(), index)
    }

    #[inline(never)]
    fn read(self, site: &'static Site) -> Completion {
        get_v_at(&self.value(), site)
    }

    #[inline(never)]
    fn read_element(self, property: impl Operand) -> Completion {
        get_element(&self.value(), property)
    }

    /// A copy of the value.
    #[inline]
    pub fn value(self) -> Value {
        match self {
            Self::At(value) => value.clone(),
            Self::Own(value) => value,
        }
    }

    #[inline]
    fn look(&self) -> &Value {
        match self {
            Self::At(value) => value,
            Self::Own(value) => value,
        }
    }

    /// Whether it is `undefined` or `null`, which ends an optional chain.
    #[inline]
    pub fn is_nullish(&self) -> bool {
        self.look().is_nullish()
    }

    /// `=== undefined`.
    #[inline]
    pub fn is_undefined(self) -> bool {
        self.look().is_undefined()
    }

    /// `=== null`.
    #[inline]
    pub fn is_null(self) -> bool {
        self.look().is_null()
    }

    /// `ToBoolean`.
    #[inline]
    pub fn is_true(self) -> bool {
        to_boolean(self.look())
    }

    /// Whether `typeof` gives `name`.
    #[inline]
    pub fn is_type(self, name: &'static str) -> bool {
        is_type(self.look(), name)
    }

    /// `===` with a String literal.
    #[inline]
    pub fn is_text(self, text: &'static str) -> bool {
        is_text(self.look(), text)
    }

    /// `===`.
    #[inline]
    pub fn is_strictly_equal(self, other: impl Operand) -> bool {
        is_strictly_equal(self.look(), other)
    }
}

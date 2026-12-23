//! What JS values are known to be, and their Rust types.

use std::fmt::Write as _;

use rustc_hash::FxHashSet;

/// Which value a missing one is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nullish {
    Null,
    Undefined,
}

impl Nullish {
    pub fn text(self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Undefined => "undefined",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    /// `f64`.
    Number,
    /// `String`.
    String,
    /// `bool`.
    Boolean,
    /// `ui::List`.
    Array(Box<Type>),
    /// `ui::Object`; an index into [`Objects`].
    Object(usize),
    /// `Option`.
    Maybe(Box<Type>, Nullish),
    /// `null` or `undefined` itself, before it is known what else it could be.
    Missing(Nullish),
    /// `ui::Function`.
    Function(Vec<Type>, Box<Type>),
    /// `ui::Event`.
    Event,
    /// The `children` of a component.
    Children,
    /// `()`: a call whose result can't be used.
    Void,
}

/// The object types of the app. TypeScript compares them by structure, so here a structure is
/// one type.
#[derive(Debug, Default)]
pub struct Objects {
    pub all: Vec<ObjectType>,
    /// The Rust names of items so far.
    names: FxHashSet<String>,
}

#[derive(Debug)]
pub struct ObjectType {
    pub name: String,
    /// In the order they were first declared.
    pub fields: Vec<(String, Type)>,
}

impl Objects {
    /// A name for an item, like `name`, that no other has.
    pub fn unique(&mut self, name: &str) -> String {
        // Names the generated code relies on.
        const TAKEN: &[&str] = &[
            "App", "Box", "Err", "None", "Ok", "Option", "PageData", "Rc", "Result", "Self",
            "Some", "String", "Vec", "load", "mount", "start",
        ];
        let mut unique = name.to_string();
        let mut count = 1;
        while TAKEN.contains(&unique.as_str()) || self.names.contains(&unique) {
            count += 1;
            unique = format!("{name}{count}");
        }
        self.names.insert(unique.clone());
        unique
    }

    /// The type with these fields, called `name` if it is new.
    pub fn intern(&mut self, name: &str, fields: Vec<(String, Type)>) -> Type {
        let known = self.all.iter().position(|object| {
            object.fields.len() == fields.len()
                && fields.iter().all(|field| object.fields.contains(field))
        });
        if let Some(index) = known {
            return Type::Object(index);
        }
        let name = self.unique(name);
        self.all.push(ObjectType { name, fields });
        Type::Object(self.all.len() - 1)
    }

    pub fn field(&self, object: usize, name: &str) -> Option<&Type> {
        let fields = &self.all[object].fields;
        fields.iter().find(|field| field.0 == name).map(|f| &f.1)
    }

    pub fn rust(&self, ty: &Type) -> String {
        match ty {
            Type::Number => "f64".into(),
            Type::String => "String".into(),
            Type::Boolean => "bool".into(),
            Type::Array(item) => format!("ui::List<{}>", self.rust(item)),
            Type::Object(index) => format!("ui::Object<{}>", self.all[*index].name),
            Type::Maybe(ty, _) => format!("Option<{}>", self.rust(ty)),
            Type::Function(..) => format!("ui::Function<{}>", self.signature(ty)),
            Type::Event => "ui::Event".into(),
            Type::Children => "ui::Children".into(),
            Type::Missing(_) | Type::Void => "()".into(),
        }
    }

    /// A function type's `dyn Fn(…)`.
    pub fn signature(&self, ty: &Type) -> String {
        let Type::Function(params, ret) = ty else {
            unreachable!("only for functions")
        };
        let mut out = "dyn Fn(".to_string();
        for param in params {
            let _ = write!(out, "{}, ", self.rust(param));
        }
        out.push(')');
        if **ret != Type::Void {
            let _ = write!(out, " -> {}", self.rust(ret));
        }
        out
    }
}

impl Type {
    /// For messages.
    pub fn js(&self) -> String {
        match self {
            Self::Number => "a number".into(),
            Self::String => "a string".into(),
            Self::Boolean => "a boolean".into(),
            Self::Array(_) => "an array".into(),
            Self::Object(_) => "an object".into(),
            Self::Maybe(ty, nullish) => format!("{} or {}", ty.js(), nullish.text()),
            Self::Missing(nullish) => nullish.text().into(),
            Self::Function(..) => "a function".into(),
            Self::Event => "an event".into(),
            Self::Children => "a snippet".into(),
            Self::Void => "undefined".into(),
        }
    }

    pub fn maybe(self, nullish: Nullish) -> Self {
        Self::Maybe(Box::new(self), nullish)
    }

    pub fn is_copy(&self) -> bool {
        matches!(
            self,
            Self::Number | Self::Boolean | Self::Void | Self::Event | Self::Missing(_)
        )
    }
}

/// A Rust expression and what it evaluates to.
#[derive(Debug, Clone)]
pub struct Value {
    code: String,
    pub ty: Type,
    /// It needs no parentheses as an operand.
    atom: bool,
    /// It names a variable, so using it up needs a clone.
    place: bool,
    /// It is a `&'static str`, not a `String`.
    literal: bool,
}

impl Value {
    /// A literal, path, call or block in parentheses.
    pub fn atom(code: impl Into<String>, ty: Type) -> Self {
        Self {
            code: code.into(),
            ty,
            atom: true,
            place: false,
            literal: false,
        }
    }

    /// Anything else.
    pub fn compound(code: impl Into<String>, ty: Type) -> Self {
        Self {
            atom: false,
            ..Self::atom(code, ty)
        }
    }

    pub fn place(name: &str, ty: Type) -> Self {
        Self {
            place: true,
            ..Self::atom(name, ty)
        }
    }

    pub fn string_literal(text: &str) -> Self {
        Self {
            literal: true,
            ..Self::atom(trioxide_native::quote(text), Type::String)
        }
    }

    pub fn number(value: f64) -> Self {
        if value.is_infinite() {
            Self::atom("f64::INFINITY", Type::Number)
        } else {
            Self::atom(format!("{value:?}"), Type::Number)
        }
    }

    pub fn operand(&self) -> String {
        if self.atom {
            self.code.clone()
        } else {
            format!("({})", self.code)
        }
    }

    /// The expression as an owned value.
    pub fn owned(&self) -> String {
        if self.literal {
            format!("{}.to_string()", self.code)
        } else if self.place && !self.ty.is_copy() {
            format!("{}.clone()", self.code)
        } else {
            self.code.clone()
        }
    }

    /// The expression as a `&str` (strings) or a reference.
    pub fn borrowed(&self) -> String {
        if self.literal {
            self.code.clone()
        } else {
            format!("&{}", self.operand())
        }
    }

    /// `ToString`, as something `Display`, with `missing` for `null` and `undefined` if it
    /// isn't their name. `None` for objects.
    pub fn display(&self, missing: Option<&str>) -> Option<String> {
        Some(match &self.ty {
            Type::String | Type::Boolean => self.code.clone(),
            Type::Number => format!("ui::number_to_string({})", self.code),
            Type::Maybe(ty, nullish) => {
                let inner = Self::atom("it", (**ty).clone()).display(missing)?;
                format!(
                    "match {} {{ Some(it) => ({inner}).to_string(), None => {}.to_string() }}",
                    self.owned(),
                    trioxide_native::quote(missing.unwrap_or(nullish.text()))
                )
            }
            Type::Missing(nullish) => trioxide_native::quote(missing.unwrap_or(nullish.text())),
            _ => return None,
        })
    }
}

/// Builds a `format!` call.
#[derive(Debug, Default)]
pub struct Format {
    template: String,
    args: Vec<String>,
}

impl Format {
    pub fn text(&mut self, text: &str) {
        self.template.push_str(&trioxide_native::escape(text, true));
    }

    pub fn arg(&mut self, display: String) {
        self.template.push_str("{}");
        self.args.push(display);
    }

    /// The `String` it makes.
    pub fn finish(self) -> String {
        format!("format!(\"{}\", {})", self.template, self.args.join(", "))
    }
}

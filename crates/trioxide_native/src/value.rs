//! Typed Rust expressions.

/// How tightly an expression binds, loosest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Precedence {
    /// `if … else …` and `match`.
    Block,
    Or,
    And,
    Compare,
    Add,
    Multiply,
    Unary,
    /// Literals, paths, calls.
    Atom,
}

/// Which value a missing string is.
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

/// What a JS value is known to be, and so its Rust type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    /// `f64`.
    Number,
    /// `String`.
    String,
    /// `bool`.
    Boolean,
    /// `Option<String>`.
    MaybeString(Nullish),
    /// `node::IncomingMessage`.
    Request,
    /// `node::ServerResponse`.
    Response,
    /// `node::Url`.
    Url,
    /// `node::Chunk`.
    Chunk,
    /// `()`: a call whose result can't be used.
    Void,
}

impl Type {
    pub fn rust(self) -> &'static str {
        match self {
            Self::Number => "f64",
            Self::String => "String",
            Self::Boolean => "bool",
            Self::MaybeString(_) => "Option<String>",
            Self::Request => "node::IncomingMessage",
            Self::Response => "node::ServerResponse",
            Self::Url => "node::Url",
            Self::Chunk => "node::Chunk",
            Self::Void => "()",
        }
    }

    /// For messages.
    pub fn js(self) -> &'static str {
        match self {
            Self::Number => "a number",
            Self::String => "a string",
            Self::Boolean => "a boolean",
            Self::MaybeString(Nullish::Null) => "a string or null",
            Self::MaybeString(Nullish::Undefined) => "a string or undefined",
            Self::Request => "an IncomingMessage",
            Self::Response => "a ServerResponse",
            Self::Url => "a URL",
            Self::Chunk => "a Buffer",
            Self::Void => "undefined",
        }
    }

    fn is_copy(self) -> bool {
        matches!(self, Self::Number | Self::Boolean | Self::Void)
    }
}

/// A Rust expression and what it evaluates to.
#[derive(Debug, Clone)]
pub struct Value {
    code: String,
    pub ty: Type,
    precedence: Precedence,
    /// It names a variable, so using it up needs a clone.
    place: bool,
    /// It is a `&'static str` literal, not a `String`.
    literal: bool,
}

impl Value {
    pub fn new(code: impl Into<String>, ty: Type) -> Self {
        Self::with(code, ty, Precedence::Atom)
    }

    pub fn with(code: impl Into<String>, ty: Type, precedence: Precedence) -> Self {
        Self {
            code: code.into(),
            ty,
            precedence,
            place: false,
            literal: false,
        }
    }

    pub fn place(name: &str, ty: Type) -> Self {
        Self {
            place: true,
            ..Self::new(name, ty)
        }
    }

    pub fn string_literal(text: &str) -> Self {
        Self {
            literal: true,
            ..Self::new(quote(text), Type::String)
        }
    }

    /// The expression as an operand of something that binds as tightly as `min`.
    pub fn operand(&self, min: Precedence) -> String {
        if self.precedence < min {
            format!("({})", self.code)
        } else {
            self.code.clone()
        }
    }

    /// The expression as a method call's receiver.
    pub fn receiver(&self) -> String {
        self.operand(Precedence::Atom)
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
            format!("&{}", self.operand(Precedence::Unary))
        }
    }

    /// `ToString`, as something `Display`. `None` for objects.
    pub fn display(&self) -> Option<String> {
        Some(match self.ty {
            Type::String | Type::Boolean => self.code.clone(),
            Type::Number => format!("node::number_to_string({})", self.code),
            Type::MaybeString(nullish) => {
                let value = Self::new(self.owned(), self.ty);
                format!(
                    "{}.unwrap_or_else(|| {}.to_string())",
                    value.receiver(),
                    quote(nullish.text())
                )
            }
            Type::Chunk => format!("{}.text()", self.receiver()),
            _ => return None,
        })
    }
}

/// A Rust string literal.
pub fn quote(text: &str) -> String {
    format!("\"{}\"", escape(text, false))
}

/// `text` inside a Rust string literal; for `format!`, with braces doubled.
pub fn escape(text: &str, format: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '{' if format => out.push_str("{{"),
            '}' if format => out.push_str("}}"),
            // Needs no escape in a string.
            '\'' => out.push(c),
            c => out.extend(c.escape_debug()),
        }
    }
    out
}

/// Builds a `format!` call.
#[derive(Debug, Default)]
pub struct Format {
    template: String,
    args: Vec<String>,
}

impl Format {
    pub fn text(&mut self, text: &str) {
        self.template.push_str(&escape(text, true));
    }

    pub fn arg(&mut self, display: String) {
        self.template.push_str("{}");
        self.args.push(display);
    }

    /// The `String` it makes.
    pub fn finish(self) -> Value {
        let mut code = format!("format!(\"{}\"", self.template);
        for arg in &self.args {
            code.push_str(", ");
            code.push_str(arg);
        }
        code.push(')');
        Value::new(code, Type::String)
    }
}

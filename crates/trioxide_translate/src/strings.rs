//! The methods of Strings that Rust code calls directly.

use crate::analysis::Type;

/// A method of `String.prototype` that can't be another one, whose arguments, if they have the
/// types here, can be passed as they are.
#[derive(Debug, Clone, Copy)]
pub struct StringMethod {
    /// The method of `js::JsString`.
    pub rust: &'static str,
    /// The arguments it needs.
    pub required: &'static [Type],
    /// Those that can be left out.
    pub optional: &'static [Type],
    /// What it returns, or `None` if that depends on the arguments.
    returns: Option<Type>,
    /// Whether it can throw even with such arguments.
    pub throws: bool,
}

const NUMBER: &[Type] = &[Type::Number];
const STRING: &[Type] = &[Type::String];

impl StringMethod {
    /// The method called `name`.
    pub fn named(name: &str) -> Option<Self> {
        let method = |rust, required, optional, returns| Self {
            rust,
            required,
            optional,
            returns: Some(returns),
            throws: false,
        };
        let throwing = |rust, required, optional| Self {
            throws: true,
            ..method(rust, required, optional, Type::String)
        };
        let replacing = |rust| Self {
            returns: None,
            ..throwing(rust, &[Type::String, Type::String], &[])
        };
        Some(match name {
            "charAt" => method("char_at", NUMBER, &[], Type::String),
            "charCodeAt" => method("char_code_at", NUMBER, &[], Type::Number),
            "codePointAt" => method("point_at", NUMBER, &[], Type::OptionalNumber),
            "endsWith" => method("ends_with", STRING, NUMBER, Type::Boolean),
            "includes" => method("includes", STRING, NUMBER, Type::Boolean),
            "indexOf" => method("first_index", STRING, NUMBER, Type::Number),
            "isWellFormed" => method("is_well_formed", &[], &[], Type::Boolean),
            "lastIndexOf" => method("last_index", STRING, NUMBER, Type::Number),
            "localeCompare" => Self {
                throws: true,
                ..method("locale_compare", STRING, &[], Type::Number)
            },
            "padEnd" => throwing("pad_end", NUMBER, STRING),
            "padStart" => throwing("pad_start", NUMBER, STRING),
            "repeat" => throwing("repeat", NUMBER, &[]),
            "replace" => replacing("replace"),
            "replaceAll" => replacing("replace_all"),
            "slice" => method("slice", &[], &[Type::Number, Type::Number], Type::String),
            "startsWith" => method("starts_with", STRING, NUMBER, Type::Boolean),
            "substring" => method("between", &[], &[Type::Number, Type::Number], Type::String),
            "toLowerCase" => method("to_lower_case", &[], &[], Type::String),
            "toString" | "valueOf" => method("clone", &[], &[], Type::String),
            "toUpperCase" => method("to_upper_case", &[], &[], Type::String),
            "trim" => method("trim", &[], &[], Type::String),
            "trimEnd" => method("trim_end", &[], &[], Type::String),
            "trimStart" => method("trim_start", &[], &[], Type::String),
            _ => return None,
        })
    }

    /// The type of the result for arguments of these types.
    pub fn returns(self, arguments: &[Type]) -> Type {
        if let Some(ty) = self.returns {
            return ty;
        }
        if arguments.len() < self.required.len() {
            return Type::Any;
        }
        let pairs = arguments.iter().zip(self.required);
        pairs.fold(Type::String, |result, (ty, required)| match ty {
            _ if result == Type::Any || ty == required => result,
            Type::Unknown => Type::Unknown,
            _ => Type::Any,
        })
    }

    /// Whether arguments of these types can be passed as they are.
    pub fn accepts(self, arguments: &[Type]) -> bool {
        let all = self.required.iter().chain(self.optional);
        arguments.len() >= self.required.len()
            && arguments.len() <= self.required.len() + self.optional.len()
            && arguments.iter().zip(all).all(|(ty, needed)| ty == needed)
    }
}

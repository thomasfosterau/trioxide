//! Reads from a `DataView`, which give Numbers of a known size.

use oxc_ast::ast::{Argument, CallExpression, Expression};
use oxc_semantic::Scoping;
use trioxide_types::BuiltInClass;

use super::{Analysis, Type};
use crate::integers::Range;

/// A method of a `DataView` that reads a Number.
#[derive(Debug, Clone, Copy)]
pub struct ViewRead {
    /// The runtime's method.
    pub method: &'static str,
    /// The Rust type that it returns.
    pub returns: &'static str,
    /// What it can return, unless that is any Number.
    pub range: Option<Range>,
}

impl Analysis {
    /// Whether the module has a variable or a field for a typed array of Numbers or a `DataView`.
    pub(super) fn has_buffers(&self) -> bool {
        let is_buffer = |it| {
            matches!(
                it,
                Some(Type::Numbers(_) | Type::BuiltIn(BuiltInClass::DataView))
            )
        };
        let mut fields = self.structs.all.iter().flat_map(|it| &it.fields);
        self.variables.values().any(|it| is_buffer(it.kept)) || fields.any(|it| is_buffer(it.kept))
    }

    /// The runtime's method for a call such as `view.getInt32(…)`, if `view` is a `DataView`.
    pub fn view_read(&self, scoping: &Scoping, it: &CallExpression<'_>) -> Option<ViewRead> {
        let (read, view) = self.view_method(scoping, it)?;
        (view != Type::Unknown).then_some(read)
    }

    /// The same, and the type of `view`. While types are inferred, that is also a value that nothing
    /// is known about yet.
    pub(super) fn view_method(
        &self,
        scoping: &Scoping,
        it: &CallExpression<'_>,
    ) -> Option<(ViewRead, Type)> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let is_plain = matches!(it.arguments.len(), 1 | 2)
            && !it.arguments.iter().any(Argument::is_spread)
            && !it.optional
            && !member.optional;
        if !is_plain {
            return None;
        }
        let (method, returns, range) = match member.property.name.as_str() {
            "getInt8" => ("read_int8", "i32", Some((-128, 127))),
            "getUint8" => ("read_uint8", "u32", Some((0, 255))),
            "getInt16" => ("read_int16", "i32", Some((-32_768, 32_767))),
            "getUint16" => ("read_uint16", "u32", Some((0, 65_535))),
            "getInt32" => (
                "read_int32",
                "i32",
                Some((i32::MIN.into(), i32::MAX.into())),
            ),
            "getUint32" => ("read_uint32", "u32", Some((0, u32::MAX.into()))),
            "getFloat32" => ("read_float32", "f64", None),
            "getFloat64" => ("read_float64", "f64", None),
            _ => return None,
        };
        let view = self.type_of(scoping, &member.object);
        if !matches!(view, Type::BuiltIn(BuiltInClass::DataView) | Type::Unknown) {
            return None;
        }
        let read = ViewRead {
            method,
            returns,
            range: range.map(|(min, max)| Range { min, max }),
        };
        Some((read, view))
    }
}

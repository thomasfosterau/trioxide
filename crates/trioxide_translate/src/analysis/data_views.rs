//! Reads from a `DataView`, which give Numbers of a known size.

use oxc_ast::{
    AstKind,
    ast::{Argument, CallExpression, Expression},
};
use oxc_semantic::Scoping;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashSet;

use super::{Analysis, Assigned, Collector, Type};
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

/// Finds the variables that only ever hold a new `DataView`.
pub(super) fn find(collector: &Collector<'_, '_>) -> FxHashSet<SymbolId> {
    let is_view = |assigned: &[Assigned]| {
        let [Assigned::Declarator(node)] = assigned else {
            return false;
        };
        let AstKind::VariableDeclarator(it) = collector.nodes.kind(*node) else {
            return false;
        };
        let Some(Expression::NewExpression(new)) = &it.init else {
            return false;
        };
        matches!(&new.callee, Expression::Identifier(id)
            if id.name == "DataView" && collector.symbol(id).is_none())
    };
    let assigned = collector.assigned.iter();
    assigned
        .filter(|(_, assigned)| is_view(assigned))
        .map(|(symbol, _)| *symbol)
        .collect()
}

impl Analysis {
    /// Whether the module has a variable for a typed array of Numbers or a `DataView`.
    pub(super) fn has_buffers(&self) -> bool {
        !self.views.is_empty()
            || self
                .variables
                .values()
                .any(|it| matches!(it.kept, Some(Type::Numbers(_))))
    }

    /// The runtime's method for a call such as `view.getInt32(…)`, if `view` is a `DataView`.
    pub fn view_read(&self, scoping: &Scoping, it: &CallExpression<'_>) -> Option<ViewRead> {
        let Expression::StaticMemberExpression(member) = &it.callee else {
            return None;
        };
        let Expression::Identifier(id) = &member.object else {
            return None;
        };
        let symbol = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
        let is_plain = matches!(it.arguments.len(), 1 | 2)
            && !it.arguments.iter().any(Argument::is_spread)
            && !it.optional
            && !member.optional;
        if !is_plain || !self.views.contains(&symbol) {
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
        Some(ViewRead {
            method,
            returns,
            range: range.map(|(min, max)| Range { min, max }),
        })
    }
}

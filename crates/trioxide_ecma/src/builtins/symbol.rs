//! `Symbol` (ECMA-262 §20.4).

use std::cell::RefCell;

use crate::{
    Attributes, Completion, JsString, Symbol, Value, builtins::Slots, error, key,
    realm::Intrinsics, to_string,
};

// GlobalSymbolRegistry.
thread_local!(static REGISTRY: RefCell<Vec<(JsString, Symbol)>> = RefCell::default());

/// `KeyForSymbol`.
pub(super) fn key_for(symbol: &Symbol) -> Option<JsString> {
    REGISTRY.with_borrow(|registry| {
        registry
            .iter()
            .find(|(_, own)| own == symbol)
            .map(|(key, _)| key.clone())
    })
}

/// `Symbol.for(key)`.
pub(crate) fn symbol_for(key: &JsString) -> Symbol {
    REGISTRY.with_borrow_mut(|registry| {
        if let Some((_, symbol)) = registry.iter().find(|(own, _)| own == key) {
            return symbol.clone();
        }
        let symbol = Symbol::new(Some(key.clone()));
        registry.push((key.clone(), symbol.clone()));
        symbol
    })
}

pub(super) fn set_up(realm: &Intrinsics) {
    let prototype = &realm.symbol_prototype;
    let constructor = realm.constructor("Symbol", 0, prototype, |call| {
        if call.new_target.is_some() {
            return Err(error::type_error("Symbol is not a constructor"));
        }
        let description = match call.argument(0) {
            Value::Undefined => None,
            description => Some(to_string(&description)?),
        };
        Ok(Symbol::new(description).into())
    });
    for (name, symbol) in Symbol::well_known() {
        constructor.define(name, symbol.into(), Attributes::NONE);
    }
    constructor.methods(&[
        ("for", 1, |call| {
            Ok(symbol_for(&to_string(&call.argument(0))?).into())
        }),
        ("keyFor", 1, |call| match call.argument(0) {
            Value::Symbol(symbol) => Ok(key_for(&symbol).into()),
            value => Err(error::type_error(&format!(
                "{} is not a symbol",
                error::describe(&value)
            ))),
        }),
    ]);
    prototype.methods(&[
        ("toString", 0, |call| {
            Ok(this_symbol(call.this)?.descriptive_string().into())
        }),
        ("valueOf", 0, |call| Ok(this_symbol(call.this)?.into())),
    ]);
    prototype.getter(key!("description"), |call| {
        Ok(this_symbol(call.this)?.description().cloned().into())
    });
    let to_primitive = crate::function::builtin(Symbol::to_primitive(), 1, |call| {
        Ok(this_symbol(call.this)?.into())
    });
    prototype.define(
        Symbol::to_primitive(),
        to_primitive.into(),
        Attributes::CONFIGURABLE,
    );
    prototype.to_string_tag("Symbol");
}

fn this_symbol(this: &Value) -> Completion<Symbol> {
    match this {
        Value::Symbol(symbol) => Ok(symbol.clone()),
        Value::Object(object) if let Slots::Symbol(symbol) = object.slots() => Ok(symbol.clone()),
        _ => Err(super::incompatible_receiver(
            "Symbol.prototype.valueOf",
            this,
        )),
    }
}

//! The global variables and functions of scripts.

use super::{Ex, Lowerer, quote};
use crate::scripts::ScriptCall;

impl<'a> Lowerer<'_, 'a> {
    pub(super) fn script_call(&mut self, it: &ScriptCall<'_, 'a>) -> Ex {
        let key = |name: &str| format!("js::key!({})", quote(name));
        let list = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|name| key(name)).collect();
            format!("&[{}]", names.join(", "))
        };
        Ex::value(match it {
            ScriptCall::Instantiate {
                lexical,
                variables,
                functions,
            } => {
                let functions = functions.iter().map(|(name, function)| {
                    let key = key(name);
                    let function = self.named(function, &key).owned();
                    format!("({key}, {function})")
                });
                let functions = functions.collect::<Vec<_>>().join(", ");
                let (lexical, variables) = (list(lexical), list(variables));
                format!("js::instantiate_script({lexical}, {variables}, [{functions}])?")
            }
            ScriptCall::Share(variables) => {
                format!("js::share_script_scope(&{})", self.list(variables))
            }
            ScriptCall::Publish(name, function) => {
                let function = self.expression(function).owned();
                format!("js::sloppy::put_global(&{}, {function})?", key(name))
            }
        })
    }
}

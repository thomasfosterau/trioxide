//! What there is around the language where a program runs: globals and modules.
//!
//! The runtime can provide everything in [`HOST_GLOBALS`] and [`library`](crate::library). An
//! environment is a choice from those, so that a program for one that has less behaves as it
//! will there: a global that is left out doesn't exist, and a module that is can't be imported.

use std::collections::BTreeMap;

use oxc_semantic::NodeId;
use oxc_span::GetSpan as _;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use trioxide_common::Diagnostic;

use crate::{CODE, library, module::Parsed};

/// The globals and modules that a program can use besides the language's own: a preset, or one
/// with changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    untagged,
    expecting = "expected \"node\", \"web\", \"workers\", \"ecmascript\", or an object with \"extends\", \
                 \"globals\" and \"modules\""
)]
pub enum Environment {
    /// Exactly what a preset has.
    Preset(EnvironmentPreset),
    /// A preset with changes.
    Custom(CustomEnvironment),
}

impl Environment {
    /// Whether it has modules of Node's, apart from changes.
    #[must_use]
    pub fn has_node_modules(&self) -> bool {
        let preset = match self {
            Self::Preset(preset) => preset,
            Self::Custom(own) => &own.extends,
        };
        matches!(preset, EnvironmentPreset::Node | EnvironmentPreset::Workers)
    }
}

/// An environment by name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EnvironmentPreset {
    /// Everything there is: Node's globals and modules.
    #[default]
    Node,
    /// The globals that web-interoperable runtimes share (ECMA-429, the Minimum Common Web
    /// API), such as `fetch`, `URL`, `console` and timers. No modules.
    Web,
    /// What Cloudflare Workers have of what trioxide has: the web's globals, `Buffer`, `process` and
    /// those of Node's modules that need no sockets, files, processes or threads.
    Workers,
    /// Only the language: ECMA-262 and `Intl`. Not even `console`.
    Ecmascript,
}

/// A preset with changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomEnvironment {
    /// The preset to start from.
    pub extends: EnvironmentPreset,
    /// Globals to add or take away by name, e.g. `{ "process": false }`. The language's own are
    /// always there.
    pub globals: BTreeMap<String, bool>,
    /// Node's modules to add or take away by name, e.g. `{ "node:buffer": true }`.
    pub modules: BTreeMap<String, bool>,
}

impl Default for Environment {
    fn default() -> Self {
        Self::Preset(EnvironmentPreset::default())
    }
}

/// The globals of the language, and `WebAssembly`.
const LANGUAGE_GLOBALS: &[&str] = &[
    "AggregateError",
    "Array",
    "ArrayBuffer",
    "AsyncDisposableStack",
    "Atomics",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Boolean",
    "DataView",
    "Date",
    "DisposableStack",
    "Error",
    "EvalError",
    "FinalizationRegistry",
    "Float16Array",
    "Float32Array",
    "Float64Array",
    "Function",
    "Infinity",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Intl",
    "Iterator",
    "JSON",
    "Map",
    "Math",
    "NaN",
    "Number",
    "Object",
    "Promise",
    "Proxy",
    "RangeError",
    "ReferenceError",
    "Reflect",
    "RegExp",
    "Set",
    "ShadowRealm",
    "SharedArrayBuffer",
    "String",
    "SuppressedError",
    "Symbol",
    "SyntaxError",
    "Temporal",
    "TypeError",
    "URIError",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "WeakMap",
    "WeakRef",
    "WeakSet",
    "WebAssembly",
    "decodeURI",
    "decodeURIComponent",
    "encodeURI",
    "encodeURIComponent",
    "escape",
    "eval",
    "globalThis",
    "isFinite",
    "isNaN",
    "parseFloat",
    "parseInt",
    "undefined",
    "unescape",
];

/// Whether there is a global with this name before a program defines any.
pub fn is_given_global(name: &str) -> bool {
    LANGUAGE_GLOBALS.contains(&name) || HOST_GLOBALS.iter().any(|(it, _)| *it == name)
}

/// Every global that isn't the language's, and whether it is in ECMA-429.
const HOST_GLOBALS: &[(&str, bool)] = &[
    ("AbortController", true),
    ("AbortSignal", true),
    ("Blob", true),
    ("BroadcastChannel", false),
    ("Buffer", false),
    ("ByteLengthQueuingStrategy", true),
    ("CompressionStream", true),
    ("CountQueuingStrategy", true),
    ("Crypto", true),
    ("CryptoKey", true),
    ("CustomEvent", true),
    ("DOMException", true),
    ("DecompressionStream", true),
    ("Event", true),
    ("EventTarget", true),
    ("File", true),
    ("FormData", true),
    ("Headers", true),
    ("MessageChannel", true),
    ("MessageEvent", true),
    ("MessagePort", true),
    ("Navigator", false),
    ("Performance", true),
    ("PerformanceEntry", false),
    ("PerformanceMark", false),
    ("PerformanceMeasure", false),
    ("PerformanceObserver", false),
    ("PerformanceObserverEntryList", false),
    ("PerformanceResourceTiming", false),
    ("ReadableByteStreamController", true),
    ("ReadableStream", true),
    ("ReadableStreamBYOBReader", true),
    ("ReadableStreamBYOBRequest", true),
    ("ReadableStreamDefaultController", true),
    ("ReadableStreamDefaultReader", true),
    ("Request", true),
    ("Response", true),
    ("SubtleCrypto", true),
    ("TextDecoder", true),
    ("TextDecoderStream", true),
    ("TextEncoder", true),
    ("TextEncoderStream", true),
    ("TransformStream", true),
    ("TransformStreamDefaultController", true),
    ("URL", true),
    ("URLSearchParams", true),
    ("WebSocket", false),
    ("WritableStream", true),
    ("WritableStreamDefaultController", true),
    ("WritableStreamDefaultWriter", true),
    ("atob", true),
    ("btoa", true),
    ("clearImmediate", false),
    ("clearInterval", true),
    ("clearTimeout", true),
    ("console", true),
    ("crypto", true),
    ("fetch", true),
    ("global", false),
    ("navigator", true),
    ("performance", true),
    ("process", false),
    ("queueMicrotask", true),
    ("setImmediate", false),
    ("setInterval", true),
    ("setTimeout", true),
    ("structuredClone", true),
];

/// The globals of Node's that Cloudflare Workers have besides the web's.
const WORKERS_GLOBALS: &[&str] = &[
    "Buffer",
    "WebSocket",
    "clearImmediate",
    "global",
    "process",
    "setImmediate",
];

/// The modules of Node's in [`EnvironmentPreset::Workers`].
const WORKERS_MODULES: &[&str] = &[
    "assert",
    "assert/strict",
    "async_hooks",
    "buffer",
    "console",
    "crypto",
    "diagnostics_channel",
    "events",
    "path",
    "path/posix",
    "path/win32",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "stream",
    "stream/consumers",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "sys",
    "timers",
    "timers/promises",
    "url",
    "util",
    "util/types",
    "zlib",
];

impl EnvironmentPreset {
    fn has_global(self, name: &str, is_web: bool) -> bool {
        match self {
            Self::Node => true,
            Self::Web => is_web,
            Self::Workers => is_web || WORKERS_GLOBALS.contains(&name),
            Self::Ecmascript => false,
        }
    }

    fn has_module(self, name: &str) -> bool {
        match self {
            Self::Node => true,
            Self::Workers => WORKERS_MODULES.contains(&name),
            Self::Web | Self::Ecmascript => false,
        }
    }
}

/// What an environment leaves out of what there could be.
#[derive(Debug, Default)]
pub struct Missing {
    /// The environment, for messages.
    name: &'static str,
    pub globals: Vec<&'static str>,
    modules: Vec<&'static str>,
}

impl Environment {
    /// What is missing in it, or which of its names don't stand for anything.
    pub(crate) fn missing(&self) -> Result<Missing, Vec<Diagnostic>> {
        let custom;
        let (name, own) = match self {
            Self::Preset(preset) => {
                custom = CustomEnvironment {
                    extends: *preset,
                    ..CustomEnvironment::default()
                };
                let name = match preset {
                    EnvironmentPreset::Node => "the \"node\" environment",
                    EnvironmentPreset::Web => "the \"web\" environment",
                    EnvironmentPreset::Workers => "the \"workers\" environment",
                    EnvironmentPreset::Ecmascript => "the \"ecmascript\" environment",
                };
                (name, &custom)
            }
            Self::Custom(own) => ("the configured environment", own),
        };
        let mut errors = Vec::new();
        let mut modules = BTreeMap::new();
        for (specifier, is_there) in &own.modules {
            match library::public_name(specifier) {
                Some(name) => {
                    modules.insert(name, *is_there);
                }
                None => errors.push(unknown(
                    "module",
                    specifier,
                    format!(
                        "the modules there are: {}",
                        library::list(&Missing::default())
                    ),
                )),
            }
        }
        for global in own.globals.keys() {
            if !HOST_GLOBALS.iter().any(|(name, _)| name == global) {
                let names: Vec<&str> = HOST_GLOBALS.iter().map(|(name, _)| *name).collect();
                errors.push(unknown(
                    "global",
                    global,
                    format!(
                        "besides the language's own, which are always there, the globals are: {}",
                        names.join(", ")
                    ),
                ));
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(Missing {
            name,
            globals: HOST_GLOBALS
                .iter()
                .filter(|(name, is_web)| {
                    !own.globals
                        .get(*name)
                        .copied()
                        .unwrap_or(own.extends.has_global(name, *is_web))
                })
                .map(|(name, _)| *name)
                .collect(),
            modules: library::public_names()
                .filter(|name| {
                    let is_there = modules.get(name).copied();
                    !is_there.unwrap_or(own.extends.has_module(name))
                })
                .collect(),
        })
    }
}

fn unknown(kind: &str, name: &str, help: String) -> Diagnostic {
    Diagnostic::error(format!(
        "\"environment\" names the {kind} \"{name}\", which trioxide doesn't have"
    ))
    .with_code(CODE)
    .with_help(help)
}

impl Missing {
    pub fn has_global(&self, name: &str) -> bool {
        self.globals.contains(&name)
    }

    /// Whether one of Node's modules is missing, by its name without `node:`.
    pub fn has_module(&self, name: &str) -> bool {
        self.modules.contains(&name)
    }

    /// The error for an import of one of the missing modules.
    pub fn import_message(&self, specifier: &str) -> String {
        let names = library::list(self);
        format!(
            "\"{specifier}\" isn't available in {}, which has {}",
            self.name,
            if names.is_empty() {
                "none of Node's modules".to_owned()
            } else {
                format!("only {names} of Node's modules")
            }
        )
    }

    /// Warns about each missing global that a module uses. One it also looks for with `typeof`
    /// is left alone, since the use is likely to depend on that.
    pub fn warnings(&self, module: &Parsed<'_>) -> Vec<Diagnostic> {
        if self.globals.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(NodeId, &str)> = Vec::new();
        for (name, references) in module.scoping.root_unresolved_references() {
            let Some(name) = self.globals.iter().find(|own| *name == ***own) else {
                continue;
            };
            let mut nodes = references
                .iter()
                .map(|id| module.scoping.get_reference(*id).node_id());
            let is_checked = nodes.clone().any(|node| {
                matches!(
                    module.nodes.parent_kind(node),
                    oxc_ast::AstKind::UnaryExpression(it) if it.operator.is_typeof()
                )
            });
            if let Some(first) = nodes.next().filter(|_| !is_checked) {
                found.push((first, name));
            }
        }
        found.sort_unstable();
        found
            .into_iter()
            .map(|(node, name)| {
                Diagnostic::warning(format!(
                    "`{name}` isn't available in {}: using it throws a ReferenceError",
                    self.name
                ))
                .with_code(CODE)
                .with_file(module.module.path)
                .with_label(module.nodes.kind(node).span(), None)
                .with_help(format!(
                    "check `typeof {name}` first, or add it to \"globals\" in \"environment\""
                ))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A global that a module defines but the table lacks couldn't be left out.
    #[test]
    fn the_table_has_the_globals_of_modules() {
        for (global, _) in library::GLOBALS {
            assert!(
                HOST_GLOBALS.iter().any(|(name, _)| name == global),
                "{global}"
            );
        }
    }

    #[test]
    fn changes_apply_to_what_they_extend() {
        let environment: Environment = serde_json::from_str(
            r#"{
                "extends": "web",
                "globals": { "process": true, "fetch": false },
                "modules": { "node:buffer": true }
            }"#,
        )
        .unwrap();
        let missing = environment.missing().unwrap();
        assert_eq!(
            missing.globals,
            [
                "BroadcastChannel",
                "Buffer",
                "Navigator",
                "PerformanceEntry",
                "PerformanceMark",
                "PerformanceMeasure",
                "PerformanceObserver",
                "PerformanceObserverEntryList",
                "PerformanceResourceTiming",
                "WebSocket",
                "clearImmediate",
                "fetch",
                "global",
                "setImmediate"
            ]
        );
        assert!(!missing.has_module("buffer"));
        assert!(missing.has_module("http"));
    }
}

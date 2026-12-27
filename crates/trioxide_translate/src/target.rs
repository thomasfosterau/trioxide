//! What runs a compiled program.
//!
//! That is another question than what the program can use there ([`Environment`]):
//! it decides how the program starts, who runs its event loop, and what provides the globals that
//! need the outside.

use crate::{Environment, EnvironmentPreset};

/// What a program is compiled for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Target {
    /// The operating system: a binary with an event loop of its own.
    #[default]
    Native,
    /// Cloudflare Workers: a library for `workers-rs`, which becomes a WebAssembly module. The
    /// JavaScript engine around it runs the event loop.
    Workers,
}

/// The globals that the engine provides in a Worker, and the modules that define them.
const WORKERS: &[(&str, &str)] = &[
    ("Crypto", "global:internal/workers/crypto"),
    ("FixedLengthStream", "global:internal/workers/globals"),
    ("HTMLRewriter", "global:internal/workers/globals"),
    ("IdentityTransformStream", "global:internal/workers/globals"),
    ("WebSocket", "global:internal/workers/globals"),
    ("WebSocketPair", "global:internal/workers/globals"),
    (
        "WebSocketRequestResponsePair",
        "global:internal/workers/globals",
    ),
    ("caches", "global:internal/workers/globals"),
    ("crypto", "global:internal/workers/crypto"),
    ("fetch", "global:internal/workers/fetch"),
    ("navigator", "global:internal/workers/globals"),
    ("scheduler", "global:internal/workers/globals"),
];

/// The library's own modules for what only a Worker can import.
const WORKERS_MODULES: &[(&str, &str)] =
    &[("cloudflare:workers", "global:internal/workers/module")];

/// The module that every program for Workers has.
const WORKERS_ENTRY: &str = "global:internal/workers/entry";

impl Target {
    /// What there is besides the language, unless the program's options say otherwise.
    pub fn environment(self) -> Environment {
        Environment::Preset(match self {
            Self::Native => EnvironmentPreset::Node,
            Self::Workers => EnvironmentPreset::Workers,
        })
    }

    /// The globals that this target has modules of its own for.
    pub(crate) fn globals(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Native => &[],
            Self::Workers => WORKERS,
        }
    }

    /// Whether a part of the library makes sense there that programs only get if they name it.
    pub(crate) fn has(self, part: &str) -> bool {
        // These are about the system's processes.
        self == Self::Native || !part.starts_with("internal/process/")
    }

    /// The module that `node:process` has for what it asks the system.
    pub(crate) fn process(self) -> &'static str {
        match self {
            Self::Native => "internal/process/system",
            Self::Workers => "internal/workers/process",
        }
    }

    /// The module of the library that takes the place of what `specifier` stands for elsewhere.
    pub(crate) fn module(self, specifier: &str) -> Option<&'static str> {
        let modules = match self {
            Self::Native => return None,
            Self::Workers => WORKERS_MODULES,
        };
        let mut modules = modules.iter();
        modules.find_map(|(name, instead)| (*name == specifier).then_some(*instead))
    }

    /// The source of a module to start instead of the program's entry, which it imports by
    /// `specifier`.
    pub fn entry(self, specifier: &str) -> Option<String> {
        match self {
            Self::Native => None,
            Self::Workers => Some(format!(
                "import * as worker from {specifier:?};\nimport {{ start }} from \"{WORKERS_ENTRY}\";\nstart(worker);\n"
            )),
        }
    }
}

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
    ("HTMLRewriter", "global:internal/workers/globals"),
    ("caches", "global:internal/workers/globals"),
    ("crypto", "global:internal/workers/crypto"),
    ("fetch", "global:internal/workers/fetch"),
    ("navigator", "global:internal/workers/globals"),
    ("scheduler", "global:internal/workers/globals"),
];

/// The modules that every program for Workers has.
const WORKERS_ENTRY: &str = "global:internal/workers/entry";

impl Target {
    /// What there is besides the language, unless the program's options say otherwise.
    pub fn environment(self) -> Environment {
        Environment::Preset(match self {
            Self::Native => EnvironmentPreset::Node,
            Self::Workers => EnvironmentPreset::Web,
        })
    }

    /// The globals that this target has modules of its own for.
    pub(crate) fn globals(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Native => &[],
            Self::Workers => WORKERS,
        }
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

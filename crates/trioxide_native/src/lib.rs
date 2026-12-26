//! Compiles a small `node:http` server to a native binary on Tokio (experimental).
//!
//! The program is split in two:
//!
//! - Numeric functions the server calls go through the Rust backend that compiles WASM islands
//!   ([`trioxide_rust`]), with the same facts and JS-exact semantics. Each module's functions
//!   become one library crate.
//! - The rest of the entry module (the server, its handlers, helpers and module state) is
//!   lowered here to a `main.rs` that calls `trioxide_node`, the runtime.
//!
//! As in `trioxide_rust`, lowering is the subset checker: values are typed by what the code
//! does, an argument that doesn't match its parameter's annotation is an error, and a construct that can't be translated with
//! the behaviour it has in Node is an error with its position. Nothing falls back to JS,
//! because there is no JS engine in the binary.

mod build;
mod lower;
pub mod numeric;
mod parts;
mod training;
mod value;
mod workers;
pub mod workspace;

use trioxide_analysis::Facts;
use trioxide_common::{Diagnostic, ModuleId};
use trioxide_rust::SourceModule;
use trioxide_wasm::IslandSource;

pub use build::{BuildOptions, build};
pub use value::{escape, quote};
pub use workers::write_worker;

/// The program to compile.
#[derive(Debug, Clone, Copy)]
pub struct Input<'s> {
    /// Every module of the program.
    pub modules: &'s [SourceModule<'s>],
    /// The module that starts the server.
    pub entry: ModuleId,
    /// The entry's imports: each specifier with the module it resolved to, if it is one of
    /// `modules`.
    pub imports: &'s [(String, Option<ModuleId>)],
    /// The analysis facts of `modules`, with declared types trusted: lowering checks the
    /// arguments of every call.
    pub facts: &'s Facts,
    /// How many threads run copies of the server, with 0 for one on each core. `None` for one on
    /// each core if requests provably share nothing, and else one thread.
    pub server_threads: Option<usize>,
}

/// The runtime crate a generated program calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    /// `trioxide_node`: `node:http` on Tokio, for programs this crate lowers.
    Node,
    /// `trioxide_ecma`: all of ECMA-262, for programs `trioxide_translate` lowers.
    Ecma,
}

/// A generated native program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeProgram {
    /// What it calls.
    pub runtime: Runtime,
    /// The features of the runtime it needs.
    pub features: Vec<&'static str>,
    /// `src/main.rs`.
    pub main: String,
    /// The other files in `src`: path and contents.
    pub modules: Vec<(String, String)>,
    /// `src/index.js`, if a JavaScript engine runs the program.
    pub script: Option<String>,
    /// The modules of `trioxide_host` it calls. Only with [`Runtime::Ecma`].
    pub host: Vec<String>,
    /// Why a server doesn't fit [`Runtime::Node`]'s subset, which is faster.
    pub untyped_because: Vec<Diagnostic>,
    /// What copies of a server on several threads would each have their own of, or do at the same
    /// time, though the program has one of it. With [`Runtime::Ecma`] there can be more.
    pub shared: Vec<Diagnostic>,
    /// Problems that don't keep it from being compiled.
    pub warnings: Vec<Diagnostic>,
    /// The numeric functions, one library crate per module.
    pub islands: Vec<IslandSource>,
}

impl NativeProgram {
    /// Whether it is a server that provably does the same on several threads.
    #[must_use]
    pub fn is_independent(&self) -> bool {
        self.runtime == Runtime::Node && self.shared.is_empty()
    }
}

/// Compiles `input` to Rust, or says why it can't be.
pub fn compile(input: &Input<'_>) -> Result<NativeProgram, Vec<Diagnostic>> {
    lower::lower(input)
}

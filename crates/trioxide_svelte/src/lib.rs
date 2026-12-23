//! Compiles a small SvelteKit app to WASM through Rust (experimental).
//!
//! - [`app::read`] has the app's own Svelte parse its components and compile their styles.
//! - [`compile`] lowers the rest to one Rust program: templates, component scripts and `load`
//!   functions here, to calls of `trioxide_ui`, the runtime; numeric functions through the
//!   backend that compiles WASM islands ([`trioxide_native::numeric`]).
//! - [`build`] compiles that to `app.wasm` and writes the site around it.
//!
//! As in `trioxide_native`, lowering is the subset checker: what can't be translated with the
//! behaviour it has in Svelte is an error with its position. Nothing falls back to JS.

pub mod app;
mod build;
mod lower;
mod types;

use trioxide_analysis::Facts;
use trioxide_common::{Diagnostic, ModuleId};
use trioxide_rust::SourceModule;
use trioxide_wasm::IslandSource;

pub use app::App;
pub use build::{BuildOptions, build};

/// The app to compile.
#[derive(Debug, Clone, Copy)]
pub struct Input<'s> {
    /// The app's files.
    pub app: &'s App,
    /// Every TypeScript module it uses.
    pub modules: &'s [SourceModule<'s>],
    /// Each module's imports, with the module each refers to if it is one of `modules`.
    pub imports: &'s [Vec<(String, Option<ModuleId>)>],
    /// The analysis facts of `modules`, with declared types trusted: lowering checks the
    /// arguments of every call.
    pub facts: &'s Facts,
}

/// A generated app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvelteProgram {
    /// `src/lib.rs`.
    pub main: String,
    /// The numeric functions, one library crate per module.
    pub islands: Vec<IslandSource>,
    /// Every component's styles.
    pub css: String,
    /// `app.html`.
    pub template: String,
}

/// Compiles `input` to Rust, or says why it can't be.
pub fn compile(input: &Input<'_>) -> Result<SvelteProgram, Vec<Diagnostic>> {
    lower::lower(input)
}

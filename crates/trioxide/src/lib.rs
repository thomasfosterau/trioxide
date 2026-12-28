//! Trioxide: a TypeScript-aware optimising compiler built on oxc.
//!
//! Per function, trioxide either emits optimised, readable JavaScript or transpiles it to Rust
//! compiled to WebAssembly, wired together with generated glue. See `docs/PLAN.md` for the
//! design.
//!
//! This crate is the facade every front end uses (the `trioxide` CLI, the napi binding and
//! through it the Vite plugin):
//!
//! - [`Options`]: configuration, read from `trioxide.json` / `trioxide.jsonc`.
//! - [`Project`]: the whole-program core with `build`, `update`, `transform` and `explain`.
//! - [`ModuleOutput`], [`BuildOutput`], [`Report`], [`Diagnostic`]: results.
//!
//! ```no_run
//! use trioxide::{Options, Project};
//!
//! let mut project = Project::new(".".into(), Options::default())?;
//! let out = project.transform("src/main.ts".as_ref())?;
//! print!("{}", out.code);
//! # Ok::<(), trioxide::Error>(())
//! ```
//!
//! Status: the pipeline is a passthrough (parse, strip TypeScript, print with sourcemaps).
//! Analysis, optimisation passes and WASM islands plug in behind the same API.

mod analysis;
mod calculated_names;
mod called_and_passed;
mod called_functions;
mod complete;
mod declared_lists;
mod declared_names;
mod declared_properties;
mod declared_values;
mod error;
mod function_texts;
mod function_values;
mod generics;
mod given_generators;
mod groups;
mod helpers;
mod islands;
mod iterated;
mod iterator_methods;
mod json_types;
mod list_getters;
mod mixins;
mod named_keys;
mod omitted;
mod one_or_many;
mod options;
mod originals;
mod output;
mod own_iterators;
mod own_prototypes;
mod pipeline;
mod plainer;
mod project;
mod report;
mod text_edits;

pub use analysis::{FactRefresher, analysis_inputs, jsx_factories};
pub use error::{Error, Result};
pub use options::{
    CONFIG_FILE_NAMES, CostModel, CustomEnvironment, DevOptions, Environment, EnvironmentPreset,
    EveryCore, GlueMode, Mode, Options, Override, OverrideTarget, ServerThreads, WasmOptions,
    World,
};
pub use output::{BuildOutput, Invalidation, ModuleOutput, SourceMap};
pub use project::{Project, strip_types};
pub use report::{ExplainQuery, ModuleReport, Report};
pub use trioxide_common::{Diagnostic, Label, Severity, Span, log};
pub use trioxide_native::NativeProgram;
pub use trioxide_svelte::SvelteProgram;
pub use trioxide_translate::Target;
/// The WASM island contract, builder, glue generator and toolchain detection
/// (`trioxide check-toolchain` uses [`wasm::toolchain::Toolchain`]).
pub use trioxide_wasm as wasm;
pub use trioxide_wasm::{
    BuildError as IslandBuildError, IslandArtifact, IslandBuilder, IslandId, IslandRef,
    IslandSource, IslandSpec, WASM_URL_PLACEHOLDER,
};

/// Whether this build embeds the tsrs type checker (the `tsrs` Cargo feature).
pub const HAS_TSRS: bool = trioxide_types::HAS_TSRS;

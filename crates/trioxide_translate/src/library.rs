//! Node's own modules: JavaScript in `trioxide_host/lib`, translated with the programs that
//! import them.
//!
//! As in Node they are written in the language itself, over a few functions in Rust. They import
//! those from `native:<module>`, which is a module of the `trioxide_host` crate; programs can't.

use std::{collections::BTreeSet, path::Path};

use oxc_allocator::Allocator;
use oxc_span::SourceType;
use oxc_transformer::TransformOptions;
use rustc_hash::FxHashMap;
use trioxide_common::{Diagnostic, ModuleId};

use crate::{
    SourceModule,
    module::{Graph, ImportName, Parsed, parse},
};

macro_rules! sources {
    ($($name:literal),* $(,)?) => {
        &[$(($name, concat!("node:", $name), include_str!(concat!("../../trioxide_host/lib/", $name, ".js")))),*]
    };
}

/// Each module: its name, its specifier and its source.
const MODULES: &[Source] = sources![
    "buffer",
    "events",
    "http",
    "internal/blob",
    "internal/errors",
    "internal/fetch",
    "internal/fetch/body",
    "internal/fetch/client",
    "internal/fetch/fetch",
    "internal/fetch/formdata",
    "internal/fetch/headers",
    "internal/fetch/mime",
    "internal/fetch/request",
    "internal/fetch/response",
    "internal/fetch/webidl",
    "internal/streams/bytes",
    "internal/streams/common",
    "internal/streams/compression",
    "internal/streams/readable",
    "internal/streams/transform",
    "internal/streams/writable",
    "net",
    "stream",
    "stream/promises",
    "stream/web",
    "string_decoder",
    "timers",
    "timers/promises",
    "url",
    "util",
];

/// The module that `node:buffer` has too, but only if the program asks it for these.
const BLOB: &str = "global:internal/blob";
const BLOB_NAMES: &[&str] = &["Blob", "File"];

/// The globals that a module of Node's defines, once something imports it. `global:` stands for
/// a module that programs can't import.
const GLOBALS: &[(&str, &str)] = &[
    ("Blob", BLOB),
    ("Buffer", "node:buffer"),
    ("ByteLengthQueuingStrategy", "node:stream/web"),
    ("CompressionStream", "node:stream/web"),
    ("CountQueuingStrategy", "node:stream/web"),
    ("DecompressionStream", "node:stream/web"),
    ("File", BLOB),
    ("FormData", "global:internal/fetch"),
    ("Headers", "global:internal/fetch"),
    ("ReadableByteStreamController", "node:stream/web"),
    ("ReadableStream", "node:stream/web"),
    ("ReadableStreamBYOBReader", "node:stream/web"),
    ("ReadableStreamBYOBRequest", "node:stream/web"),
    ("ReadableStreamDefaultController", "node:stream/web"),
    ("ReadableStreamDefaultReader", "node:stream/web"),
    ("Request", "global:internal/fetch"),
    ("Response", "global:internal/fetch"),
    ("TextDecoderStream", "node:stream/web"),
    ("TextEncoderStream", "node:stream/web"),
    ("TransformStream", "node:stream/web"),
    ("TransformStreamDefaultController", "node:stream/web"),
    ("URL", "node:url"),
    ("URLSearchParams", "node:url"),
    ("WritableStream", "node:stream/web"),
    ("WritableStreamDefaultController", "node:stream/web"),
    ("WritableStreamDefaultWriter", "node:stream/web"),
    ("fetch", "global:internal/fetch/fetch"),
];

/// Which of Node's modules are in the program.
#[derive(Debug, Default)]
pub struct Library(FxHashMap<&'static str, ModuleId>);

impl Library {
    /// The module a specifier stands for, in the library itself or in the program.
    pub fn get(&self, specifier: &str, is_library: bool) -> Option<ModuleId> {
        self.0.get(find(specifier, is_library)?.0).copied()
    }
}

type Source = (&'static str, &'static str, &'static str);

fn find(specifier: &str, is_library: bool) -> Option<&'static Source> {
    let global = specifier.strip_prefix("global:");
    let name = global.unwrap_or_else(|| specifier.strip_prefix("node:").unwrap_or(specifier));
    MODULES
        .iter()
        .find(|(own, ..)| *own == name && (is_library || global.is_some() || !is_internal(own)))
}

fn is_internal(name: &str) -> bool {
    name.starts_with("internal/")
}

/// The module of `trioxide_host` a specifier in the library stands for.
pub fn native(specifier: &str) -> Option<&str> {
    specifier.strip_prefix("native:")
}

/// The specifiers programs can import, for messages.
pub fn list() -> String {
    let public: Vec<&str> = MODULES
        .iter()
        .filter(|(name, ..)| !is_internal(name))
        .map(|(_, specifier, _)| *specifier)
        .collect();
    public.join(", ")
}

/// The modules of `trioxide_host` that the program calls.
pub fn natives(graph: &Graph<'_>) -> Vec<String> {
    let used: BTreeSet<&str> = graph
        .0
        .iter()
        .filter(|module| module.is_library)
        .flat_map(|module| module.imports.values())
        .filter_map(|(specifier, _)| native(specifier))
        .collect();
    used.into_iter().map(str::to_owned).collect()
}

/// Parses the modules of Node's that the program needs and adds them to `parsed`.
pub fn add<'a>(
    allocator: &'a Allocator,
    options: &TransformOptions,
    parsed: &mut FxHashMap<ModuleId, Parsed<'a>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Library {
    let mut library = Library::default();
    let mut wanted = Vec::new();
    let mut next = 0;
    let has_blobs = parsed.values().any(imports_blobs);
    for module in parsed.values_mut() {
        next = next.max(module.module.id.index() + 1);
        request_globals(module);
        wanted.extend(requested(module));
    }
    while let Some((name, specifier, source)) = wanted.pop() {
        if library.0.contains_key(name) {
            continue;
        }
        let id = ModuleId::new(u32::try_from(next).expect("a program has fewer modules"));
        next += 1;
        library.0.insert(name, id);
        let module = SourceModule {
            id,
            path: Path::new(specifier),
            source,
            source_type: SourceType::mjs(),
            imports: &[],
        };
        if let Some(mut module) = parse(allocator, module, options, diagnostics) {
            module.is_library = true;
            request_globals(&mut module);
            if name == "buffer" && has_blobs {
                module.specifiers.insert(0, BLOB.to_owned());
            }
            wanted.extend(requested(&module));
            parsed.insert(id, module);
        }
    }
    library
}

fn requested(module: &Parsed<'_>) -> Vec<&'static Source> {
    module
        .specifiers
        .iter()
        .chain(&module.dynamic)
        .filter_map(|specifier| find(specifier, module.is_library))
        .collect()
}

/// Whether a module takes `Blob` or `File`, or everything, from `node:buffer`.
fn imports_blobs(module: &Parsed<'_>) -> bool {
    let is_buffer = |specifier: &str| find(specifier, false).is_some_and(|it| it.0 == "buffer");
    module.stars.iter().any(|own| is_buffer(own))
        || module.imports.values().any(|(specifier, name)| {
            let takes = match name {
                ImportName::Named(name) => BLOB_NAMES.contains(&&**name),
                ImportName::Namespace | ImportName::Required => true,
            };
            takes && is_buffer(specifier)
        })
}

/// Makes a module that uses a global of the library import what defines it, before the rest.
fn request_globals(module: &mut Parsed<'_>) {
    let unresolved = module.scoping.root_unresolved_references();
    for (global, specifier) in GLOBALS {
        let is_used = unresolved.keys().any(|name| *name == **global);
        let is_itself = module.module.path == Path::new(specifier)
            || specifier.strip_prefix("global:").is_some_and(|name| {
                module
                    .module
                    .path
                    .to_str()
                    .is_some_and(|path| path.ends_with(name))
            });
        if is_used && !is_itself && !module.specifiers.iter().any(|own| own == specifier) {
            module.specifiers.insert(0, (*specifier).to_owned());
        }
    }
}

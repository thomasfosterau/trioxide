//! Loads an analysis fixture: its module graph, the tsrs oracle, and the analysis.

#![allow(dead_code, reason = "shared by several test binaries")]

use std::path::{Path, PathBuf};

use trioxide_analysis::{Analysis, AnalysisOptions, ModuleInput, analyze};
use trioxide_project::{GraphOptions, ModuleGraph, find_tsconfig};
use trioxide_types::{OracleInput, SourceText, TsrsOracle, TypeOracle};

/// The analysis fixtures, sorted.
pub fn fixtures() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/analysis")
        .canonicalize()
        .unwrap();
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("input.ts").is_file())
        .map(|path| path.join("input.ts"))
        .collect();
    entries.sort();
    entries
}

/// Every fixture entry in the repository (`tests/fixtures/**/input.ts{,x}`), sorted.
pub fn all_fixtures() -> Vec<PathBuf> {
    entries_under(&["tests/fixtures"])
}

/// Every program entry the repository's tests compile: the fixtures, and the WASM and island
/// cases (`input.ts{,x}` under `tests/{fixtures,wasm,wasm-errors,islands}`), sorted.
pub fn corpus() -> Vec<PathBuf> {
    entries_under(&[
        "tests/fixtures",
        "tests/wasm",
        "tests/wasm-errors",
        "tests/islands",
    ])
}

fn entries_under(roots: &[&str]) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for name in ["input.ts", "input.tsx"] {
            if dir.join(name).is_file() {
                out.push(dir.join(name));
            }
        }
        let mut children: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        children.sort();
        for child in children {
            if child.is_dir() && child.file_name().is_some_and(|name| name != "node_modules") {
                walk(&child, out);
            }
        }
    }
    let mut out = Vec::new();
    for root in roots {
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(root)
                .canonicalize()
                .unwrap(),
            &mut out,
        );
    }
    out
}

/// A loaded and analysed fixture.
pub struct Loaded {
    pub graph: ModuleGraph,
    pub analysis: Analysis,
    pub sources: Vec<(PathBuf, String)>,
    pub closed_world: bool,
}

impl Loaded {
    /// The analysis inputs, borrowing the graph.
    pub fn inputs(&self) -> Vec<ModuleInput<'_>> {
        inputs(&self.graph)
    }
}

fn inputs(graph: &ModuleGraph) -> Vec<ModuleInput<'_>> {
    trioxide::analysis_inputs(graph)
}

/// Loads and analyses the fixture at `entry`. A first line `// world: library` selects the
/// open world; the default is the closed (`app`) world.
pub fn load(entry: &Path) -> Loaded {
    load_with(entry, 0, 0, 0)
}

/// [`load`], with declared types taken as proof.
pub fn load_trusting_types(entry: &Path) -> Loaded {
    load_opts(entry, true, 0, 0, 0)
}

/// [`load`], with the interpreter's units split into chunks of `chunk_units` and run on
/// `threads`, and entries that still change given up after `saturate_after` rounds (0: the
/// defaults), so even small fixtures go through merging and giving up.
pub fn load_with(
    entry: &Path,
    chunk_units: usize,
    threads: usize,
    saturate_after: usize,
) -> Loaded {
    load_opts(entry, false, chunk_units, threads, saturate_after)
}

fn load_opts(
    entry: &Path,
    trust_types: bool,
    chunk_units: usize,
    threads: usize,
    saturate_after: usize,
) -> Loaded {
    let dir = entry.parent().unwrap();
    let source = std::fs::read_to_string(entry).unwrap();
    let closed_world = !source.starts_with("// world: library");
    let tsconfig = find_tsconfig(dir);
    let settings = tsconfig
        .as_deref()
        .map(|path| trioxide_project::CompilerSettings::load(path).unwrap());
    let (jsx_factory, jsx_fragment_factory) = settings
        .as_ref()
        .map_or((None, None), trioxide::jsx_factories);
    let mut graph = ModuleGraph::new(GraphOptions {
        root: dir.to_path_buf(),
        tsconfig: tsconfig.clone(),
    });
    graph.add_entries(&[entry.to_path_buf()]).unwrap();
    let mut oracle = TsrsOracle::default();
    let sources: Vec<SourceText<'_>> = graph
        .modules()
        .iter()
        .map(|module| SourceText {
            module: module.id,
            path: &module.path,
            source: &module.source,
        })
        .collect();
    oracle.load(&OracleInput {
        root: dir,
        tsconfig: tsconfig.as_deref(),
        modules: &sources,
        check: false,
        check_js: false,
    });
    let analysis = analyze(
        &inputs(&graph),
        &mut oracle,
        AnalysisOptions {
            closed_world,
            trust_types,
            jsx_factory,
            jsx_fragment_factory,
            entries: graph.entries().to_vec(),
            chunk_units,
            threads,
            saturate_after,
        },
    );
    let sources = graph
        .modules()
        .iter()
        .map(|module| (module.path.clone(), module.source.to_string()))
        .collect();
    Loaded {
        graph,
        analysis,
        sources,
        closed_world,
    }
}

/// The fixture's `trioxide.json`, if any.
pub fn options_for(dir: &Path) -> trioxide::Options {
    trioxide::Options::find_config(dir).map_or_else(trioxide::Options::default, |path| {
        trioxide::Options::from_file(&path).unwrap()
    })
}

//! The `trioxide` command-line tool (PLAN §7 "CLI").
//!
//! [`run`] is the whole tool: the `trioxide` binary calls it with the process arguments, and
//! the napi binding exposes it as `runCli(argv)` so the npm package's bin shares this one
//! implementation. [`discover_config`] and [`read_config`] are the config lookup it uses,
//! also shared with the Vite plugin through the binding.

#![expect(clippy::print_stderr, reason = "a CLI reports on stderr")]

mod config;
mod explain;
mod render;
mod watch;

use std::{
    ffi::OsString,
    fmt::Write as _,
    io::Write as _,
    path::{Path, PathBuf},
};

use clap::{Args, Parser, Subcommand, ValueEnum};
use trioxide::{
    Diagnostic, Environment, EnvironmentPreset, ExplainQuery, IslandArtifact, IslandSource,
    ModuleOutput, Options, Project, ServerThreads, Severity, Target, WASM_URL_PLACEHOLDER,
};
use trioxide_wasm::toolchain::Toolchain;

/// Where `trioxide build` writes island glue, `.wasm` files and (`--emit=rust`) crates,
/// under the output directory.
const ISLANDS_DIR: &str = "_islands";

pub use config::{discover_config, read_config};
use render::Renderer;

#[derive(Debug, Parser)]
#[command(
    name = "trioxide",
    version,
    about = "A TypeScript-aware optimising compiler: readable JS or Rust/WASM, per function."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    #[command(flatten)]
    global: GlobalArgs,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Compile one file and print the JavaScript to stdout.
    Transform {
        /// The TypeScript file.
        file: PathBuf,
    },
    /// Compile the program reachable from the entries into a directory.
    Build {
        /// Entry modules.
        #[arg(required = true)]
        entries: Vec<PathBuf>,
        /// Where to write the output, mirroring the layout under the project root.
        #[arg(long, default_value = "dist")]
        out_dir: PathBuf,
        /// Rebuild whenever a module in the graph or the config changes.
        #[arg(long, short)]
        watch: bool,
    },
    /// Compile a program to a native binary through Rust (experimental).
    ///
    /// The binary has no JS engine, so what can't be compiled is an error. `node:http`
    /// servers run on Tokio, and only a subset of server code is supported.
    /// `--target workers` writes a Rust project for Cloudflare Workers instead of a binary.
    /// `--emit=rust` prints the generated Rust instead.
    Native {
        /// The module to run.
        entry: PathBuf,
        /// What runs the program.
        #[arg(long, value_enum, default_value = "native")]
        target: TargetArg,
        /// What the program can use besides the language: Node's globals and modules, only the
        /// globals that web runtimes share, or nothing. Default: what fits the target. Overrides `environment` in the config.
        #[arg(long, value_enum)]
        environment: Option<EnvironmentArg>,
        /// How many threads answer a server's requests: a number, or `cores`. Each runs a copy of
        /// the program, so requests on different threads share no variables. Default:
        /// `serverThreads` in the config file, else one, or `cores` if requests provably share
        /// nothing.
        #[arg(long, value_name = "THREADS")]
        server_threads: Option<ServerThreads>,
        /// The binary to write, or the directory for a project. Default: the entry's name without
        /// its extension, or `worker`.
        #[arg(long, short)]
        out: Option<PathBuf>,
        /// Optimise for how the program is used: a shell command that uses it, and finds its path
        /// in `TRIOXIDE_PROGRAM`. The program is built twice, first with counters for this
        /// command. Needs `rustup component add llvm-tools`.
        #[arg(long, value_name = "COMMAND")]
        train: Option<String>,
    },
    /// Compile a small SvelteKit app to run in WASM (experimental).
    ///
    /// Components, `load` functions and routing are compiled to one WASM module through Rust.
    /// Only a subset of Svelte is supported, and what isn't is an error. `--emit=rust` prints
    /// the generated Rust instead.
    Svelte {
        /// The app's directory.
        #[arg(default_value = ".")]
        app: PathBuf,
        /// Where to write the site. Default: `build-wasm` in the app.
        #[arg(long, short)]
        out: Option<PathBuf>,
    },
    /// Explain partitioning and optimisation decisions for a file or function (`file[:fn]`):
    /// per function, JS or WASM and why, the failed eligibility rules, the cost-model numbers
    /// and the JS passes that fired or skipped.
    Explain {
        /// `file` or `file:function`; every module of the program if omitted.
        target: Option<String>,
        /// Entry modules of the program to analyse. Default: the target's file.
        #[arg(long = "entry", value_name = "FILE")]
        entries: Vec<PathBuf>,
        /// Print the decision log as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Report whether the Rust toolchain needed for WASM islands is installed.
    CheckToolchain {
        /// Print the result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Strip types only, with no analysis or optimisation (the differential suite's baseline).
    #[command(hide = true)]
    Strip {
        /// The TypeScript file.
        file: PathBuf,
    },
}

#[derive(Debug, Clone, Args)]
struct GlobalArgs {
    /// A `trioxide.json` / `trioxide.jsonc` file. Default: the nearest one at or above the
    /// project root.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// The project root. Default: the config file's directory, else the nearest directory
    /// above the input containing a tsconfig or trioxide config, else the working directory.
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    /// How aggressively functions move to WebAssembly.
    #[arg(long, global = true, value_enum)]
    mode: Option<ModeArg>,
    /// Closed-world (`app`) or open-world (`library`) assumption.
    #[arg(long, global = true, value_enum)]
    world: Option<WorldArg>,
    /// Treat declared TypeScript types as proof.
    #[arg(long, global = true)]
    trust_types: bool,
    /// Never produce WASM islands.
    #[arg(long, global = true)]
    no_wasm: bool,
    /// Fail instead of falling back to JS when an island can't be built (e.g. no Rust
    /// toolchain).
    #[arg(long, global = true)]
    require_wasm: bool,
    /// Build the island in this directory (`island.json` plus `src/`) as if the partitioner
    /// had chosen it. A debug and test hook until islands are selected automatically.
    #[arg(long, global = true, hide = true, value_name = "DIR")]
    debug_island: Vec<PathBuf>,
    /// What to emit. `facts` prints the analysis facts of a `transform`ed file.
    #[arg(long, global = true, value_enum, default_value = "js")]
    emit: Emit,
    /// When to colour diagnostics. `auto` colours a terminal unless `NO_COLOR` is set.
    #[arg(long, global = true, value_enum, default_value = "auto")]
    color: ColorArg,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ModeArg {
    JsOnly,
    Auto,
    WasmPreferred,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum TargetArg {
    /// This machine.
    Native,
    /// Cloudflare Workers, through workers-rs.
    Workers,
}

impl From<TargetArg> for Target {
    fn from(target: TargetArg) -> Self {
        match target {
            TargetArg::Native => Self::Native,
            TargetArg::Workers => Self::Workers,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum EnvironmentArg {
    Node,
    Web,
    Workers,
    Ecmascript,
}

impl From<EnvironmentArg> for Environment {
    fn from(environment: EnvironmentArg) -> Self {
        Self::Preset(match environment {
            EnvironmentArg::Node => EnvironmentPreset::Node,
            EnvironmentArg::Web => EnvironmentPreset::Web,
            EnvironmentArg::Workers => EnvironmentPreset::Workers,
            EnvironmentArg::Ecmascript => EnvironmentPreset::Ecmascript,
        })
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum WorldArg {
    App,
    Library,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Emit {
    Js,
    Rust,
    Wasm,
    Report,
    Facts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ColorArg {
    Auto,
    Always,
    Never,
}

/// A failure that ends the command.
enum Failure {
    /// Bad usage or an unimplemented feature (exit code 2).
    Usage(String),
    /// trioxide failed or the input has errors (exit code 1).
    Error(String),
}

impl From<trioxide::Error> for Failure {
    fn from(error: trioxide::Error) -> Self {
        Self::Error(error.to_string())
    }
}

/// Runs the CLI with `args` (the first one is the program name) and returns the exit code:
/// 0 on success, 1 when trioxide failed or the input has errors, 2 for bad usage.
///
/// Output goes to the process's stdout and stderr.
pub fn run<I, T>(args: I) -> u8
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            let _ = error.print();
            return if error.use_stderr() { 2 } else { 0 };
        }
    };
    let renderer = Renderer::new(match cli.global.color {
        ColorArg::Auto => None,
        ColorArg::Always => Some(true),
        ColorArg::Never => Some(false),
    });
    match execute(&cli, &renderer) {
        Ok(()) => 0,
        Err(Failure::Usage(message)) => {
            renderer.error(&message);
            2
        }
        Err(Failure::Error(message)) => {
            if !message.is_empty() {
                renderer.error(&message);
            }
            1
        }
    }
}

fn execute(cli: &Cli, renderer: &Renderer) -> Result<(), Failure> {
    let global = &cli.global;
    let is_build = matches!(cli.command, Command::Build { .. });
    match global.emit {
        Emit::Js => {}
        Emit::Facts => {
            let Command::Transform { file } = &cli.command else {
                return Err(Failure::Usage(
                    "--emit=facts only applies to `trioxide transform`".into(),
                ));
            };
            let file = std::path::absolute(file)
                .map_err(|error| Failure::Error(format!("{}: {error}", file.display())))?;
            let mut project = open_project(global, Some(&file))?;
            print_stdout(&project.facts(&file)?);
            return Ok(());
        }
        Emit::Rust | Emit::Wasm if is_build => {}
        Emit::Rust if matches!(cli.command, Command::Native { .. } | Command::Svelte { .. }) => {}
        Emit::Rust if matches!(cli.command, Command::Transform { .. }) => {
            let Command::Transform { file } = &cli.command else {
                unreachable!("matched above")
            };
            let file = std::path::absolute(file)
                .map_err(|error| Failure::Error(format!("{}: {error}", file.display())))?;
            let mut project = open_project(global, Some(&file))?;
            let islands = project.rust_islands(std::slice::from_ref(&file))?;
            let report = project.explain(&ExplainQuery::default());
            for diagnostic in &report.diagnostics {
                renderer.project_diagnostic(diagnostic);
            }
            if report.diagnostics.iter().any(Diagnostic::is_error) {
                return Err(Failure::Error(String::new()));
            }
            let mut text = String::new();
            for island in &islands {
                let _ = writeln!(
                    text,
                    "// {}/island.json\n{}",
                    island.spec.id,
                    island.spec.to_json()
                );
                for (path, source) in &island.files {
                    let _ = write!(text, "\n// {}/{path}\n{source}", island.spec.id);
                }
            }
            print_stdout(&text);
            return Ok(());
        }
        Emit::Rust | Emit::Wasm | Emit::Report => {
            return Err(not_implemented(&format!(
                "--emit={}{}",
                emit_name(global.emit),
                if is_build {
                    ""
                } else {
                    " outside `trioxide build`"
                }
            )));
        }
    }

    match &cli.command {
        Command::Transform { file } => {
            // Resolved once, against the working directory (not again against the root).
            let file = std::path::absolute(file)
                .map_err(|error| Failure::Error(format!("{}: {error}", file.display())))?;
            let mut project = open_project(global, Some(&file))?;
            // Analyse the program from this file first, as `build` does: a project that was
            // never analysed transforms without facts, so no fact-driven pass would fire.
            project.plan(std::slice::from_ref(&file))?;
            let out = project.transform(&file)?;
            renderer.module_diagnostics(&out);
            if out.has_errors() {
                return Err(Failure::Error(String::new()));
            }
            print_stdout(&out.code);
            Ok(())
        }
        Command::Strip { file } => {
            let (root, options, _) = resolve_config(global, Some(file))?;
            let source = std::fs::read_to_string(file)
                .map_err(|error| Failure::Error(format!("{}: {error}", file.display())))?;
            let out = trioxide::strip_types(&root, file, &source, &options)?;
            renderer.module_diagnostics(&out);
            if out.has_errors() {
                return Err(Failure::Error(String::new()));
            }
            print_stdout(&out.code);
            Ok(())
        }
        Command::Build {
            entries,
            out_dir,
            watch,
        } => {
            if *watch {
                return watch::watch(global, entries, out_dir, renderer);
            }
            let mut project = open_project(global, entries.first())?;
            if global.emit == Emit::Rust {
                let runtime = project.island_runtime_dir()?;
                for island in project.rust_islands(entries)? {
                    write_island_crate(out_dir, &island, &runtime)?;
                }
                return Ok(());
            }
            build_once(&mut project, entries, out_dir, global.emit, renderer)
        }
        Command::Native {
            entry,
            target,
            environment,
            server_threads,
            out,
            train,
        } => native(
            global,
            entry,
            Platform {
                target: (*target).into(),
                environment: *environment,
                server_threads: *server_threads,
            },
            train.as_deref(),
            out.as_deref(),
            renderer,
        ),
        Command::Svelte { app, out } => svelte(global, app, out.as_deref(), renderer),
        Command::Explain {
            target,
            entries,
            json,
        } => explain(global, target.as_deref(), entries, *json, renderer),
        Command::CheckToolchain { json } => check_toolchain(*json, renderer),
    }
}

/// Names the variables that `found` is about, as far as there is room.
fn also_shared(found: &[Diagnostic]) -> Option<String> {
    const MOST: usize = 20;
    let names = found.iter().filter_map(|it| it.message.split('`').nth(1));
    let names: Vec<String> = names.map(|name| format!("`{name}`")).collect();
    let shown = names[..names.len().min(MOST)].join(", ");
    match names.len().saturating_sub(MOST) {
        _ if names.is_empty() => None,
        0 => Some(format!("these change too: {shown}")),
        more => Some(format!("these change too: {shown} and {more} more")),
    }
}

/// What a native program runs on, as the arguments say.
struct Platform {
    target: Target,
    environment: Option<EnvironmentArg>,
    server_threads: Option<ServerThreads>,
}

/// `trioxide native`: compiles a program to Rust, and unless `--emit=rust` to a binary or a
/// project.
fn native(
    global: &GlobalArgs,
    entry: &Path,
    Platform {
        target,
        environment,
        server_threads,
    }: Platform,
    training: Option<&str>,
    out: Option<&Path>,
    renderer: &Renderer,
) -> Result<(), Failure> {
    if training.is_some() && target != Target::Native {
        return Err(Failure::Usage(
            "--train needs a program that runs on this machine".into(),
        ));
    }
    let entry = absolute(entry)?;
    let (root, mut options, _) = resolve_config(global, Some(&entry))?;
    if let Some(environment) = environment {
        options.environment = environment.into();
    } else if options.environment == Environment::default() {
        options.environment = target.environment();
    }
    options.server_threads = server_threads.or(options.server_threads);
    let has_threads = options.server_threads.is_some();
    let mut project = Project::new(root, options)?;
    project.set_native_target(target);
    add_debug_islands(global, &mut project)?;
    let program = compiled(project.native_program(&entry)?, renderer)?;
    for warning in &program.warnings {
        renderer.project_diagnostic(warning);
    }
    // The first is enough to look into: there can be one for every line.
    if let Some(reason) = program.untyped_because.first() {
        renderer.project_diagnostic(&Diagnostic {
            severity: Severity::Advice,
            message: format!(
                "compiled without its types, which is slower, because of {}: {}",
                match program.untyped_because.len() {
                    1 => "one part".to_owned(),
                    count => format!("{count} parts, such as this one"),
                },
                reason.message
            ),
            ..reason.clone()
        });
    }
    if has_threads {
        if let Some(shared) = program.shared.first() {
            renderer.project_diagnostic(&Diagnostic {
                message: format!(
                    "several threads can change what this server does, because of {}: {}",
                    match program.shared.len() {
                        1 => "one place".to_owned(),
                        count => format!("{count} places, such as this one"),
                    },
                    shared.message
                ),
                help: also_shared(&program.shared[1..]),
                ..shared.clone()
            });
        }
    } else if program.is_independent() {
        renderer.project_diagnostic(&Diagnostic::new(
            Severity::Advice,
            "requests share nothing, so this server uses every core; `--server-threads 1` keeps \
             it to one",
        ));
    }
    if global.emit == Emit::Rust {
        print_rust(
            match target {
                Target::Native => "src/main.rs",
                Target::Workers => "src/lib.rs",
            },
            &program.main,
            &program.modules,
            &program.islands,
        );
        return Ok(());
    }
    if target == Target::Workers {
        let out = absolute(out.unwrap_or(Path::new("worker")))?;
        project.write_worker(&program, &out)?;
        return Ok(());
    }
    let out = match out {
        Some(out) => absolute(out)?,
        None => absolute(Path::new(entry.file_stem().unwrap_or_default()))?
            .with_extension(std::env::consts::EXE_EXTENSION),
    };
    project.build_native(&program, training, &out)?;
    Ok(())
}

/// `trioxide svelte`: compiles an app to Rust, and unless `--emit=rust` to a site.
fn svelte(
    global: &GlobalArgs,
    app: &Path,
    out: Option<&Path>,
    renderer: &Renderer,
) -> Result<(), Failure> {
    let app = absolute(app)?;
    let global = &GlobalArgs {
        root: Some(app.clone()),
        ..global.clone()
    };
    let mut project = open_project(global, None)?;
    let program = compiled(project.svelte_program()?, renderer)?;
    if global.emit == Emit::Rust {
        print_rust("src/lib.rs", &program.main, &[], &program.islands);
        return Ok(());
    }
    let out = match out {
        Some(out) => absolute(out)?,
        None => app.join("build-wasm"),
    };
    project.build_svelte(&program, &out)?;
    Ok(())
}

fn absolute(path: &Path) -> Result<PathBuf, Failure> {
    std::path::absolute(path)
        .map_err(|error| Failure::Error(format!("{}: {error}", path.display())))
}

/// A generated program, or its errors, reported.
fn compiled<T>(result: Result<T, Vec<Diagnostic>>, renderer: &Renderer) -> Result<T, Failure> {
    result.map_err(|diagnostics| {
        for diagnostic in &diagnostics {
            renderer.project_diagnostic(diagnostic);
        }
        Failure::Error(String::new())
    })
}

fn print_rust(name: &str, main: &str, modules: &[(String, String)], islands: &[IslandSource]) {
    let mut text = format!("// {name}\n{main}");
    for (path, source) in modules {
        let _ = write!(text, "\n// src/{path}\n{source}");
    }
    for island in islands {
        for (path, source) in &island.files {
            let _ = write!(text, "\n// {}/{path}\n{source}", island.spec.id);
        }
    }
    print_stdout(&text);
}

/// `trioxide explain`: plans the program from the entries (or the target's file) and prints
/// the decision log for the target.
fn explain(
    global: &GlobalArgs,
    target: Option<&str>,
    entries: &[PathBuf],
    json: bool,
    renderer: &Renderer,
) -> Result<(), Failure> {
    let mut query: ExplainQuery = target.unwrap_or_default().parse().unwrap_or_default();
    let cwd = std::env::current_dir().map_err(|error| Failure::Error(error.to_string()))?;
    if let Some(file) = &query.file {
        query.file = Some(cwd.join(file));
    }
    let mut project = open_project(global, entries.first().or(query.file.as_ref()))?;
    let entries: Vec<PathBuf> = if entries.is_empty() {
        // The whole program decides: the page's module scripts, else the target itself.
        let pages = page_entries(project.root());
        if pages.is_empty() {
            let Some(file) = query.file.clone() else {
                return Err(Failure::Usage(
                    "trioxide explain needs a file (`trioxide explain src/main.ts[:fn]`), \
                     --entry, or an index.html with module scripts"
                        .into(),
                ));
            };
            renderer.info(&format!(
                "no --entry: analysing {} as the program's entry, so the arguments of its \
                 exports are unknown (pass --entry <entry module> to explain it in context)",
                file.display()
            ));
            vec![file]
        } else {
            pages
        }
    } else {
        // Relative to the project root, as `build` takes them.
        entries.to_vec()
    };
    project.plan(&entries)?;
    let report = project.explain(&query);
    for diagnostic in &report.diagnostics {
        renderer.project_diagnostic(diagnostic);
    }
    let wasm = project.options().wasm.enabled;
    if !wasm {
        renderer.info("WASM is off (--no-wasm or `wasm.enabled: false`): everything stays JS");
    } else if project.options().mode == trioxide::Mode::JsOnly {
        renderer.info("mode is js-only: only directives and overrides create islands");
    }
    if wasm
        && let Some(function) = &query.function
        && report.modules.iter().all(|m| m.log.functions.is_empty())
    {
        let all = project.explain(&ExplainQuery {
            function: None,
            ..query.clone()
        });
        let mut names: Vec<&str> = all
            .modules
            .iter()
            .flat_map(|m| &m.log.functions)
            .filter_map(|f| f.name.as_deref())
            .collect();
        names.dedup();
        return Err(Failure::Error(if names.is_empty() {
            format!("trioxide considered no function `{function}` there")
        } else {
            format!(
                "trioxide considered no function `{function}` there; it considered {}",
                names.join(", ")
            )
        }));
    }
    if json {
        let text = serde_json::to_string_pretty(&report).expect("reports serialise");
        print_stdout(&format!("{text}\n"));
    } else {
        let graph = project.graph();
        let source = |path: &Path| {
            graph
                .get(path)
                .map(|id| graph.module(id).source.to_string())
        };
        print_stdout(&explain::render(&report, project.root(), &source));
    }
    Ok(())
}

/// The module scripts of `root/index.html` (`<script type="module" src="…">`), as Vite
/// takes them for entries.
fn page_entries(root: &Path) -> Vec<PathBuf> {
    let Ok(html) = std::fs::read_to_string(root.join("index.html")) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for tag in html.split("<script").skip(1) {
        let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
        if !tag.contains("type=\"module\"") {
            continue;
        }
        let Some(start) = tag.find("src=\"").map(|i| i + 5) else {
            continue;
        };
        let Some(len) = tag[start..].find('"') else {
            continue;
        };
        let src = tag[start..start + len].trim_start_matches('/');
        let path = root.join(src);
        if path.is_file() {
            entries.push(path);
        }
    }
    entries
}

/// Builds `entries` and writes every module (unless `emit` is `wasm`) and island under
/// `out_dir`.
fn build_once(
    project: &mut Project,
    entries: &[PathBuf],
    out_dir: &Path,
    emit: Emit,
    renderer: &Renderer,
) -> Result<(), Failure> {
    let output = project.build(entries)?;
    for diagnostic in &output.report.diagnostics {
        renderer.project_diagnostic(diagnostic);
    }
    for module in &output.modules {
        renderer.module_diagnostics(module);
    }
    if output.has_errors() {
        return Err(Failure::Error("build failed".into()));
    }
    if emit == Emit::Js {
        for module in &output.modules {
            write_module(project.root(), out_dir, module)?;
        }
    }
    for island in &output.islands {
        write_island(project.root(), out_dir, island)?;
    }
    Ok(())
}

fn check_toolchain(json: bool, renderer: &Renderer) -> Result<(), Failure> {
    let toolchain = Toolchain::detect();
    if json {
        let text = serde_json::to_string_pretty(&serde_json::json!({
            "toolchain": toolchain,
            "missing": toolchain.missing(),
            "canBuildIslands": toolchain.can_build_islands(),
        }))
        .expect("toolchain serialises");
        print_stdout(&format!("{text}\n"));
    } else {
        renderer.toolchain(&toolchain);
    }
    if toolchain.can_build_islands() {
        Ok(())
    } else {
        Err(Failure::Error(String::new()))
    }
}

fn not_implemented(what: &str) -> Failure {
    Failure::Usage(format!("{what} is not yet implemented"))
}

fn emit_name(emit: Emit) -> &'static str {
    match emit {
        Emit::Js => "js",
        Emit::Rust => "rust",
        Emit::Wasm => "wasm",
        Emit::Report => "report",
        Emit::Facts => "facts",
    }
}

/// Finds the project root, options and config file from the flags, the config files above
/// the root and `input`'s location.
fn resolve_config(
    global: &GlobalArgs,
    input: Option<&PathBuf>,
) -> Result<(PathBuf, Options, Option<PathBuf>), Failure> {
    let cwd = std::env::current_dir().map_err(|error| Failure::Error(error.to_string()))?;
    let root = match (&global.root, &global.config) {
        (Some(root), _) => cwd.join(root),
        (None, Some(config)) => config
            .parent()
            .map_or_else(|| cwd.clone(), |dir| cwd.join(dir)),
        (None, None) => input
            .and_then(|input| discover_root(&cwd.join(input)))
            .unwrap_or_else(|| cwd.clone()),
    };
    let config = global
        .config
        .as_ref()
        .map(|config| cwd.join(config))
        .or_else(|| discover_config(&root));
    let mut options = match &config {
        Some(path) => Options::from_file(path)?,
        None => Options::default(),
    };

    if let Some(mode) = global.mode {
        options.mode = match mode {
            ModeArg::JsOnly => trioxide::Mode::JsOnly,
            ModeArg::Auto => trioxide::Mode::Auto,
            ModeArg::WasmPreferred => trioxide::Mode::WasmPreferred,
        };
    }
    if let Some(world) = global.world {
        options.world = Some(match world {
            WorldArg::App => trioxide::World::App,
            WorldArg::Library => trioxide::World::Library,
        });
    }
    if global.trust_types {
        options.trust_types = true;
    }
    if global.no_wasm {
        options.wasm.enabled = false;
    }
    if global.require_wasm {
        options.wasm.require = true;
    }
    Ok((root, options, config))
}

/// The nearest directory at or above `file` with a tsconfig or trioxide config.
fn discover_root(file: &Path) -> Option<PathBuf> {
    file.parent()?
        .ancestors()
        .find(|dir| dir.join("tsconfig.json").is_file() || Options::find_config(dir).is_some())
        .map(Path::to_path_buf)
}

fn open_project(global: &GlobalArgs, input: Option<&PathBuf>) -> Result<Project, Failure> {
    let (root, options, _) = resolve_config(global, input)?;
    let mut project = Project::new(root, options)?;
    add_debug_islands(global, &mut project)?;
    Ok(project)
}

/// Adds the `--debug-island` directories to `project`.
fn add_debug_islands(global: &GlobalArgs, project: &mut Project) -> Result<(), Failure> {
    for dir in &global.debug_island {
        let island = IslandSource::load(dir).map_err(|error| {
            Failure::Error(format!("--debug-island {}: {error}", dir.display()))
        })?;
        project.add_debug_island(island);
    }
    Ok(())
}

fn print_stdout(text: &str) {
    let mut stdout = std::io::stdout().lock();
    // A closed pipe (`trioxide transform … | head`) is not an error worth reporting.
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
}

/// Writes a module (and its sourcemap) under `out_dir`, mirroring its path under `root`.
/// Where `trioxide build` writes the module at `path`, relative to the output directory.
fn output_path(root: &Path, path: &Path) -> PathBuf {
    let relative = path.strip_prefix(root).map_or_else(
        |_| PathBuf::from("_external").join(path.file_name().unwrap_or_default()),
        Path::to_path_buf,
    );
    output_name(&relative)
}

fn write_module(root: &Path, out_dir: &Path, module: &ModuleOutput) -> Result<(), Failure> {
    let relative = output_path(root, &module.path);
    let destination = out_dir.join(&relative);
    let io_error =
        |error: std::io::Error| Failure::Error(format!("{}: {error}", destination.display()));
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(io_error)?;
    }
    let depth = relative.components().count().saturating_sub(1);
    let mut code = link_islands(&module.code, &module.islands, depth);
    if let Some(map) = &module.map {
        let map_path = destination.with_extension(format!(
            "{}.map",
            destination
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("js")
        ));
        std::fs::write(&map_path, map.as_json()).map_err(io_error)?;
        let name = map_path.file_name().unwrap_or_default().to_string_lossy();
        code.push_str("//# sourceMappingURL=");
        code.push_str(&name);
        code.push('\n');
    }
    std::fs::write(&destination, code).map_err(io_error)
}

/// Points a module's glue imports at `<out_dir>/_islands/<id>.js`, from a module `depth`
/// directories below the output directory.
fn link_islands(code: &str, islands: &[trioxide::IslandRef], depth: usize) -> String {
    let mut code = code.to_string();
    let prefix = if depth == 0 {
        "./".to_string()
    } else {
        "../".repeat(depth)
    };
    for island in islands {
        let target = format!("{prefix}{ISLANDS_DIR}/{}.js", island.id);
        // Whole string literals only: one id can be a prefix of another (`k1`, `k10`).
        let escaped = island.specifier.replace('\0', "\\0");
        for specifier in [&escaped, &island.specifier] {
            for quote in ['"', '\'', '`'] {
                code = code.replace(
                    &format!("{quote}{specifier}{quote}"),
                    &format!("{quote}{target}{quote}"),
                );
            }
        }
    }
    code
}

/// Writes an island's glue and `.wasm` into `<out_dir>/_islands/`, pointing the glue at the
/// `.wasm` next to it.
fn write_island(root: &Path, out_dir: &Path, island: &IslandArtifact) -> Result<(), Failure> {
    let dir = out_dir.join(ISLANDS_DIR);
    let mut glue = island.glue.replace(
        WASM_URL_PLACEHOLDER,
        &format!("./{}", island.wasm_file_name()),
    );
    // The glue names its fallback by source path; point it at the compiled module.
    if let Some(fallback) = &island.spec.fallback
        && Path::new(fallback).is_absolute()
    {
        let relative = output_path(root, Path::new(fallback));
        let parts: Vec<String> = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        let quote = |text: &str| serde_json::to_string(text).expect("strings serialise");
        glue = glue.replace(&quote(fallback), &quote(&format!("../{}", parts.join("/"))));
    }
    write_file(&dir.join(island.glue_file_name()), glue.as_bytes())?;
    write_file(&dir.join(island.wasm_file_name()), &island.wasm)
}

/// Writes an island's crate (`island.json`, a standalone `Cargo.toml`, `src/`) into
/// `<out_dir>/_islands/<id>/`.
fn write_island_crate(
    out_dir: &Path,
    island: &IslandSource,
    runtime: &Path,
) -> Result<(), Failure> {
    let dir = out_dir.join(ISLANDS_DIR).join(&island.spec.id.0);
    write_file(&dir.join("island.json"), island.spec.to_json().as_bytes())?;
    write_file(&dir.join("Cargo.toml"), island.manifest(runtime).as_bytes())?;
    for (path, source) in &island.files {
        write_file(&dir.join(path), source.as_bytes())?;
    }
    Ok(())
}

fn write_file(path: &Path, contents: &[u8]) -> Result<(), Failure> {
    let io_error = |error: std::io::Error| Failure::Error(format!("{}: {error}", path.display()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io_error)?;
    }
    std::fs::write(path, contents).map_err(io_error)
}

/// `a.ts` → `a.js`, `a.mts` → `a.mjs`, `a.cts` → `a.cjs`, `a.tsx` → `a.js`.
fn output_name(path: &Path) -> PathBuf {
    let extension = match path.extension().and_then(|ext| ext.to_str()) {
        Some("mts" | "mjs") => "mjs",
        Some("cts" | "cjs") => "cjs",
        _ => "js",
    };
    path.with_extension(extension)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn island_links_match_whole_specifiers() {
        let islands: Vec<trioxide::IslandRef> = ["k1", "k10"]
            .into_iter()
            .map(|id| {
                let id = trioxide::IslandId(id.to_string());
                trioxide::IslandRef {
                    specifier: id.glue_specifier(),
                    id,
                }
            })
            .collect();
        let code = "import { a } from \"\\0trioxide:island/k10\";\nimport { b } from '\\0trioxide:island/k1';\n";
        assert_eq!(
            link_islands(code, &islands, 1),
            "import { a } from \"../_islands/k10.js\";\nimport { b } from '../_islands/k1.js';\n"
        );
    }
}

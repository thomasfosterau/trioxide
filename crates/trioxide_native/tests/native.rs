//! Snapshots of what `trioxide native` generates for `examples/http-server` and for the programs
//! in `tests/native/generated`, and of its errors for `tests/native/unsupported*`. The example's
//! own test and `tests/native/native.test.js` run binaries against Node.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

use trioxide::{Diagnostic, NativeProgram, Options, Project};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn compile(entry: &Path) -> Result<NativeProgram, Vec<Diagnostic>> {
    compile_with(entry, Options::default())
}

fn compile_with(entry: &Path, options: Options) -> Result<NativeProgram, Vec<Diagnostic>> {
    let root = entry.parent().unwrap().to_path_buf();
    Project::new(root, options)
        .unwrap()
        .native_program(entry)
        .unwrap()
}

fn snapshot(dir: &Path, name: &str, text: &str) {
    let mut settings = insta::Settings::clone_current();
    settings.set_snapshot_path(dir);
    settings.set_prepend_module_to_snapshot(false);
    settings.set_omit_expression(true);
    settings.bind(|| insta::assert_snapshot!(name.to_string(), text));
}

#[test]
fn the_example() {
    let example = repo().join("examples/http-server");
    let program = compile(&example.join("src/server.ts")).unwrap();
    let mut text = format!("//- main.rs\n{}", program.main);
    for island in &program.islands {
        for (path, source) in &island.files {
            write!(text, "\n//- {}/{path}\n{source}", island.spec.id).unwrap();
        }
    }
    snapshot(&example, "generated", &text);
}

fn program_text(program: &NativeProgram) -> String {
    let mut text = format!("//- main.rs\n{}", program.main);
    for (path, source) in &program.modules {
        write!(text, "\n//- {path}\n{source}").unwrap();
    }
    text
}

const PASSES: [&str; 15] = [
    "checks",
    "closure-hoist",
    "dce",
    "fold",
    "for-of",
    "hidden-class",
    "imports",
    "inline",
    "inline-fn",
    "licm",
    "params",
    "partial-eval",
    "pipelines",
    "scalar",
    "simplify",
];

/// The one to one translation, so without the passes that run before it.
#[test]
fn translated_programs() {
    let dir = repo().join("tests/native/generated");
    let passes = PASSES.map(|pass| (pass.to_owned(), false)).into();
    let options = Options {
        passes,
        ..Options::default()
    };
    for name in [
        "variables",
        "completions",
        "classes",
        "coroutines",
        "decorators",
        "direct",
        "methods",
        "constructors",
        "proven-types",
    ] {
        let program = compile_with(&dir.join(format!("{name}.ts")), options.clone()).unwrap();
        snapshot(&dir, name, &program_text(&program));
    }
}

/// What keeps a server from being compiled with its types.
#[test]
fn untyped_servers() {
    let dir = repo().join("tests/native/unsupported");
    let program = compile(&dir.join("server.ts")).unwrap();
    assert_eq!(program.host, ["buffer", "http", "tcp", "url", "util"]);
    diagnostics(&dir, program.untyped_because);
}

#[test]
fn objects_that_do_not_escape() {
    let dir = repo().join("tests/native/generated");
    let program = compile(&dir.join("scalars.ts")).unwrap();
    snapshot(&dir, "scalars", &program_text(&program));
}

#[test]
fn unsupported_programs() {
    let dir = repo().join("tests/native/unsupported-language");
    diagnostics(&dir, compile(&dir.join("input.ts")).unwrap_err());
}

fn diagnostics(dir: &Path, diagnostics: Vec<Diagnostic>) {
    let mut text = String::new();
    for diagnostic in diagnostics {
        let file = diagnostic.file.as_deref().unwrap();
        let source = std::fs::read_to_string(file).unwrap();
        let span = diagnostic.labels[0].span;
        let line = source[..span.start as usize].matches('\n').count() + 1;
        let excerpt = source[span.start as usize..span.end as usize]
            .lines()
            .next()
            .unwrap_or("");
        let message = diagnostic
            .message
            .replace(&format!("{}/", dir.display()), "");
        writeln!(
            text,
            "{}:{line} `{excerpt}`\n    {message}",
            file.file_name().unwrap().to_string_lossy()
        )
        .unwrap();
    }
    snapshot(dir, "diagnostics", &text);
}

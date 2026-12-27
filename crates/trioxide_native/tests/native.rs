//! Snapshots of what `trioxide native` generates for `examples/http-server` and for the programs
//! in `tests/native/generated`, and of its errors for `tests/native/unsupported*`. The example's
//! own test and `tests/native/native.test.js` run binaries against Node.

use std::{
    collections::BTreeSet,
    fmt::Write as _,
    path::{Path, PathBuf},
    process::Command,
};

use trioxide::{Diagnostic, Environment, EnvironmentPreset, NativeProgram, Options, Project};
use trioxide_native::Runtime;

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
        "generators",
        "iterators",
        "decorators",
        "direct",
        "methods",
        "constructors",
        "proven-types",
        "structs",
        "extends",
        "numbers",
        "bigints",
        "list-methods",
        "built-ins",
        "callbacks",
        "passed",
        "nested",
        "spread",
        "shared-loops",
        "values",
        "unions",
        "mixed",
        "borrows",
        "parsed",
        "older-code",
        "shapes",
        "regexps",
        "infallible",
        "caught",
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
    assert_eq!(program.host, ["http1", "timers", "url"]);
    diagnostics(&dir, program.untyped_because);
}

/// Collections that hold objects of literals among any values know their own types, and the literals
/// stay structs. No output shows that either.
#[test]
fn collections_of_opened_literals() {
    let dir = repo().join("tests/native/fixtures/structs-opened-in-collections");
    let text = program_text(&compile(&dir.join("input.ts")).unwrap());
    for expected in [
        "struct Object {",
        "table: js::Table<js::Value, js::OptionalNumber>,",
        "table: js::Table<js::Value, ()>,",
    ] {
        assert!(text.contains(expected), "{expected}");
    }
}

/// Methods of values that a program declares as `Date` are called without looking for them, and
/// return Rust types. Output only shows that they are right.
#[test]
fn methods_of_dates() {
    let dir = repo().join("tests/native/fixtures/dates-typed");
    let text = program_text(&compile(&dir.join("input.ts")).unwrap());
    for expected in [
        "(js::Date::of(missing).get_full_year(\"missing.getFullYear\")?) * 2.0",
        "js::Date::of(&d).to_iso_string(\"d.toISOString\")?",
        "js::OwnDate::create(",
        "missing: &js::OwnDate",
    ] {
        assert!(text.contains(expected), "{expected}");
    }
}

/// Importing a module as `* as x`, `instanceof Function` and an `import()` of a known module leave
/// the types of what other modules pass to exported functions known.
#[test]
fn exports_read_from_namespaces() {
    let dir = repo().join("tests/native/fixtures/structs-in-namespaces");
    let text = program_text(&compile(&dir.join("input.ts")).unwrap());
    for expected in [
        "fn half_direct(side: i64)",
        "fn size_direct(it: &js::Small<",
    ] {
        assert!(text.contains(expected), "{expected}");
    }
}

/// Objects with a text are copied for each place that has them, unless a list moves them about, which
/// swaps them where they are. No output shows which are.
#[test]
fn objects_moved_in_lists() {
    let dir = repo().join("tests/native/fixtures/structs-moved-in-lists");
    let text = program_text(&compile(&dir.join("input.ts")).unwrap());
    let has = |kind: &str| text.contains(&format!("js::Elements<js::Nullable{kind}<"));
    assert!(has(""), "tasks are counted: {text}");
    assert!(has("Small"), "tokens are copied: {text}");
    assert_eq!(text.matches(".swap(").count(), 2, "both swap: {text}");
}

/// A list keeps its type if the classes of what it holds are no structs in the end, which no output
/// shows.
#[test]
fn lists_of_unused_instances() {
    let dir = repo().join("tests/native/fixtures/structs-lists-of-unused");
    let text = program_text(&compile(&dir.join("input.ts")).unwrap());
    assert!(text.contains("js::Elements<js::Value>"), "{text}");
}

/// What generators yield is of the types that the program shows, which no output does.
#[test]
fn yielded_instances() {
    let dir = repo().join("tests/native/fixtures/structs-yielded");
    let text = program_text(&compile(&dir.join("input.ts")).unwrap());
    for ty in [
        "js::Instance<Tree>",
        "js::Nullable<Tree>",
        "js::Instance<Tuple>",
    ] {
        let body = format!("js::LoopBody<{ty}>");
        assert!(text.contains(&body), "{body} is missing: {text}");
    }
}

/// Methods get their rest parameters as typed lists, which no output shows.
#[test]
fn rest_parameters_of_methods() {
    let dir = repo().join("tests/native/fixtures/structs-rest-parameters");
    let text = program_text(&compile(&dir.join("input.ts")).unwrap());
    for name in ["all", "children", "from", "held", "others", "shapes"] {
        let parameter = format!("{name}: &js::Instance<List");
        assert!(text.contains(&parameter), "{parameter} is missing: {text}");
    }
}

/// The functions of objects that factories make are Rust functions, and the objects hold what those
/// capture. No output shows that.
#[test]
fn functions_called_through_objects() {
    let dir = repo().join("tests/native/fixtures/structs-called-functions");
    let text = program_text(&compile(&dir.join("input.ts")).unwrap());
    for expected in [
        "last: ::std::cell::Cell<js::OptionalNumber>,",
        "fn object_describe(call: &js::Instance<Object>)",
        // The constant that holds the object is the object of the call.
        "let node = call;",
    ] {
        assert!(text.contains(expected), "{expected} is missing: {text}");
    }
}

/// Functions that use the constant that holds them are no reference cycle, which no output shows.
#[test]
fn functions_that_use_themselves() {
    let dir = repo().join("tests/native/fixtures/functions-own-name");
    let text = program_text(&compile(&dir.join("input.ts")).unwrap());
    for name in ["cancel", "generate", "tick"] {
        let own = format!("let itself_{name} = js::Value::from(call.function);");
        assert!(text.contains(&own), "{own} is missing: {text}");
        let binding = format!("let {name} = js::Binding::uninitialized();");
        assert!(!text.contains(&binding), "{name} has a binding: {text}");
    }
}

/// Closures stay structs where unknown functions go too, and so do options that lack a property,
/// which no output shows.
#[test]
fn functions_with_unknown_ones() {
    let dir = repo().join("tests/native/fixtures");
    let source = dir.join("structs-functions-foreign").join("input.ts");
    let text = program_text(&compile(&source).unwrap());
    for name in ["writer_child", "writer_later", "once", "counting"] {
        let is_converted = text
            .match_indices(&format!("{name}_direct("))
            .any(|(at, _)| {
                let call = text[at..].lines().take(3).collect::<String>();
                call.contains("::foreign(")
            });
        assert!(is_converted, "{name} takes any value: {text}");
    }
    // Only code that knows nothing of the class runs what passes them, and one of them is dropped.
    let source = dir.join("structs-functions-passed-on").join("input.ts");
    let text = program_text(&compile(&source).unwrap());
    for name in ["foot", "sheet_nested", "sheet_section"] {
        let (_, function) = text.split_once(&format!("fn {name}_direct(")).unwrap();
        let (parameters, _) = function.split_once('{').unwrap();
        assert!(
            parameters.contains("fn_: &impl Fn(&js::Instance<Sheet>)"),
            "{name} takes any function: {text}"
        );
    }
    let text = program_text(&compile(&dir.join("structs-options/input.ts")).unwrap());
    let constructor = "fn tree_new_2(argument_0: &js::Instance<";
    assert!(
        text.contains(constructor),
        "the options are any value: {text}"
    );
}

/// Bundlers make `var`s of all variables, and minifiers keep built-in functions and regular
/// expressions in variables. That hides no types, which no output shows.
#[test]
fn bundled_code() {
    let dir = repo().join("tests/native/fixtures");
    let source = |name: &str| dir.join(name).join("input.ts");
    let function = |name: &str, function: &str| {
        let text = program_text(&compile(&source(name)).unwrap());
        let start = format!("fn {function}_direct(");
        let (_, code) = text.split_once(&start).unwrap();
        code.split("\n}\n").next().unwrap().to_owned()
    };
    let code = function("functions-block-variables", "grouped");
    for generic in ["js::iterate(", "create_array_from_list"] {
        assert!(!code.contains(generic), "{generic} in {code}");
    }
    let code = function("functions-block-variables", "after");
    assert!(code.contains("let mut i = 0_i64;"), "{code}");
    let code = function("strings-held-patterns", "counted");
    assert!(!code.contains("js::iterate("), "{code}");
    let code = function("globals-direct-held", "asked");
    for direct in ["is_array(", "has_own_property(", "object_keys("] {
        assert!(code.contains(direct), "no {direct} in {code}");
    }
}

/// Functions that get the name of a property read it like any other, which no output shows.
#[test]
fn names_of_properties() {
    let dir = repo().join("tests/native/fixtures/structs-named-keys-typed");
    let text = program_text(&compile(&dir.join("input.ts")).unwrap());
    let (_, code) = text.split_once("fn main_direct").unwrap();
    assert!(code.contains(".city"), "{code}");
    assert!(!code.contains("js::get_element("), "{code}");
}

/// Helpers without types have a copy for each type they are used with, which no output shows.
#[test]
fn copies_of_untyped_functions() {
    let dir = repo().join("tests/native/fixtures/structs-untyped-copies");
    let text = program_text(&compile(&dir.join("input.ts")).unwrap());
    let copies = |name: &str| {
        let lines = text.lines().filter(|it| it.contains("fn "));
        lines.filter(|it| it.contains(name)).count()
    };
    for name in ["lasts_direct(", "chunk_direct(", "twice_direct("] {
        assert!(copies(name) > 1, "one {name} in {text}");
    }
}

/// Classes that extend `Map` and `Set` are structs, and those that extend `Array` leave others alone,
/// which no output shows.
#[test]
fn classes_that_extend_collections() {
    let dir = repo().join("tests/native/fixtures");
    let source = |name: &str| dir.join(name).join("input.ts");
    let text = program_text(&compile(&source("structs-extends-collections")).unwrap());
    let names = [
        "Counter",
        "DefaultMap",
        "Recent",
        "Tags",
        "Table",
        "Named",
        "Maybe",
        "Uniq",
        "Copy",
    ];
    for name in names {
        assert!(
            text.contains(&format!("struct {name} {{")),
            "{name} is no struct: {text}"
        );
    }
    let text = program_text(&compile(&source("structs-extends-collections-super")).unwrap());
    for name in ["M", "S", "Tree", "SelfMap"] {
        assert!(
            text.contains(&format!("struct {name} {{")),
            "{name} is no struct: {text}"
        );
    }
    let text = program_text(&compile(&source("structs-extends-array")).unwrap());
    for name in ["Stack", "Item", "Cart", "Vector"] {
        assert!(
            text.contains(&format!("struct {name} {{")),
            "{name} is no struct: {text}"
        );
    }
    let text = program_text(&compile(&source("arrays-extended")).unwrap());
    assert!(text.contains("struct List"), "no list is one: {text}");
}

/// Globals of the program's own leave classes structs, except for those that code mostly uses
/// without knowing them, which no output shows.
#[test]
fn classes_beside_untyped_code() {
    let dir = repo().join("tests/native/fixtures");
    for (name, class, is_struct) in [
        ("structs-own-globals", "Wide", true),
        ("structs-own-globals", "Point", true),
        ("structs-patched-globals", "Item", false),
        ("structs-destructured-getters", "Store", true),
        ("structs-mostly-foreign", "Known", true),
        ("structs-mostly-foreign", "Loose", false),
    ] {
        let text = program_text(&compile(&dir.join(name).join("input.ts")).unwrap());
        assert_eq!(
            text.contains(&format!("struct {class} {{")),
            is_struct,
            "{class} in {name}: {text}"
        );
    }
}

/// A module has its own copy of small functions that it only calls, so that lists it gives them
/// keep their types, which no output shows.
#[test]
fn copies_of_helpers() {
    let source = repo().join("tests/native/fixtures/helpers-imported/input.ts");
    let text = program_text(&compile(&source).unwrap());
    assert!(
        text.contains("let mut segments: js::Nullable<List"),
        "`last` makes a list any value: {text}"
    );
    assert!(
        text.contains("crate::utils::counted_direct("),
        "a function that uses variables of its module is copied: {text}"
    );
}

/// Generic classes and functions have a copy for each type they are used with, which no output
/// shows.
#[test]
fn copies_of_generic_classes() {
    let source = repo().join("tests/native/fixtures/structs-generics/input.ts");
    let text = program_text(&compile(&source).unwrap());
    for name in ["Queue", "Queue_2", "Queue_3", "Cell_2", "Point"] {
        assert!(
            text.contains(&format!("struct {name} {{")),
            "{name} is no struct: {text}"
        );
    }
}

/// Classes that functions make of the class they are given are structs too.
#[test]
fn mixins() {
    let source = repo().join("tests/native/fixtures/structs-mixins-typed/input.ts");
    let text = program_text(&compile(&source).unwrap());
    let start = text.find("struct Entity {").expect("Entity is a struct");
    let fields = &text[start..start + text[start..].find('}').unwrap()];
    for name in ["id", "name", "x", "y", "health"] {
        assert!(
            fields.contains(&format!(" {name}: ")),
            "no {name} in {fields}"
        );
    }
}

/// A result that is passed on as one of another type doesn't make both one struct.
#[test]
fn results_of_several_types() {
    let source = repo().join("tests/native/fixtures/structs-results/input.ts");
    let text = program_text(&compile(&source).unwrap());
    for name in ["Item", "Order"] {
        let field = format!("value: js::Nullable<{name}>");
        assert!(
            text.contains(&field),
            "no result has a typed {name}: {text}"
        );
    }
}

#[test]
fn methods_of_lists_keep_instances_typed() {
    let dir = repo().join("tests/native/fixtures");
    for (name, class) in [
        ("structs-list-methods", "M"),
        ("structs-list-loops", "M"),
        ("structs-list-methods-unusual", "P"),
        ("structs-given-functions", "Item"),
        ("structs-named-fields", "Named"),
        ("structs-join", "Money"),
        ("classes-as-keys", "Component"),
        ("classes-as-keys", "Message"),
        ("structs-grouped", "Player"),
        ("structs-grouped", "Record"),
        ("structs-reducers", "Record"),
        ("structs-static-rests", "Rect"),
        ("structs-one-or-many-typed", "Rule"),
        ("structs-one-or-many-typed", "Engine"),
    ] {
        let text = program_text(&compile(&dir.join(name).join("input.ts")).unwrap());
        let start = format!("struct {class} {{");
        assert!(
            text.contains(&start),
            "{class} is no struct in {name}: {text}"
        );
    }
}

#[test]
fn objects_that_do_not_escape() {
    let dir = repo().join("tests/native/generated");
    let program = compile(&dir.join("scalars.ts")).unwrap();
    snapshot(&dir, "scalars", &program_text(&program));
}

/// The types of a bundle's variables come from the files that its source map leads to.
#[test]
fn bundles_with_source_maps() {
    for name in [
        "declared-bundle",
        "declared-bundle-classes",
        "declared-bundle-dictionaries",
    ] {
        let dir = repo().join("tests/native/fixtures").join(name);
        let program = compile(&dir.join("input.ts")).unwrap();
        let mut modules = program.modules.iter();
        let (_, source) = modules.find(|it| it.0.contains("bundle")).unwrap();
        snapshot(&dir, "generated", source);
    }
}

/// Lists that functions get from others have as many fields as they have elements.
#[test]
fn lists_from_getters() {
    let dir = repo().join("tests/native/fixtures/lists-from-getters");
    let program = compile(&dir.join("input.ts")).unwrap();
    let mut modules = program.modules.iter();
    let (_, source) = modules.find(|it| it.0.contains("memo")).unwrap();
    snapshot(&dir, "generated", source);
}

/// Comparisons and loops that go through the names of an object's properties read its fields.
#[test]
fn objects_compared_by_key() {
    let dir = repo().join("tests/native/fixtures/objects-compared-by-key");
    let program = compile(&dir.join("input.ts")).unwrap();
    let mut modules = program.modules.iter();
    let (_, source) = modules.find(|it| it.0.contains("state")).unwrap();
    snapshot(&dir, "generated", source);
}

/// Numbers that become texts only to name properties stay numbers.
#[test]
fn names_from_numbers() {
    let dir = repo().join("tests/native/fixtures/names-from-numbers");
    let program = compile(&dir.join("input.ts")).unwrap();
    let mut modules = program.modules.iter();
    let (_, source) = modules.find(|it| it.0.contains("input")).unwrap();
    snapshot(&dir, "generated", source);
}

/// Functions of objects get the numbers of texts of the program.
#[test]
fn texts_given_to_functions() {
    let dir = repo().join("tests/native/fixtures/texts-given-to-functions");
    let program = compile(&dir.join("input.ts")).unwrap();
    let mut modules = program.modules.iter();
    let (_, source) = modules.find(|it| it.0.contains("input")).unwrap();
    snapshot(&dir, "generated", source);
}

/// Properties whose names the program chooses are fields of structs, if it only reads them.
#[test]
fn properties_by_name() {
    let dir = repo().join("tests/native/fixtures/properties-by-name");
    let program = compile(&dir.join("input.ts")).unwrap();
    let mut modules = program.modules.iter();
    let (_, source) = modules.find(|it| it.0.contains("input")).unwrap();
    snapshot(&dir, "generated", source);
}

#[test]
fn unsupported_programs() {
    let dir = repo().join("tests/native/unsupported-language");
    diagnostics(&dir, compile(&dir.join("input.ts")).unwrap_err());
}

/// Errors in a program's regular expressions.
#[test]
fn invalid_regular_expressions() {
    let dir = repo().join("tests/native/invalid-regexps");
    diagnostics(&dir, compile(&dir.join("input.ts")).unwrap_err());
}

/// What a program uses that its environment doesn't have.
#[test]
fn unavailable_apis() {
    let dir = repo().join("tests/native/unavailable");
    let options = Options {
        environment: Environment::Preset(EnvironmentPreset::Web),
        ..Options::default()
    };
    let mut found = compile_with(&dir.join("input.ts"), options.clone())
        .unwrap()
        .warnings;
    found.extend(compile_with(&dir.join("modules.ts"), options).unwrap_err());
    diagnostics(&dir, found);
}

/// A server is compiled with its types if its environment has all it uses.
#[test]
fn typed_servers_in_an_environment() {
    let entry = repo().join("examples/http-server/src/server.ts");
    let compile = |environment: &str| {
        let options = Options::from_json(&format!(r#"{{ "environment": {environment} }}"#));
        compile_with(&entry, options.unwrap())
    };
    let modules = r#""modules": { "node:http": true, "node:timers/promises": true }"#;
    let whole = compile(&format!(
        r#"{{ "extends": "web", "globals": {{ "Buffer": true, "process": true }}, {modules} }}"#
    ));
    assert_eq!(whole.unwrap().runtime, Runtime::Node);
    let without_process = compile(&format!(
        r#"{{ "extends": "web", "globals": {{ "Buffer": true }}, {modules} }}"#
    ))
    .unwrap();
    assert_eq!(without_process.runtime, Runtime::Ecma);
    assert_eq!(without_process.warnings.len(), 1);
    assert!(compile(r#""web""#).is_err());
}

/// A name in the configuration that stands for nothing is likely a mistake.
#[test]
fn unknown_names_in_an_environment() {
    let options = Options::from_json(
        r#"{ "environment": { "globals": { "bufer": true }, "modules": { "node:htpp": false } } }"#,
    );
    let entry = repo().join("tests/native/unavailable/input.ts");
    let errors = compile_with(&entry, options.unwrap()).unwrap_err();
    let messages: Vec<&str> = errors.iter().map(|error| &*error.message).collect();
    assert_eq!(
        messages,
        [
            "\"environment\" names the module \"node:htpp\", which trioxide doesn't have",
            "\"environment\" names the global \"bufer\", which trioxide doesn't have",
        ]
    );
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

/// What requests to a server share, which decides whether several threads can answer them.
#[test]
fn shared_state() {
    let dir = repo().join("tests/native/shared");
    let compile = |name: &str| compile(&dir.join(name)).unwrap();
    let independent = compile("independent.ts");
    assert!(independent.is_independent(), "{:?}", independent.shared);
    // Each call's arguments are on lines of their own.
    let starts = |program: &NativeProgram, start: &str| {
        let words: Vec<&str> = program.main.split_whitespace().collect();
        words.join(" ").contains(start)
    };
    assert!(starts(&independent, "node::run_replicas( 0, "));
    let options = Options::from_json(r#"{ "serverThreads": 1 }"#).unwrap();
    let on_one = compile_with(&dir.join("independent.ts"), options).unwrap();
    assert!(starts(&on_one, "node::run_replicas( 1, "));
    let typed = compile("typed.ts");
    assert!(starts(&typed, "node::run("));
    assert_eq!(typed.runtime, Runtime::Node);
    let translated = compile("translated.ts");
    assert_eq!(translated.runtime, Runtime::Ecma);
    assert!(!translated.is_independent());
    diagnostics(&dir, [typed.shared, translated.shared].concat());
}

/// Trioxide and the programs it makes should be built with the Rust toolchain alone: no other
/// crate may compile C or look for a library of the system.
#[test]
fn no_dependency_needs_a_c_compiler() {
    const BUILDERS: [&str; 6] = ["bindgen", "cc", "cmake", "nasm-rs", "pkg-config", "vcpkg"];
    // The cryptography of HTTPS, until one in Rust is mature.
    const RING: &str = "ring";
    // It has C too, but doesn't compile it with this feature.
    const AEGIS: (&str, &str) = ("aegis", "pure-rust");
    // Only the operating system Haiku needs it, which Trioxide has no builds for.
    const HAIKU: &str = "iana-time-zone-haiku";
    // The lock file isn't enough: it also names optional crates that no feature turns on.
    let output = Command::new(env!("CARGO"))
        .args(["tree", "--locked", "--workspace", "--all-features"])
        .args([
            "--target=all",
            "--edges=normal,build,dev",
            "--prefix=depth",
            "--format= {p} {f}",
        ])
        .current_dir(repo())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let tree = String::from_utf8(output.stdout).unwrap();
    let mut path: Vec<&str> = Vec::new();
    let mut users = BTreeSet::new();
    for line in tree.lines() {
        let mut words = line.split_whitespace();
        let (Some(depth), Some(name)) = (words.next(), words.next()) else {
            continue;
        };
        path.truncate(depth.parse().unwrap());
        if name == AEGIS.0 {
            assert!(line.contains(AEGIS.1), "aegis compiles C: {line}");
        }
        if BUILDERS.contains(&name) {
            users.extend(path.last());
        }
        path.push(name);
    }
    users.retain(|name| ![RING, AEGIS.0, HAIKU].contains(name));
    assert!(users.is_empty(), "these crates build C: {users:?}");
}

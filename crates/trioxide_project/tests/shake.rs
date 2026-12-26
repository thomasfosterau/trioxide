//! What `ModuleGraph::leave_out_unreached` leaves of packages.

use std::path::Path;

use trioxide_project::{GraphOptions, ModuleGraph};

fn write(root: &Path, files: &[(&str, &str)]) {
    for (name, source) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, source).unwrap();
    }
}

/// What is left of each file, without the spaces that replace the rest.
fn left(files: &[(&str, &str)]) -> impl Fn(&str) -> String {
    let directory = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(directory.path()).unwrap();
    write(&root, files);
    let mut graph = ModuleGraph::new(GraphOptions {
        root: root.clone(),
        tsconfig: None,
    });
    graph.include_packages();
    graph.add_entries(&[root.join("main.js")]).unwrap();
    graph.leave_out_unreached();
    let sources: Vec<(String, String)> = graph
        .modules()
        .iter()
        .map(|module| {
            let path = module.path.strip_prefix(&root).unwrap();
            let words: Vec<&str> = module.source.split_whitespace().collect();
            (path.to_string_lossy().into_owned(), words.join(" "))
        })
        .collect();
    move |name| {
        let source = sources.iter().find(|(path, _)| path.ends_with(name));
        source.map_or_else(|| "not loaded".to_owned(), |(_, source)| source.clone())
    }
}

const PURE: (&str, &str) = (
    "node_modules/p/package.json",
    r#"{ "type": "module", "main": "index.js", "sideEffects": ["./setup.js"] }"#,
);

#[test]
fn only_reached_exports_stay() {
    let left = left(&[
        PURE,
        ("main.js", "import { A } from 'p'; A.used();"),
        (
            "node_modules/p/index.js",
            "export * as A from './a.js'; export * as B from './b.js'; export * from './c.js';",
        ),
        (
            "node_modules/p/a.js",
            "import { help, other } from './help.js'; import * as B from './b.js';\n\
             export const used = () => help(); export const unused = () => B.b + other;\n\
             console.log('runs');",
        ),
        ("node_modules/p/b.js", "export const b = 1;"),
        ("node_modules/p/c.js", "export const c = 1;"),
        (
            "node_modules/p/help.js",
            "function help() {} function other() {} export { help, other };",
        ),
    ]);
    assert_eq!(left("index.js"), "export * as A from './a.js';");
    assert_eq!(
        left("a.js"),
        "import{help} from'./help.js'; export const used = () => help(); console.log('runs');"
    );
    assert_eq!(left("b.js"), "");
    assert_eq!(left("help.js"), "function help() {} export{help}");
}

#[test]
fn a_namespace_used_as_a_value_stays_whole() {
    let left = left(&[
        PURE,
        (
            "main.js",
            "import { A } from 'p'; console.log(Object.keys(A));",
        ),
        ("node_modules/p/index.js", "export * as A from './a.js';"),
        (
            "node_modules/p/a.js",
            "export const one = 1; const two = 2; export { two }; const three = 3; export * from './b.js';",
        ),
        (
            "node_modules/p/b.js",
            "export default 0; export function four() {}",
        ),
    ]);
    assert_eq!(
        left("a.js"),
        "export const one = 1; const two = 2; export { two }; export * from './b.js';"
    );
    assert_eq!(left("b.js"), "export default 0; export function four() {}");
}

#[test]
fn side_effects_stay() {
    let left = left(&[
        PURE,
        ("main.js", "import { a } from 'p'; import 'q'; a();"),
        (
            "node_modules/p/index.js",
            "import './setup.js'; import './pure.js'; import { gone } from './setup.js';\n\
             export function a() {} export const b = /* @__PURE__ */ make(gone);\n\
             export const c = make(); function make() {}\n\
             function F() {} F.prototype = { x: 1 }; a.prototype = { y: 1 };",
        ),
        (
            "node_modules/p/setup.js",
            "globalThis.ready = true; export const gone = 1;",
        ),
        ("node_modules/p/pure.js", "globalThis.not = true;"),
        (
            "node_modules/q/package.json",
            r#"{ "type": "module", "main": "q.js" }"#,
        ),
        (
            "node_modules/q/q.js",
            "import { r } from './r.js'; const own = r.x;",
        ),
        (
            "node_modules/q/r.js",
            "globalThis.q = 1; export const r = {};",
        ),
    ]);
    assert_eq!(
        left("index.js"),
        "import './setup.js'; import{} from'./setup.js'; export function a() {} export const c = make(); \
         function make() {} a.prototype = { y: 1 };"
    );
    assert_eq!(left("setup.js"), "globalThis.ready = true;");
    assert_eq!(left("pure.js"), "");
    // Reading a property of what isn't known may run a getter.
    assert_eq!(left("q.js"), "import { r } from './r.js'; const own = r.x;");
}

#[test]
fn modules_in_a_cycle_keep_their_order() {
    // Before: d, c, b, a. Without b, which nothing needs, it would be c, d, a.
    let left = left(&[
        PURE,
        ("main.js", "import { a } from 'p'; a();"),
        (
            "node_modules/p/index.js",
            "import { b } from './b.js'; import { c } from './c.js'; export const a = () => c();",
        ),
        (
            "node_modules/p/b.js",
            "import { c } from './c.js'; import { d } from './d.js'; export const b = [c, d];",
        ),
        (
            "node_modules/p/c.js",
            "import { d } from './d.js'; export const c = () => d;",
        ),
        (
            "node_modules/p/d.js",
            "import { c } from './c.js'; export const d = () => c;",
        ),
    ]);
    assert_eq!(
        left("index.js"),
        "import { c } from './c.js'; export const a = () => c();"
    );
    assert_eq!(left("b.js"), "");
}

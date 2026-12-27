//! The tsrs oracle's queries, span matching, diagnostics and program lifecycle.

#![cfg(feature = "tsrs")]

use std::path::{Path, PathBuf};

use trioxide_common::{ModuleId, NodeId, NodeRef, Severity, Span};
use trioxide_types::{
    BuiltInClass, Declaration, DeclaredPart, DeclaredType, Interval, NumberType, OracleInput,
    RebuildPolicy, Shape, Signature, Sorts, SourceText, TsrsOracle, Type, TypeOracle,
    TypedArrayKind, Written,
};

const ROOT: &str = "/__trioxide_tests__/project";

/// An oracle over in-memory modules `(file name, source)`, rooted at a directory that does
/// not exist on disk.
struct Fixture {
    oracle: TsrsOracle,
    files: Vec<(PathBuf, String)>,
}

impl Fixture {
    fn new(files: &[(&str, &str)]) -> Self {
        Self::with(files, RebuildPolicy::default(), false, None)
    }

    fn with(
        files: &[(&str, &str)],
        policy: RebuildPolicy,
        check: bool,
        tsconfig: Option<&Path>,
    ) -> Self {
        let files: Vec<(PathBuf, String)> = files
            .iter()
            .map(|(name, source)| (Path::new(ROOT).join(name), (*source).to_string()))
            .collect();
        let mut oracle = TsrsOracle::new(policy);
        let root = tsconfig.map_or_else(
            || PathBuf::from(ROOT),
            |path| path.parent().unwrap().to_path_buf(),
        );
        let modules: Vec<SourceText<'_>> = files
            .iter()
            .enumerate()
            .map(|(index, (path, source))| SourceText {
                module: module(index),
                path,
                source,
            })
            .collect();
        let diagnostics = oracle.load(&OracleInput {
            root: &root,
            tsconfig,
            modules: &modules,
            check,
            check_js: false,
        });
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        Self { oracle, files }
    }

    /// The span of the `nth` (0-based) occurrence of `needle` in file `index`.
    fn span(&self, index: usize, needle: &str, nth: usize) -> Span {
        let source = &self.files[index].1;
        let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let word = needle.starts_with(ident) && needle.ends_with(ident);
        let start = source
            .match_indices(needle)
            .filter(|&(at, _)| {
                !word
                    || (!source[..at].ends_with(ident)
                        && !source[at + needle.len()..].starts_with(ident))
            })
            .nth(nth)
            .unwrap_or_else(|| panic!("`{needle}` #{nth} not in file {index}"))
            .0;
        let start = u32::try_from(start).unwrap();
        Span::new(start, start + u32::try_from(needle.len()).unwrap())
    }

    fn type_of(&mut self, needle: &str, nth: usize) -> Option<Type> {
        let span = self.span(0, needle, nth);
        self.oracle.type_at(module(0), span)
    }

    fn update(&mut self, index: usize, source: &str) {
        self.files[index].1 = source.to_string();
        self.oracle.update(SourceText {
            module: module(index),
            path: &self.files[index].0,
            source,
        });
    }
}

fn module(index: usize) -> ModuleId {
    ModuleId::new(u32::try_from(index).unwrap())
}

fn number_constant(value: f64) -> Type {
    Type::Number(NumberType::constant(value))
}

#[test]
fn primitives_literals_and_unions() {
    let mut f = Fixture::new(&[(
        "main.ts",
        "const one = 1;\nlet n = 2;\nconst s = `a${n}`;\nconst b = n > 1;\nconst big = 10n;\n\
         declare const maybe: number | undefined;\nconst u = maybe;\nconst a: any = 1;\n\
         declare function v(): void;\nconst r = v();\nconst small: 1 | 2 | 3 = 2;\nconst x = null;\n",
    )]);
    assert_eq!(f.type_of("one", 0), Some(number_constant(1.0)));
    assert_eq!(f.type_of("n", 0), Some(Type::NUMBER));
    assert_eq!(f.type_of("s", 0), Some(Type::String));
    assert_eq!(f.type_of("b", 0), Some(Type::Boolean));
    assert_eq!(f.type_of("big", 0), Some(Type::BigInt));
    assert_eq!(
        f.type_of("u", 0),
        Some(Type::Union(std::sync::Arc::from([
            Type::Undefined,
            Type::NUMBER
        ])))
    );
    // `any` and `void` say nothing about the value.
    assert_eq!(f.type_of("a", 0), Some(Type::Unknown));
    assert_eq!(f.type_of("r", 0), Some(Type::Unknown));
    assert_eq!(
        f.type_of("small", 0),
        Some(Type::Number(NumberType {
            range: Interval::new(1.0, 3.0),
            int: true,
            non_nan: true,
            non_neg_zero: true,
        }))
    );
    assert_eq!(f.type_of("x", 0), Some(Type::Null));
    let flags = f
        .oracle
        .type_flags_at(module(0), f.span(0, "a", 0))
        .unwrap();
    assert!(flags.any);
    let flags = f
        .oracle
        .type_flags_at(module(0), f.span(0, "u", 0))
        .unwrap();
    assert!(flags.nullable && !flags.any);
}

#[test]
fn arrays_tuples_typed_arrays_and_objects() {
    let mut f = Fixture::new(&[(
        "main.ts",
        "const xs = [1, 2, 3];\ndeclare const ro: readonly string[];\n\
         const pair: [number, string] = [1, 'a'];\ndeclare const opt: [number, string?];\n\
         const fa = new Float64Array(4);\nconst u8 = new Uint8ClampedArray(2);\n\
         const p = { x: 1, y: 'b' };\nconst at = new Date();\ndeclare const m: Map<string, number>;\n\
         declare const rec: Record<string, number>;\n",
    )]);
    assert_eq!(
        f.type_of("xs", 0),
        Some(Type::Array(std::sync::Arc::new(Type::NUMBER)))
    );
    assert_eq!(
        f.type_of("ro", 0),
        Some(Type::Array(std::sync::Arc::new(Type::String)))
    );
    assert_eq!(
        f.type_of("pair", 0),
        Some(Type::Tuple(std::sync::Arc::from([
            Type::NUMBER,
            Type::String
        ])))
    );
    assert_eq!(
        f.type_of("opt", 0),
        Some(Type::Array(std::sync::Arc::new(Type::Union(
            std::sync::Arc::from([Type::Undefined, Type::NUMBER, Type::String,])
        ))))
    );
    assert_eq!(
        f.type_of("fa", 0),
        Some(Type::TypedArray(TypedArrayKind::Float64))
    );
    assert_eq!(
        f.type_of("u8", 0),
        Some(Type::TypedArray(TypedArrayKind::Uint8Clamped))
    );
    assert_eq!(f.type_of("at", 0), Some(Type::BuiltIn(BuiltInClass::Date)));
    assert_eq!(
        f.type_of("p", 0),
        Some(Type::Object(std::sync::Arc::new(Shape {
            properties: vec![("x".into(), Type::NUMBER), ("y".into(), Type::String)],
            exact: false,
        })))
    );
    // Library classes and index signatures have no faithful trioxide type.
    assert_eq!(f.type_of("m", 0), Some(Type::Unknown));
    assert_eq!(f.type_of("rec", 0), Some(Type::Unknown));
}

#[test]
fn classes_and_functions_name_registered_declarations() {
    let source = "class Point { constructor(public x: number) {} }\nconst p = new Point(1);\n\
                  function twice(n: number): number { return n * 2; }\nconst t = twice;\n\
                  class Other {}\nconst o = new Other();\n";
    let mut f = Fixture::new(&[("main.ts", source)]);
    let point = NodeId::from_usize(7);
    let twice = NodeId::from_usize(9);
    let class_name = f.span(0, "Point", 0);
    let function_name = f.span(0, "twice", 0);
    f.oracle
        .register_declarations(module(0), &[(class_name, point), (function_name, twice)]);
    assert_eq!(
        f.type_of("p", 0),
        Some(Type::Instance(NodeRef {
            module: module(0),
            node: point,
        }))
    );
    assert_eq!(
        f.type_of("t", 0),
        Some(Type::Function(
            std::sync::Arc::new(Signature {
                params: vec![Type::NUMBER],
                rest: false,
                ret: Type::NUMBER,
            }),
            Some(NodeRef {
                module: module(0),
                node: twice,
            })
        ))
    );
    // Not registered: the oracle can't name it, so it says nothing.
    assert_eq!(f.type_of("o", 0), Some(Type::Unknown));
}

#[test]
fn spans_through_parentheses_exports_and_jsdoc() {
    let source = "/** Doc. */\nexport function f(a: number) {\n  return ((a + 1));\n}\n\
                  export const g = (/* c */ a: number) => a;\n";
    let mut f = Fixture::new(&[("main.ts", source)]);
    let m = module(0);
    // Every parenthesisation level is its own node.
    for needle in ["a + 1", "(a + 1)", "((a + 1))"] {
        assert_eq!(f.type_of(needle, 0), Some(Type::NUMBER), "{needle}");
    }
    // oxc's declaration starts after `export`; tsrs's includes it.
    let declaration = Span::new(f.span(0, "function", 0).start, f.span(0, "}", 0).end);
    assert!(f.oracle.matches_node(m, declaration));
    // Spans that start inside trivia, or cover no single node, match nothing.
    assert!(!f.oracle.matches_node(m, f.span(0, "Doc", 0)));
    assert!(!f.oracle.matches_node(m, f.span(0, "f(a", 0)));
    assert_eq!(f.oracle.type_at(m, f.span(0, "c */", 0)), None);
}

#[test]
fn jsdoc_types_in_javascript() {
    let source = "/** @type {number} */\nlet count = JSON.parse('1');\n/** @param {string} s */\nfunction up(s) { return s; }\n";
    let mut f = Fixture::new(&[("main.js", source)]);
    assert_eq!(f.type_of("count", 0), Some(Type::NUMBER));
    let s = f.span(0, "s", 2);
    assert_eq!(f.oracle.type_at(module(0), s), Some(Type::String));
    // The JSDoc type itself is not an oxc node.
    assert!(!f.oracle.matches_node(module(0), f.span(0, "number", 0)));
}

#[test]
fn declarations_symbols_and_signatures() {
    let mut f = Fixture::new(&[
        (
            "main.ts",
            "import { over, value } from './lib.js';\nexport const a = over('s');\nexport const b = over(1);\n\
             let v: string | number = value;\nif (typeof v === 'string') { v; }\n",
        ),
        (
            "lib.ts",
            "export function over(x: string): string;\nexport function over(x: number): number;\n\
             export function over(x: unknown) { return x; }\nexport const value: string | number = 1;\n",
        ),
    ]);
    let m = module(0);
    let call = f.span(0, "over('s')", 0);
    assert_eq!(
        f.oracle.resolved_signature(m, call),
        Some(Signature {
            params: vec![Type::String],
            rest: false,
            ret: Type::String,
        })
    );
    assert_eq!(
        f.oracle.type_at(m, f.span(0, "over(1)", 0)),
        Some(Type::NUMBER)
    );
    // Imports resolve to the exporting module's declaration name.
    let lib_value = f.span(1, "value", 0);
    assert_eq!(
        f.oracle.declaration_of(m, f.span(0, "value", 1)),
        Some((module(1), lib_value))
    );
    // Flow narrowing applies to the expression, not to the symbol.
    let narrowed = f.span(0, "v;", 0);
    let narrowed = Span::new(narrowed.start, narrowed.start + 1);
    assert_eq!(f.oracle.type_at(m, narrowed), Some(Type::String));
    assert_eq!(
        f.oracle.symbol_type_at(m, narrowed),
        Some(Type::Union(std::sync::Arc::from([
            Type::NUMBER,
            Type::String
        ])))
    );
    assert_eq!(
        f.oracle
            .type_string_at(m, f.span(0, "over('s')", 0))
            .as_deref(),
        Some("string")
    );
}

#[test]
fn check_reports_typescript_errors() {
    let source = "const n: number = 'no';\nexport {};\n";
    let mut f = Fixture::with(&[("main.ts", source)], RebuildPolicy::default(), true, None);
    let diagnostics = f.oracle.diagnostics(module(0));
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let error = &diagnostics[0];
    assert_eq!(error.severity, Severity::Error);
    assert_eq!(error.code.as_deref(), Some("TS2322"));
    assert!(
        error.message.contains("not assignable"),
        "{}",
        error.message
    );
    assert_eq!(error.labels[0].span, f.span(0, "n", 0));
    assert_eq!(error.file.as_deref(), Some(f.files[0].0.as_path()));

    // Without `check`, nothing is reported.
    let mut quiet = Fixture::new(&[("main.ts", source)]);
    assert_eq!(quiet.oracle.diagnostics(module(0)), Vec::new());
}

#[test]
fn reads_the_projects_tsconfig() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    let tsconfig = dir.join("tsconfig.json");
    std::fs::write(
        &tsconfig,
        r#"{ "compilerOptions": { "strict": false, "noEmit": true }, "include": [] }"#,
    )
    .unwrap();
    let source = "let x: number = null;\nexport {};\n";
    let path = dir.join("main.ts");
    let mut oracle = TsrsOracle::default();
    let diagnostics = oracle.load(&OracleInput {
        root: &dir,
        tsconfig: Some(&tsconfig),
        modules: &[SourceText {
            module: module(0),
            path: &path,
            source,
        }],
        check: true,
        check_js: false,
    });
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // Without strictNullChecks, assigning null is fine.
    assert_eq!(oracle.diagnostics(module(0)), Vec::new());
}

#[test]
fn updates_are_incremental_until_the_policy_says_rebuild() {
    let policy = RebuildPolicy {
        max_updates: 2,
        max_resident_bytes: None,
    };
    let mut f = Fixture::with(
        &[
            ("main.ts", "export const x = 1;\n"),
            ("other.ts", "export const y = 'a';\n"),
        ],
        policy,
        false,
        None,
    );
    assert_eq!(f.type_of("x", 0), Some(number_constant(1.0)));
    for (round, value) in [("1", "'s'"), ("2", "true"), ("3", "[1]")] {
        f.update(0, &format!("export const x = {value};\n"));
        let expected = match round {
            "1" => Type::String,
            "2" => Type::Boolean,
            _ => Type::Array(std::sync::Arc::new(Type::NUMBER)),
        };
        assert_eq!(f.type_of("x", 0), Some(expected), "round {round}");
    }
    let stats = f.oracle.program_stats();
    assert_eq!(stats.updates, 2, "{stats:?}");
    assert_eq!(stats.full_builds, 2, "{stats:?}");
    assert_eq!(stats.panics, 0);
    // The untouched module still answers.
    let y = f.span(1, "y", 0);
    assert_eq!(f.oracle.type_at(module(1), y), Some(Type::String));
}

#[test]
fn unknown_modules_and_spans_answer_none() {
    let mut f = Fixture::new(&[("main.ts", "const a = 1;\n")]);
    assert_eq!(f.oracle.type_at(module(9), Span::new(0, 1)), None);
    assert_eq!(f.oracle.type_at(module(0), Span::new(0, 100)), None);
    assert_eq!(f.oracle.declaration_of(module(0), Span::new(0, 5)), None);
    let stats = f.oracle.span_stats();
    assert_eq!(stats.matched, 0);
    assert_eq!(stats.unmatched, 2);
}

#[test]
fn the_shared_view_answers_like_the_oracle_from_many_threads() {
    let files: Vec<(String, String)> = (0..12)
        .map(|index| {
            (
                format!("m{index}.ts"),
                format!(
                    "export class C{index} {{ x = {index}; }}\n\
                     export const c = new C{index}();\n\
                     export const n = c.x + {index};\n\
                     export const xs = [c.x, n];\n\
                     export function f(v: number): string {{ return String(v + n); }}\n\
                     export const s = f(n);\n"
                ),
            )
        })
        .collect();
    let named: Vec<(&str, &str)> = files
        .iter()
        .map(|(name, source)| (name.as_str(), source.as_str()))
        .collect();
    let mut f = Fixture::new(&named);
    let mut queries = Vec::new();
    for index in 0..files.len() {
        let class = f.span(index, &format!("C{index}"), 0);
        f.oracle
            .register_declarations(module(index), &[(class, NodeId::from_usize(index))]);
        for needle in ["c", "n", "xs", "f", "s", "c.x"] {
            queries.push((module(index), f.span(index, needle, 0)));
        }
    }
    let expected: Vec<Option<Type>> = queries
        .iter()
        .map(|&(module, span)| f.oracle.type_at(module, span))
        .collect();
    assert!(expected.iter().all(Option::is_some));
    let shared = f
        .oracle
        .shared()
        .expect("tsrs answers from several threads");
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|offset| {
                let queries = &queries;
                scope.spawn(move || {
                    // Each thread walks the queries in a different order.
                    (0..queries.len())
                        .map(|step| (step * 5 + offset) % queries.len())
                        .map(|at| (at, shared.type_at(queries[at].0, queries[at].1)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for handle in handles {
            for (at, answer) in handle.join().unwrap() {
                assert_eq!(answer, expected[at], "query {at}");
            }
        }
    });
    // Workers with a checker each: every worker answers every query the same way.
    assert!(shared.workers() >= 1);
    let answers = std::sync::Mutex::new(Vec::new());
    shared.run_workers(&|worker, checker| {
        for (at, &(module, span)) in queries.iter().enumerate() {
            let answer = checker.type_at(module, span);
            answers.lock().unwrap().push((worker, at, answer));
        }
    });
    let answers = answers.into_inner().unwrap();
    assert_eq!(answers.len(), queries.len() * shared.workers());
    for (worker, at, answer) in answers {
        assert_eq!(answer, expected[at], "worker {worker}, query {at}");
    }
}

#[test]
fn declarations_of_annotations() {
    let mut fixture = Fixture::new(&[(
        "a.ts",
        "export interface Point { x: number; tree?: Tree | string }\n\
         interface Tree { next: Tree[] | null }\n\
         export let one: Point;\n\
         export let more: Point[];\n\
         export let mixed: false | true[];\n",
    )]);
    let ty = |rest, parts: &[usize]| DeclaredType {
        rest,
        only: None,
        parts: parts.to_vec(),
    };
    let object = |properties: Vec<(&str, DeclaredType)>| {
        let own = |(name, ty): (&str, _)| (name.to_owned(), ty);
        DeclaredPart::Object(properties.into_iter().map(own).collect())
    };
    // The name of a type has the same place in the text as the type.
    let span = fixture.span(0, "Point", 1);
    let one = fixture.oracle.declaration_at(module(0), span);
    let text = Type::union([Type::String, Type::Undefined]);
    let expected = Declaration {
        ty: ty(Type::Never, &[0]),
        parts: vec![
            object(vec![("x", ty(Type::NUMBER, &[])), ("tree", ty(text, &[1]))]),
            object(vec![("next", ty(Type::Null, &[2]))]),
            DeclaredPart::Array(ty(Type::Never, &[1])),
        ],
    };
    assert_eq!(one, Some(expected));
    let span = fixture.span(0, "Point[]", 0);
    let more = fixture.oracle.declaration_at(module(0), span).unwrap();
    assert_eq!(more.parts[0], DeclaredPart::Array(ty(Type::Never, &[1])));
    let span = fixture.span(0, "false | true[]", 0);
    let mixed = fixture.oracle.declaration_at(module(0), span).unwrap();
    assert_eq!((mixed.ty.rest, mixed.ty.only), (Type::Boolean, Some(false)));
}

#[test]
fn declarations_without_an_end() {
    let mut fixture = Fixture::new(&[(
        "a.ts",
        "interface Deep<T> { value: T; next: Deep<T[]> }\n\
         export let deep: Deep<number>;\n",
    )]);
    let span = fixture.span(0, "Deep<number>", 0);
    assert_eq!(fixture.oracle.declaration_at(module(0), span), None);
}

#[test]
fn what_an_assignment_with_a_calculated_name_can_reach() {
    let mut f = Fixture::new(&[(
        "main.ts",
        "interface Info { id: number; tags: string[] }\n\
         interface State { count: number; info: Info; open?: boolean }\n\
         type Paths<T> = keyof T & string;\n\
         class Form<T> {\n\
         \x20 infos = {} as Record<Paths<T>, Info>;\n\
         \x20 maybe: Partial<Record<Paths<T>, Info | null>> = {};\n\
         \x20 set(field: Paths<T>, info: Info) { this.infos[field] = info; this.maybe[field] = info; }\n\
         }\n\
         declare const text: string, state: State, any: any, list: Info[], at: number;\n\
         declare const texts: { [name: string]: string | undefined };\n\
         declare const mixed: Record<string, number | (() => void)>;\n\
         declare const unknown: Record<string, unknown>, both: { [name: string]: number; a: 1 };\n\
         declare const key: 'count' | 'open', path: keyof State;\n\
         declare const lost: Partial<Record<Paths<Info>, boolean>>, gone: Record<string, number>;\n\
         lost[text as never] = true; delete gone[text as never];\n\
         declare const branded: Record<string, { id: 1 } & string>;\n\
         texts[text] = 'a'; mixed[text] = 1; unknown[text] = 1; any[text] = 1; both[text] = 1;\n\
         state[key] = undefined as never; state[path] = undefined as never; list[at] = state.info;\n\
         branded[text] = undefined as never;\n\
         function put<K extends keyof State>(name: K, value: State[K]) { state[name] = value; }\n",
    )]);
    let mut written = |text: &str| {
        let span = f.span(0, text, 0);
        f.oracle.written_at(module(0), span)
    };
    let named = |names: &[&str]| {
        Some(Written::Named(
            names.iter().map(|it| (*it).to_owned()).collect(),
        ))
    };
    let of = |sorts| Some(Written::Dictionary(sorts));
    assert_eq!(written("this.infos[field]"), of(Sorts::OBJECTS));
    assert_eq!(written("this.maybe[field]"), of(Sorts::OBJECTS));
    assert_eq!(written("texts[text]"), of(Sorts::STRINGS));
    assert_eq!(
        written("mixed[text]"),
        of(Sorts::NUMBERS.join(Sorts::OBJECTS))
    );
    assert_eq!(written("gone[text as never]"), of(Sorts::NUMBERS));
    assert_eq!(written("lost[text as never]"), None);
    assert_eq!(written("branded[text]"), of(Sorts::STRINGS));
    assert_eq!(written("unknown[text]"), None);
    assert_eq!(written("any[text]"), None);
    assert_eq!(written("both[text]"), None);
    assert_eq!(written("state[key]"), named(&["count", "open"]));
    assert_eq!(written("state[path]"), named(&["count", "info", "open"]));
    assert_eq!(written("state[name]"), named(&["count", "info", "open"]));
    assert_eq!(written("list[at]"), Some(Written::Numbered));
}

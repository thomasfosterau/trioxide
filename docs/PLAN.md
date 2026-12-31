# Trioxide implementation plan

Trioxide is a TypeScript-aware optimising compiler built on the oxc toolchain. It takes a
TypeScript project and, per function, either emits **optimised, readable JavaScript** or
transpiles it to **Rust and compiles that to WebAssembly**, wiring the two together with
generated glue. It ships as a **standalone binary** and as a **Vite plugin**.

It is not a minifier. Output stays readable (names, structure and comments preserved where
possible); size reduction is left to the bundler's minifier. The optimisations it shares with
minifiers (constant folding, DCE) are there to enable the ones that matter for speed.

---

## 1. Design decisions

These shape everything else. All of them are agreed.

| # | Decision | Choice |
|---|----------|--------|
| D1 | **How far to trust TS types** | TS types are unsound (`any`, `as`, bivariance, unchecked indexing), even when the checker computes them correctly. Every fact has a trust level: `Proven` (from literals, flow, or a TS type with no unsound construct feeding it), `Declared` (a TS type that rests on an annotation, cast, `any` or an open-world boundary), or `Unknown`. By default, passes that change semantics when wrong need `Proven`. `trustTypes: true` lets `Declared` count as proof. |
| D2 | **World assumption** | `app` mode (closed world: the whole module graph is visible and exports are only used internally, as in a Vite app build — except the entry modules' exports and what they re-export, which the host calls) vs `library` mode (open world: exported signatures are `Declared` at best). Vite builds default to `app`; the CLI defaults to `library` unless entries are given. |
| D3 | **Type checking via tsrs** | [tsrs](https://github.com/oxc-project/tsrs) (the oxc project's Rust port of the TypeScript 7 checker) is embedded in-process as the source of TS types: types at locations, symbols, resolved signatures, flags. It sits behind the `trioxide_types` adapter crate so its API never leaks. Trioxide does not reimplement TS inference; its own analysis adds only what tsrs lacks (ranges, integer-ness, effects, escape, shapes). Reporting TS errors is opt-in (`check: true`). tsrs is behind a default-on Cargo feature. |
| D4 | **Partition granularity** | Per function, grouped into **WASM islands**: connected clusters of eligible functions in the call graph. One island becomes one Rust crate and one `.wasm` module. |
| D5 | **Every island keeps a JS fallback** | The optimised-JS version of each island function is always produced. It is used in dev mode, when the Rust toolchain is missing (with a warning), and as the oracle for differential tests. |
| D6 | **Rust toolchain at build time** | Compiling islands shells out to `cargo build --target wasm32-unknown-unknown --release`, with outputs cached by content hash. Users need `rustup` + the wasm32 target. The Rust IR stays backend-agnostic so a direct `wasm-encoder` backend (no toolchain) could be added later; that is not v1 work. |
| D7 | **Own JS↔WASM ABI, not wasm-bindgen** | The compilable subset is narrow (numbers, booleans, typed arrays, number arrays, plain-data structs). A small generated glue layer costs less and avoids pinning `wasm-bindgen-cli` versions. `wasm-opt` runs if it is on PATH. |
| D8 | **Whole-program core, per-file facade** | The Rust core owns a `Project` (module graph via `oxc_resolver`, incremental cache keyed by content hash). Vite's per-file `transform` hook asks the project for already-computed results. In dev, analysis is incremental and WASM is off by default. |
| D9 | **Targets Vite 8+ (Rolldown/oxc-based)** | The plugin runs `enforce: 'pre'` on `.ts/.tsx/.mts/.cts`, so it sees types before Vite's own oxc transform strips them, and returns JS. |
| D10 | **Pin oxc and tsrs exactly** | All `oxc_*` crates pinned to one exact version (currently `=0.165.1`) and bumped together in dedicated PRs. `oxc_resolver` and `oxc_sourcemap` live in separate repositories with their own version lines; they are pinned exactly too (`oxc_sourcemap` to the version `oxc_codegen` uses). tsrs is not on crates.io, so it is a git dependency pinned to a commit and bumped the same way. Both make breaking changes often. The workspace pins Rust 1.100.1 in `rust-toolchain.toml` (tsrs's MSRV). tsrs pins `unicode-id-start =1.1.2` (Unicode 15.1, matching TypeScript), and oxc resolves to the same version. JavaScript allows names of the latest Unicode version, so `crates/unicode_id_start` replaces that crate with the tables of `unicode-ident`. |
| D11 | **Config** | `trioxide.json` / `trioxide.jsonc` with a JSON schema, merged with Vite plugin options. `tsconfig.json` is read for `paths`, `target` and `jsx`. Source directives override everything: `"use wasm"` / `"use js"` at the top of a file or function body, or a `/** @trioxide wasm|js */` JSDoc tag. |

---

## 2. Architecture

```
            ┌──────────── trioxide CLI (clap) ─────────────┐
            │                                              │
 Vite ──► napi binding ──► trioxide (facade crate: Project, pipeline API, options)
                               │
     ┌────────────┬────────────┬────────────┼───────────────┬──────────────────┐
  project       types       analysis    partition        js backend        rust backend ──► wasm driver
 (graph,        (tsrs       (effects,   (eligibility,    (oxc_traverse     (subset check,     (cargo, cache,
  resolver,      adapter,    call graph, cost model,      optimisation      lowering to RIR,   wasm-opt,
  cache)         span map,   ranges,     islands)         passes, codegen)  Rust emission)     JS glue)
                 soundness)  escape)
```

### Pipeline (per build)

1. **Load**: resolve entries, build the module graph, parse every module with `oxc_parser`
   (TS kept), and build `oxc_semantic` per module.
2. **Type-check**: build a tsrs program over the same sources (in-memory VFS, the same
   `tsconfig.json`). Nodes are matched to tsrs nodes by byte span and queried on demand,
   during analysis, only where trioxide's own analysis knows nothing better (identifiers,
   member and call expressions, parameters); answers are converted into trioxide types (§3).
   With `check: true`, also report tsrs diagnostics.
3. **Link**: resolve imports to exports across modules, producing global `SymbolRef`s
   (module id + `SymbolId`).
4. **Analyse**, as side tables keyed by `(ModuleId, NodeId/SymbolId)`:
   - call graph, including resolved method calls on known classes
   - effect and purity summaries per function (reads/writes/allocates/throws/calls unknown)
   - soundness refinement of tsrs types into `Proven` / `Declared` (§3)
   - numeric range and integer analysis
   - escape analysis for object literals and class instances
   - builtin models: a hand-written table of types and effects for `Math.*`,
     `Array.prototype.*`, typed arrays, `String.prototype.*`, `Number.*`, `JSON`, etc.
5. **Partition**: mark eligible functions, cluster them into islands, score each island with
   the cost model, and keep the profitable ones (§5).
6. **Emit JS**: run the optimisation passes (§4) on every module, then strip the TS with
   `oxc_transformer`, replace island functions with imports from the island's glue module,
   and codegen with `oxc_codegen`, sourcemaps included.
7. **Emit WASM**: for each island, lower to RIR, emit a Rust crate, run `cargo build`
   (cached), optionally `wasm-opt`, and generate the JS glue.
8. **Report**: write a machine-readable decision log for `trioxide explain`: per function,
   JS or WASM, why, and which passes fired.

Passes that rewrite the AST invalidate semantic data. The pass manager rebuilds
`oxc_semantic` and the affected analysis tables between pass groups, the same way the oxc
minifier iterates to a fixed point. Analyses must be cheap to recompute per module.

### Workspace layout

```
Cargo.toml                    # workspace, exact oxc pins + tsrs git pin, shared lints
rust-toolchain.toml           # 1.100.1
crates/
  trioxide/                   # facade: Project, Options, build(), transform(), strip_types()
  trioxide_common/            # ids (ModuleId, NodeRef, SymbolRef), Diagnostic, decision-log records
  trioxide_project/           # module graph, oxc_resolver, tsconfig, content-hash cache
  trioxide_types/             # the only crate that touches tsrs: program setup, span map, type conversion
  trioxide_analysis/          # linker, call graph, effects, soundness, ranges, escape, builtins
  trioxide_js/                # JS optimisation passes + pass manager
  trioxide_native/            # `trioxide native`: programs to binaries through Rust (experimental)
  trioxide_translate/         # TypeScript modules to Rust, one to one, for `trioxide native`
  trioxide_ecma/              # runtime crate that Rust calls: ECMA-262's abstract operations and built-ins
  trioxide_host/              # Node's modules for `trioxide native`: JavaScript over Rust and Tokio
  trioxide_node/              # runtime crate typed node:http binaries depend on (node:http, JS strings)
  trioxide_svelte/            # `trioxide svelte`: SvelteKit apps to WASM through Rust (experimental)
  trioxide_ui/                # runtime crate those apps depend on (signals, blocks, routing, DOM)
  trioxide_partition/         # eligibility, islands, cost model, directives
  trioxide_rust/              # subset checker, RIR, Rust source emitter
  trioxide_wasm/              # cargo driver, build cache, wasm-opt, JS glue generator
  trioxide_rt/                # runtime crate the generated Rust depends on (JS-compatible math, arrays, ABI helpers)
  trioxide_cli/               # `trioxide` binary
  trioxide_napi/              # napi-rs v3 binding
packages/
  trioxide/                   # npm: binding loader, JS API, `trioxide/vite` plugin, CLI shim
tests/
  fixtures/                   # <case>/input.ts (+ trioxide.json) → snapshots
  native/                     # programs `trioxide native` compiles, run against Node
  workers/                    # a Cloudflare Worker, compiled and as it was, in workerd
  differential/               # runs original vs optimised-JS vs WASM in Node and compares output
  conformance/                # vendored TS libraries built by trioxide, run against their own tests
examples/
  dom-app/                    # should stay JS
  image-filters/              # filters the cost model scores (today's islands are slower at them, so they stay JS)
  mixed/                      # both, with a boundary
  telemetry/                  # a workload for the JS speed passes
benchmarks/                   # trioxide-benchmarks: one entry point and timing harness
  passes/                     # one case per JS speed pass
  programs/                   # whole programs (plus the examples), stripped vs trioxide vs auto + WASM
  partition/                  # cost-model calibration: JS vs WASM timings, fit, reach
docs/
```

---

## 3. Type system ("trioxide types")

TS types come from **tsrs**. Trioxide does not infer them itself. `trioxide_types` converts
each tsrs answer into trioxide's own lattice, so no tsrs handle (`P<Type>`, `P<Symbol>`)
escapes the adapter:

- `Number { range: Interval, int: bool, nonNaN: bool, nonNegZero: bool }`, where tsrs
  supplies `number` and numeric literal types and trioxide's range analysis fills in the
  rest
- `Boolean`, `String`, `BigInt`, `Symbol`, `Null`, `Undefined`
- `Array(elem)`, `TypedArray(kind)`, `Tuple([...])`, identified by comparing against tsrs's
  global types (`Array`, `Float64Array`, …)
- `Object(Shape)`: known keys with their types. A shape is *exact* (exactly these own data
  properties, `Object.prototype` as prototype) only when the analysis proves it from the
  object literal's creation and every use; TS object types are open, so oracle shapes never
  are
- `Instance(ClassId)` for classes with known fields and no dynamic mutation
- `Function(Signature, FunctionId?)` from resolved signatures
- `Union([...])`, `Unknown` (top), `Never`

**Adapter (`trioxide_types`).** It wraps the handful of queries trioxide uses:
`get_type_at_location`, symbol at location, `get_resolved_signature`, type of a symbol, and
`Type::flags`. It owns program setup (an in-memory `tsrs_vfs`, `tsconfig.json` parsing,
bundled `lib.d.ts`) and incremental updates (`update_program`). It is also the only place
that knows the tsrs API, so tsrs bumps stay local.

The VFS is an overlay: the project's modules come from memory (so unsaved Vite edits are
seen), everything else (`tsconfig.json`, `node_modules` declarations) from disk. Every module
in the graph is added to the tsconfig's root files. Without a tsconfig the oracle uses strict,
`esnext`, `bundler`-resolution defaults. Conversion is conservative: `any`, `unknown`, `void`
(a `void` function may return anything), intersections, library classes and index-signature
objects become `Unknown`. `Instance` and `Function` answers name oxc nodes, so the analysis
registers its class and function declarations with the oracle (`register_declarations`)
before asking.

**Span correlation.** oxc and tsrs both use UTF-8 byte offsets. For each oxc node of
interest, the adapter finds the tsrs node with the same start (skipping TS-style leading
trivia via `get_start_of_node`) and end. Parenthesised expressions and JSDoc reparsing
differ between the two ASTs, so this mapping gets dedicated tests. Unmatched nodes become
`Unknown`, never a guess. The lookup walks down from the file through the children that
contain the span (a matching node always contains it) instead of indexing every node, since
a file is queried far less often than it has nodes; ties go to the node that most directly
denotes a value, then the innermost.

**Soundness (trust levels, D1).** A tsrs type is `Proven` only when nothing unsound feeds
it:
- it is derived from literals, operators and builtin models, and flow narrowing (`typeof`,
  `===`, `instanceof`, truthiness), through bindings that are not reassigned with
  weaker-typed values
- no `any`, `as` cast, `!`, unchecked index access, or call to an unknown function lies on
  the path
- function parameters are `Proven` only when every call site is known (closed world) and
  every argument is `Proven` at that type; otherwise the parameter is `Declared`

Reaching `eval`, `with`, `arguments` aliasing, `Proxy`, or `Object.defineProperty` on the
value degrades the affected bindings to `Unknown`. The bottom-up interprocedural summary pass
over the call graph's SCCs propagates trust levels together with effects.

**How the analysis proves things (`trioxide_analysis`).** Rather than checking tsrs types
for unsound constructs after the fact, the analysis computes values itself and only falls
back to TS where it knows nothing:

- *Abstract interpretation.* Every unit (module body, function, arrow, static block, class
  field initialisers) is interpreted over abstract values `{ type, trust, points-to }`.
  Locals written only by their own unit are flow-sensitive (branches narrow and join, loops
  iterate to a fixed point with widening); everything else lives in whole-program tables
  that only grow by joins (symbols, parameters per position, `this`, returns, superclasses,
  `export default` values, and a flow-insensitive heap of allocation sites). A worklist
  re-interprets a unit only when a table entry it read changed. A value the analysis
  computed from literals, operators, builtin models and narrowing is `Proven`; where it
  knows nothing, TS's type at that node is used as `Declared`.
- *Openness instead of "is every caller known".* A function's parameters and `this` are
  joined with "unknown" (so at best `Declared`) exactly when its function object, class,
  prototype or an instance may reach code trioxide doesn't see: escape analysis over
  allocation sites, with library-mode exports, unknown callees, `eval`/`with` scopes,
  decorators, JSX factories and TS namespaces as escape points. In app mode an export alone
  does not escape, unless it is an entry module's (or re-exported by one): hosts, HTML module
  scripts and test runners call those. A site joined with an unknown object (so no longer
  followed) escapes too.
- *Poisoned values.* Values from `eval`, `Proxy`, `Reflect`/`Object.defineProperty` targets
  and similar reflection are `Unknown` *and* skip the TS fallback, since TS's type for them
  is not evidence.
- *Builtin integrity.* Builtin models assume code outside the program doesn't patch
  builtins, and check that the program doesn't. Any shadowing, assignment, or use of a
  namespace (`Math`, `JSON`, …), a typed array constructor or the global object other than a
  plain member read, call, construction or `instanceof` turns those models off; any way of
  reaching a prototype without naming it (`__proto__`, `getPrototypeOf`, `.constructor`,
  `X.prototype` of anything but a program class, `Reflect`, `Function`, `eval`) turns all of
  them off. Without integrity, method models, `Object.prototype` lookups, holes and iteration
  are `Unknown`. Replacing a prototype (S10): a `__proto__` write to an object the analysis
  follows poisons it, as `Object.setPrototypeOf` does, and an instance whose site is poisoned
  is typed as just an object; when the program names `__proto__`, `setPrototypeOf`,
  `Reflect`, `Function` or `eval` anywhere, so do instances that reach unknown code. A
  `this.__proto__ = …` in a constructor or a `__proto__` field ends the class's definite
  fields. A key computed at run time that happens to be `"__proto__"` is not detected
  unless the program also names it.
- *Temporal dead zones.* Reading a `let`/`const`/`class` binding before its declaration
  runs throws: in its own unit when the read comes first in the text (or in a `switch`), in
  another unit when the declaring unit may call out before the declaration, and across an
  import cycle: from another unit, any read of a module-level binding of a module in an
  import cycle may throw, since another module of the cycle may call in before the module's
  top level has declared it (`tdz-cycle`).
- *Convergence.* Counted per entry, not per round: an entry's numbers are widened once
  three merges have changed it (each property of a heap entry, and its elements, counted on
  their own), and an entry that more than 20 merges changed is given up (set to "any
  value", its objects escaping, its flags to "anything may happen" for good), so the run
  always reaches a fixed point and only facts depending on those entries are lost, with a
  warning. Counting per entry keeps both independent of how many sweeps the chunking takes.
  The 40-round "no facts at all" backstop is a last resort no program in the test corpus
  reaches (a test checks). Array lengths only go from unset to known to unknown, never
  back.
- *Effects* are computed twice, once counting only `Proven` facts and once counting
  `Declared` ones as proof, so `Facts::effects` honours `trustTypes`.
- *Ranges* use IEEE-exact interval arithmetic with `int`/`nonNaN`/`nonNegZero` flags;
  `i < a.length` bounds make `a[i]` an in-bounds fact while `a`'s length is unchanged. A
  comparison narrows its locals (`x + k < n` narrows an integer `x` too, for integer `k` and
  `n` within ±2^52, where the rounded sum compares as the exact one does), and one that leaves
  a proven value no number narrows it to `never`, so the branch is unreachable there. A
  write or read of an array at an index whose proven range lies below the array's known
  length (`new Array(500).fill(0)` indexed by a `[0, 499]` integer) neither makes a hole nor
  changes the length, and a key with no value yet (`never`, a run on stale inputs) is no
  access at all rather than "any key".

Beyond types, the `Facts` API answers per call site (callees and whether that is all that
can run there), per expression (effects including callees and implicit calls, `is_pure`,
points-to sites), per loop (effects, written locals, arrays whose length the body may change,
induction ranges, invariant expressions), per unit (callers, reachability distinct from
`never`), and per declaration: `const` bindings with literal values (`symbol_constant`; the
type lattice has no string, boolean or bigint literals), enum members (`enum_member`:
`Proven` when nothing can change the enum object, `Declared` when only TypeScript's read-only
members say so) and exports no module can use (`export_used`, app world). For the speed passes
it also answers whether the program leaves a builtin and its prototype alone
(`builtin_intact`), whether an array allocation site never has holes (`may_have_holes`), and
whether any code can observe which own keys a class's instances have, or in which order
(`instance_keys_observed`: `Proven` false only for a class the analysis follows entirely, that
nothing extends, whose prototype gets nothing outside its body, and whose instances never reach
`for…in`, `in`, object spread or rest, or an `Object.*`/`JSON.*`/`Reflect.*`, `.call`/`.apply`,
`structuredClone`, `hasOwnProperty` or `propertyIsEnumerable` call).

Implicit calls count wherever the engine makes them: accessors (class ones, those of object
literals and of a literal's `__proto__`, and getters a spread reads), coercions, `await`,
iteration, and protocol methods (`[Symbol.iterator]`, `[Symbol.toPrimitive]`, `toJSON`, …),
which are open units whose callers are never complete. Whether user iterator code runs
never rests on declared types alone. Facts about code that never runs are vacuous, so
passes check `reachable` first; a loop's `resized` is only complete when
`resizes_untracked` is false, and an induction `step` is nominal (exact only for integers
within ±2^53).

**Refreshing facts.** Facts are keyed by `NodeId`s, which a rewrite invalidates. For v1 the
facade's `FactRefresher` (the `trioxide_js::FactSource` the pipeline runs passes with)
refreshes them for a module that a pass group changed, when the next group (or fixpoint
iteration) reads them, so never after the last change: it prints the module back out (passes
run before the TS strip, so it is still TypeScript), reloads the oracle and re-runs the whole
analysis with that text, without TypeScript's diagnostics. A semantic build that keeps its
nodes (`with_build_nodes(true)`) numbers them in traversal order (any other leaves the parser's
ids, in creation order, which facts must never be looked up by), so the reparsed text and the rewritten AST line up node for node except where
printing changed the tree: parentheses added or dropped, and folded numbers (`-1`, `-0`, `NaN`,
`Infinity`) printed as `-` and a literal or as a name. The refresher walks both trees in step
across those differences and maps the new facts back to the rewritten AST's ids (a
parenthesized expression gets its contents' facts, and units keep the rewritten AST's spans);
any other difference drops that module's facts to `Unknown`, and opens the sites elsewhere
that called into it. After the module is compiled the program's own facts (and stats) come
back for the others.

Cost: each refresh is one whole-program analysis plus an oracle load, about 1.1× the build's
first analysis. A build costs `A × (1 + Σ_m r_m)`, where `A` is one analysis and `r_m` is the
number of pass-group iterations that changed module `m` and were followed by another
iteration (up to `max_iterations` per fixpoint group): quadratic in program size when every
module changes. Pass groups must stay few until NodeId-stable incremental analysis
(re-interpreting only the units a rewrite touched) replaces this inside
`FactRefresher::refresh`, keeping the `FactSource` interface. Refreshing once per group across
all modules, instead of per module, would need the pipeline to run groups program-wide.

`Project::reanalyse` analyses given sources the same way, and leaves those facts in place
until the next build, `facts` or `transform`. On the dev/HMR path `Project::update` marks the
facts stale; the next `transform` re-analyses the whole program (a new entry does too), so
passes never see facts about other text. Per-update incremental analysis will replace that
re-run.

Correctness is tested two ways: `/*@trust …*/` annotations in the analysis fixtures state the
expected trust of particular expressions, and a runtime checker instruments every fixture and
runs it under node, failing on any violation (the exact list is in `tests/runtime.rs`): proven
types of expressions, parameters, bindings and symbols (instances with `instanceof`,
functions by identity), in-bounds accesses, units and expressions proven not to throw or not
to write, the callee that runs at sites proven complete, loop invariants, stable object and
class shapes, and proven-unreachable code. Escape levels, points-to sets and the other loop
facts are not checked at run time.

**Analysis cost.** The acceptance target is analysis under 2× the oxc + tsrs parse time. It
is not met: `benches/analysis.rs` measures about 3.0–3.1× on 4 cores (359–380 ms against
116–124 ms for the 2040-module corpus on a noisy machine), against 7.2–7.4× for the
sequential analysis on `main` before #6 (861–905 ms) on the same corpus;
`TRIOXIDE_BENCH_STATS=1` prints a breakdown. Making the facts independent of the chunking
(below) took the ratio from 2.8–3.0× in #6's first version (on 1820 modules) to this,
mostly through more sweeps: 9 instead of 6. The corpus includes the review fixtures, on which the analysis before the review fixes
didn't converge at all, and the review fixes made each interpretation dearer (per-expression
effect frames, implicit calls, dead zones, more escapes). Interpretation runs in parallel:

- *Chunks.* Units are split, in `unit_order`, into fixed chunks of `chunk_units` (default
  128). Each round, every chunk with dirty units interprets them against a read-only
  snapshot of the whole-program tables, writing into a copy-on-write overlay and logging each
  write as an operation. Chunks run on the oracle's workers, one tsrs checker each, each
  worker sweeping one contiguous run of chunks (so files keep their checker), cut from the
  chunks' dirty units alone: no work stealing, so which checker answers a chunk, and after
  which questions, never depends on thread timing (a checker's answers can depend on what
  it was asked before).
- *Merge.* The logs are replayed onto the tables in chunk order. A chunk whose entries (and
  those its writes read) neither an earlier chunk's writes nor an earlier replay touched
  installs its overlay directly; whether it may is decided in the merge loop, after the
  replays before it, since a replay can change entries outside its chunk's own (escaping a
  parent class, following new properties). A dependency changed by the merge dirties its
  readers, except in the chunk whose overlay already held that value. Facts never depend on
  the number of threads (a test checks this), and with one chunk on one thread a round is
  the sequential analysis's round. Rounds are monotone joins with widening as above;
  nothing reads a value it did not register as a dependency.
- *Independent of chunking.* A unit in one chunk only sees other chunks' writes at the next
  merge, so without care small chunks run units on stale inputs and the joins keep what
  they saw (a function body run on `never` arguments, a method run before its instance's
  fields are written). Three rules keep that from mattering: a function (or class
  initialiser) no caller has reached yet waits while any unit its callers have reached may
  still run, and runs as it is only when nothing else can; a field an instance's class
  declares that nothing wrote yet reads as `never` until the sweeps settle, and a builtin
  call with a `never` argument is skipped until then; once they settle, the units that did
  either run again, reading the field as missing and calling the builtin (dead code keeps
  the builtin's result type, which the Rust backend lowers by). A test checks that one unit per chunk gives the default's
  facts on every program the tests compile; only TypeScript's own answers differ, since
  chunking changes the order of the questions and a checker's answers can depend on it.
- *Rest.* Parsing and indexing run per module on all threads, the oracle's checkers are set
  up meanwhile, and the summary (node facts per module, the call graph and effects, heap
  facts) runs on all threads too. Locals no other unit reads stay in their unit's output
  and never reach the shared tables; their facts are what they held in the unit's last run
  (which saw the final tables), so they are tighter than a table entry joined over every
  run would be.

- *Giving up.* The entries a merge changed that had changed in `SATURATE_AFTER` merges
  before are given up on the merged tables, in a fixed order, so this doesn't depend on
  threads either. Sites a replayed join drops into "any object" escape after the merge, as
  those a unit's own joins drop do at the end of the unit.

- *Fewer and shorter runs.* A function no caller has reached yet (and unknown code can't
  call) waits, as above: it would only run on `never` arguments, and again once a caller
  reaches it. A loop that runs again, inside another loop or in its
  unit's next run, starts from where it last settled joined with its new entry; it stops at
  a post-fixpoint above the entry either way, and usually after one pass instead of four.

Of about 360 ms, 29–45 ms is parsing and indexing (alongside the checkers' set-up),
250–325 ms the sweeps (9 rounds, 20,570 runs of 12,040 units, 16,880 tsrs queries; about
20 ms of it merging) and 45–60 ms the summary. Earlier measurements, on one thread: of the
instructions inside `analyze`, tsrs queries are 22%, interpretation 46%, parsing and
indexing 12% and the summary 11%; allocation is about 14% of everything, spread over many
small sites. Measured but not taken: widening loops one pass earlier saves 8% but loses the
bounds of counted loops; mimalloc as the global allocator (a choice for the binaries, not
this crate) takes about 11% off the analysis and nothing off the parse. Reaching 2× needs a
different shape rather than tuning: fewer sweeps (incremental analysis, or a schedule that
follows the call graph so callers' writes land before their callees run), and fewer tsrs
queries.

**Embedding constraints.** tsrs checkers take `&mut self` (one per thread, behind a mutex),
and its arenas are `'static`. Serial queries run on the program's first checker;
parallel ones (`TypeOracle::shared`) on the checker of the worker asking, or the file's own
checker, held exclusively. Every answer is converted before the checker is released, so
types from different checkers never meet and no tsrs handle outlives a query. Programs are built with tsrs's checker and
file-loader regions, so the oracle can free a replaced program (`free_program`, then the
shared file data and regions, in the order tsrs's own watcher uses). Updates are applied
lazily with `update_program`; files it reparses still leak, so the adapter rebuilds from
scratch after a configurable number of updates (default 100) or above a resident-memory
threshold (default 4 GiB, Linux). If that proves insufficient, the checker moves to a worker
process. A tsrs panic during a query is caught, answered as "unknown", and forces a rebuild;
after one on a worker, every parallel query answers "unknown" until that rebuild.

`plain-ptrs` (plain 64-bit handles instead of compressed 32-bit ones, avoiding the 32 GiB
address reservation) is **not** enabled by default. Measured with
`examples/oracle_memory.rs` (40k and 204k lines, release build): compressed handles use 16–20%
less resident memory (68 vs 81 MiB, 237 vs 295 MiB) at the same speed; plain handles only
save virtual address space (1.7 vs 34 GiB reserved). It is available as the `plain-ptrs`
feature of `trioxide_types` for environments that cap virtual memory.

---

## 4. JavaScript optimisation passes

Each pass is a separate `oxc_traverse` visitor with its own option flag. Each must come with
snapshot tests and differential execution tests. Constant evaluation and side-effect queries
reuse `oxc_ecmascript`; trioxide does not run the oxc minifier.

**Foundation** (also feed the WASM path):
1. Cross-module constant and `enum` / `const enum` inlining.
2. Constant propagation and folding, using range facts.
3. Dead code elimination: unreachable branches, unused pure bindings, unused exports in
   `app` mode.
4. Non-null / `typeof` check elimination where types prove the outcome (`?.`, `??`, guards).

**Speed-oriented** (what separates trioxide from a minifier):
5. Function inlining for small, pure or single-call-site functions, with a size budget.
6. Lowering array pipelines to loops: `arr.map(f).filter(g).reduce(h)` becomes one fused
   `for` loop when the receiver is a proven `Array` and the callbacks are inlineable.
7. `for…of` over proven arrays becomes indexed loops; spread of proven arrays is lowered.
8. Scalar replacement: non-escaping object literals and tuples become locals
   (`const p = {x, y}; p.x + p.y` → `x + y`).
9. Loop-invariant code motion for pure expressions (including `.length` when the array is
   not mutated in the loop).
10. Hidden-class stabilisation: initialise all class fields in the constructor in a
    consistent order, avoid `delete` on owned shapes, and keep array element kinds
    monomorphic where provable.
11. Compile-time partial evaluation: pure top-level calls with constant arguments
    (`const TABLE = buildTable()`) are evaluated by a fuel-bounded interpreter over the
    analysed subset and replaced with literals when the result is small enough.
12. Closure hoisting: closures that capture nothing are lifted out of hot loops and
    functions.

Every pass has a pre-condition expressed in analysis facts. A pass whose facts are only
`Declared` is skipped unless `trustTypes` is on, and the skip is logged for `explain`.

**Pipeline** (`trioxide_js::passes`). Passes 1–4 run as one fact-driven group, once, in the
order inline (1), checks (4), fold (2), dce (3): checks turn guards into literals that fold
then takes, and dce removes what the others left unused. Within the group node ids are
stable, so later passes read facts about the nodes earlier ones kept. The speed passes 11,
8, 12 and 5 (partial-eval, scalar, closure-hoist, inline-fn) follow in the same group: a
group of their own would refresh the facts of every module the foundation passes changed
(measured: 33 whole-program re-analyses over the pass fixtures, and the 14-module random
corpus building in 688 s instead of 46 s), while in the group they cost nothing. Each
rebuilds the scoping after it rewrites without renumbering nodes (`speed::rescope` puts the
old ids back), so the next pass still reads facts about the nodes it kept; the foundation
passes don't see the speed passes' output with facts, the syntactic cleanup does. A syntactic cleanup
group follows and runs to a fixed point without reading facts (`Pass::reads_facts`, so it
never triggers a refresh): `oxc_ecmascript` constant evaluation (plus exact int32 bitwise
folding, which it leaves alone), branches with literal tests, `null?.x`, statements after a
`return`/`throw`/`break`/`continue`, empty statements, and unused bindings with inert
initialisers. With these two groups no module is refreshed at all (refreshes happen only
before a fact-reading group that follows a change); a later fact-reading group pays for a
refresh of every module changed before it (`trioxide_js`'s `no_refreshes` test keeps the
fixture corpus at zero). An import guard brackets both groups: when the passes remove an
import's last value use, the TypeScript strip would elide the whole declaration and its module
might not run, so a side-effect `import "…"` is added in its place.

The speed passes join the fact-driven group after dce, so they read the same facts and add no
refresh: S5b's licm (9), hidden-class (10), for-of (7) and pipelines (6), then S5a's
partial-eval (11), scalar (8), closure-hoist (12), params and inline-fn (5). Pipelines run
before closure-hoist, which would otherwise lift a chain's callbacks out of its calls. Each pass
rebuilds the scoping with `speed::rescope` after rewriting, keeping node ids; a loop a pass
creates has no facts, so LICM doesn't see the loops `for…of` and pipeline lowering make (they
read `length` once themselves where the loop facts allow).

**Speed passes** (S5b; each module's doc comment has the full preconditions):
- *Pipelines (6)*: a chain of `map`/`filter` ending in `map`, `filter`, `forEach`, `reduce`,
  `some`, `every`, `find`, `findIndex` or `includes` (one call too, but not a lone `map`: with
  nothing to fuse, V8's builtin, which allocates its result at full length, beats a loop
  pushing into `[]`, 0.65× in `benchmarks/passes/`) that initialises a binding,
  is returned, or (`forEach`) is a statement becomes one indexed loop with the callbacks
  written in. The receiver must be a plain array with intact builtins, and each call's site
  complete with only its callback as callee; callbacks are arrows or function expressions
  (no `this`/`arguments`/`new.target` of their own, no self-reference, a body that is an
  expression or ends in its only `return`). Fusing interleaves callbacks, so it needs every
  callback free of writes, throws and unknown calls, or exactly one effectful callback that is
  first (the others reading no mutable state) or last (and unable to reach the array); before a
  short-circuiting terminal (`some`, `every`, `find`, `findIndex`, `includes`) every stage must
  be free of effects, since the loop stops early. The result goes to a fresh temporary and the
  original declaration follows the loop (`const total = result;`), keeping its TDZ and
  all-or-nothing assignment when a callback throws. Hole
  semantics are kept with an `i in array` guard unless the arrays never have holes and no
  callback can make one; a `map` stage keeps holes, and a chain that would hand one to `find`,
  `findIndex` or `includes` stays. The range is fixed at the start and elements are read per
  step. Deviation: a callback after a `filter` can't use its index, and a callback after the
  first can't use its array parameter (the chain stays); calls on `Declared` receivers stay
  even with `trustTypes`, because the analysis doesn't model their callbacks.
- *`for…of` (7)*: over a plain array with intact builtins it becomes an indexed loop that
  re-reads `length` each step (once, when the loop facts show no resize), declares the head
  binding in the body (per-iteration, any pattern), and keeps labels. `[...a]` and
  `[...a, ...b]` over arrays that never have holes become `slice`/`concat`. When the body
  declares the array's name the array goes to a temporary in the head. A destructuring head
  needs elements that are never nullish. Deviation: spread calls (`f(...a)`) stay: engines
  already compile a spread call of a packed array like `apply`, and tuples can be resized.
- *LICM (9)*: hoists `LoopFacts::invariant` expressions that read a property or call
  something into the `for` head (`for (let i = 0, itemsLength = items.length; …)`) or a `const`
  before the loop. An invariant of a `for`/`while` test is evaluated by the first test anyway;
  one in the body moves only if it cannot throw (literals, number-typed bindings, arithmetic,
  unpatched `Math.*`), since a zero-trip loop must not start evaluating it. `a.length` of a
  binding declared outside the loop that nothing reassigns, holding only arrays the loop
  doesn't resize (complete only without `resizes_untracked`), is hoisted too, since the
  analysis leaves it out of `invariant` whenever the loop writes an object; not in loops that
  `await` or `yield`, where other code can resize the array. Loops with a `const` head are
  left alone, and names for a `var` head are fresh in the whole function. Deviation: pure
  arithmetic over locals stays where it is (engines hoist it themselves; naming it costs
  readability).
- *Hidden-class stabilisation (10)*: for a base class whose shape is `Proven` and whose
  instances' keys nobody observes (`instance_keys_observed`; an observer operand with unknown
  points-to, or a spread argument to one, counts as observing every class), properties instances get late or
  only on some constructor paths become class fields initialised to `undefined` (unless on the
  prototype chain, where a field would hide the inherited one), placed before the first own
  field so no initialiser's write is overwritten, and `delete o.p;` of such an
  instance becomes `o.p = undefined;`. Deviation: array element kinds aren't touched.

**Speed passes** (S5a). All four only rewrite code in their own module, and leave WASM island
functions, and code proven never to run, alone. Inlining (`"inline-fn"`) and scalar
replacement (`"scalar"`) are **off by default**: V8's optimising tiers already inline and
scalar-replace hot code, and `benchmarks/passes/` measures them neutral or slower there
(0.82–1.00×) and faster only in cold code (1.19–3.2× with `--no-opt --no-maglev`). Partial
evaluation and closure hoisting are on, though programs compiled to Rust keep the functions that
calls pass where they are. With `passes.specialize`, the `"params"` pass removes
parameters every caller passes the same literal, whether or not inlining is on.
- *Inlining (5)*: calls of the module's function declarations and class methods (a method's
  receiver, a name that is never reassigned or `this` (outside derived-class constructors),
  proven not nullish, stands for `this`) when
  `site_resolution` is complete with that one callee; up to 40 AST nodes, or 400 for a
  callee's only call site (`callers_complete`). A body that is one `return` becomes an
  expression anywhere (temporaries declared at the top of the enclosing statement list);
  other bodies are inlined where the call is a statement, a declaration's initialiser, a
  `return` argument or an assignment to a name, `return`s becoming assignments and a
  labeled-block `break`. Arguments evaluate once, in order: literals and never-reassigned
  names are copied, one computed argument read first and once by the body goes into that use, so does
  a function that the body only gives to one call outside loops (making it runs no code),
  anything else gets a local. Callees using `this` (functions), `arguments`, `new.target`,
  `super`, `eval`, `with`, labels, `var` or private names, generators, async and recursive
  functions, and callees containing a function or class are not inlined. Every call of a
  function inlined, the declaration goes (not exported, `callers_complete` usable-true). With
  `passes.specialize`, the `params` pass removes a parameter every caller (all direct calls in
  the module, no `arguments`, no defaults) passes the same literal from the signature and the
  calls; it becomes a `const` (pass 1, earlier in the group, has already folded its reads
  where specialisation allows; the cleanup drops the `const` once unread). Callees in other
  modules are not inlined: the passes see one module's AST at a time.
- *Scalar replacement (8)*: needs `escapes = None` and a stable shape for the literal's site,
  `points_to` exactly that site at every key use, literal keys present at creation, and no
  use of the binding but key reads and writes in its own function (`p.x` → `p_x`). A literal
  that holds an anonymous function or class stays (it is named after its key), and so does
  one with no facts (made by an earlier pass). `new C(…)` is replaced the same way (S10) when
  `C` is a class of the module with no heritage, decorators or instance accessors, literal
  (or no) field initialisers, and a constructor that only assigns parameters or literals to
  `this.key`; the site must be a non-escaping instance of exactly `C`, the callee proven
  pure (not in its temporal dead zone), and arguments the constructor ignores pure. The
  analysis supports it: a constructor that creates no closure and has no direct `eval` no
  longer makes its instance escape just by receiving it as `this` (passing, storing or
  returning `this` still does). Methods aren't inlined first: inline-fn stays opt-in, and
  a method call keeps the instance whole.
- *Partial evaluation (11)*: a call in module top-level code of a module function, with
  constant arguments, is interpreted (200,000 steps; numbers, strings, booleans, arrays and
  plain objects it creates, earlier module `const`s, the exactly specified parts of `Math`,
  `Number` and `String`) and replaced with a literal of at most 128 values when the call has
  no unknown calls (`expr_effects`, so builtins are the real ones) and the result is a tree
  of fresh objects with no holes. Anything it doesn't model, a throw or running out of fuel
  leaves the call. A function no reference to which is left but in its own body then goes, as
  with inlining (top level, not exported, not an island, `callers_complete` usable-true).
- *Closure hoisting (12)*: a closure that captures nothing (only module-level and global
  names; no contextual `this`, `arguments`, `super` or `new.target`; no private names, which
  only parse inside their class) with `escapes = None`, that is either a `const` only ever
  called after its declaration, from its own function (it becomes a top-level
  function declaration, which pass 5 may then inline) or a callback argument of a call at
  which only it runs (`xs.map((x) => …)` on a proven array). A callback stays an arrow, in a
  `const` at the top of the module when the module has no imports or re-exports (an import
  cycle could otherwise run the function before the `const` exists), else just before the
  outermost loop around it in its function: V8 optimises a builtin's arrow callback better
  than a function declaration (2.5× in `benchmarks/passes/`). Using the analysis's actual
  import cycles instead of "has imports" was implemented and measured in S10 (it lets
  `array-pipeline/report.ts`'s callbacks move) and not landed: 1.04× (0.92–1.12) under V8's
  defaults and 1.00× cold over eleven rounds, no measurable win.

**Specialisation** is opt-in (`passes: { "specialize": true }`). In a closed world a
parameter's facts are whatever every caller passes, which can make a function's body constant
(`y < height` becomes `y < 4`): sound, but it fights readable output and makes a `"use wasm"`
kernel's glue disagree with its body. With it off, no fact is folded about an expression that
reads a parameter, `this` or a local assigned from them, and DCE only removes unreachable code
after a `return`/`throw`/`break`/`continue`; calls are still folded where they are made.

**Islands.** The facade gives each module's passes a `trioxide_js::Keep`: exports of modules
that define island functions stay (the `ready()` glue's JS fallback calls them by name, which no
import shows), calls to island functions are not folded, and island functions are not
removed; functions forced by `"use wasm"` or `@trioxide wasm` are never removed. After an
update, modules that dropped unused exports are invalidated too, since the edit may now import
one.

**Termination** is not proven: a pure call that never returns (an infinite loop, a stack
overflow) may be removed or folded, so the output can finish where the original didn't. This
is accepted.

Rules every pass follows: one helper (`Slot`) decides where a pass may rewrite, looking through
parentheses and TypeScript-only wrappers: never a `delete` operand or a whole expression
statement, never a value fold in a callee, never an identifier under `typeof`, and a member or
`eval` replacing a callee becomes `(0, x)`; facts inside proven-unreachable code are not used;
nodes a pass creates have no facts (their ids are past those the analysis saw); expressions that call `super(…)`, `await`, `yield` or `delete` (optional chain or not; `checks` drops a `delete p?.x`'s `?.` only when `p` is proven non-nullish)
are never dropped, whatever their purity says (binding `this` and suspending are not effects
in the facts); `var` and function declarations are never removed with the branch or dead code
that contains them while referenced; literals are printed as unary minus over a literal, and as
`0 / 0`, `1 / 0`, `void 0` where `NaN`, `Infinity` or `undefined` is shadowed; strings over 32
bytes, or with lone surrogates or invisible characters, are not copied into uses; detached comments (separated by a blank line) of a removed
statement move to the next one.

---

## 5. Partitioning (JS vs WASM)

**Eligibility.** A function can become WASM only if its body is in the compilable subset:
- parameters and return types are numbers, booleans, typed arrays, `number[]`, or plain-data
  classes and objects that do not escape across the boundary (`docs/ABI.md` has the exact
  rules). In v1, `number[]` never changes length inside an island (no `push`, no
  out-of-bounds writes); a returned array must be newly created, never a parameter; and a
  returned struct must be an object literal, not a class instance
- the body uses only local control flow, arithmetic, `Math.*`, typed array and array
  indexing, loops, calls to other eligible functions, and non-escaping struct-like
  classes/objects
- no DOM or host APIs, no closures capturing JS objects, no dynamic property keys, no
  exceptions crossing the boundary, no `async`/generators, and (in v1) no strings

**Clustering.** Take connected components of eligible functions in the call graph. Every
call edge into a component from JS code is a boundary entry.

**Cost model** (per cluster; `trioxide_partition::CostModel`, `costModel` in `trioxide.json`).
Every weight is in nanoseconds, fitted to `benchmarks/partition/` (Node 22; its README has the
measurements, the fit and the confusion table) and meant to be refitted as the backend
improves. S9 refitted on main after the analysis proved loop counters int32: the fit picks the
faster side on 16 of 17 kernels (the previous weights 15), and on the whole programs it moves
`examples/image-filters`' `boxBlur` back to JS and `numeric-driver`'s `fir` into WASM, both
measured right, so the defaults are now the fitted values. S10 refitted again after its
backend fixes (int32 index arithmetic and counters, integer typed-array updates, folded
`Math.imul` constants) with an 18th kernel, `numeric-driver`'s `fir`, without which the fit
moved `fir` out of WASM: 16 of 18 against 15 for S9's weights, the same whole-program
islands, and the two misses are small WASM wins kept in JS (`histogram`, `matmul`). The terms:
- *benefit*: the operations the island would run per run of the program, by kind, each
  times the time WASM saves per operation (negative where the island is slower): float
  arithmetic; int32 operations (operands the backend holds as int32: every local in them has
  an int32 range fact, as the backend types locals by their binding's range); `ToInt32` of a
  float operand of a bitwise operator or `Math.imul`; `(a + b) | 0`-style wrapped int32
  arithmetic; `Math.*` calls; float `%` (an `fmod` call in WASM); element accesses with an
  int32 and with a float index; loop iterations. Loops multiply by their trip count: from
  the loop test when it compares the counter (an induction variable of the loop facts, plus
  or minus a constant) with a value whose range is known, else a default (`trips`, 256);
  typed arrays reaching a parameter from allocation sites of known length give `p.length`
  bounds and marshalling sizes, and `for…of` over array literals their length. Callees count
  at their call sites' frequency; a recursive call counts as a loop. Counts saturate at 10¹⁸.
- *cost*: boundary crossings, marshalling (a cost per array or object argument or result per
  call, plus per byte copied in, and out again when the island writes it; a `number[]` costs
  a multiple per byte, as it is converted element by element), plus a fixed instantiation
  cost per island (per module of its exports). Crossings count only the calls the facade
  redirects: direct calls of an exported, never-reassigned binding from its own module or a
  module importing it directly, weighted by the trip counts of the loops around the call and
  by how often the caller itself runs: frequencies propagate over the call graph's strongly
  connected components, callers first, a cycle's members running as often as calls from
  outside it reach it, and a unit unknown code may call (module code, the host's entries)
  running at least once (recursion inside a cycle is the work estimate's, as a loop). The host
  calling an entry module's export, callbacks, namespace imports and re-exports run the JS
  version, so they don't count, and a function only they call is never an export.
- an island is kept if `benefit − cost > threshold` (`threshold`, 0 in `auto`;
  `wasmPreferredThreshold`, −1 ms, in `wasm-preferred`); otherwise it stays JS (and still
  gets the JS passes). The cluster's members with redirected calls become the island's
  exports; the others are compiled in as internal functions. An island that doesn't build
  (no toolchain, a cargo error) runs as JS, and its functions' verdicts say so; `explain`
  checks the toolchain and says when a build would fall back.

**Automatic islands use the forced islands' machinery** (`trioxide_rust::islands`): the
chosen functions are lowered with the forced ones, one island per module (a module's
forced and chosen functions share it), so call rewriting, `ready()` glue with the JS
fallback, and `Keep` (computed from the partition's islands, which now include the automatic
ones) are the same for both. A chosen function that fails the final lowering stays JS.
`trioxide_rust::eligibility::candidates` checks every top-level function declaration with one
parse of the program (lowering each module's candidates together, then one by one only if
they don't settle together).

**Overrides.** `"use wasm"` forces an island; it is an error if the function is ineligible,
and the diagnostic explains why. `"use js"` forbids one. Config globs do the same per file:
`overrides: [{ "files": ["src/kernels/**"], "target": "wasm" }]` (globs relative to the root,
later entries win) places a module's top-level functions as a file directive would, below the
source's own directives. Directives and overrides apply in every mode; `wasm.enabled: false`
(`--no-wasm`) turns all of it off. `mode: "js-only" | "auto" | "wasm-preferred"`: `js-only`
creates no island on its own.

Directives are implemented (S6; the cost model is S8's): a `"use wasm"` function directive, a
file directive (every top-level function declaration of the file) or a `/** @trioxide wasm */`
tag forces a function; `"use js"` (or `@trioxide js`) keeps a function, and anything calling
it, out of every island. Directives override `mode`; `wasm.enabled: false` (`--no-wasm`) turns
them off. Only top-level function declarations can be forced. The forced functions of one
module form **one island** (one glue module and instantiation per module), exporting them and
containing every function they call, from any module, as internal Rust functions; a forced
function that can't be compiled is an error listing every reason, and the module's other
forced functions still become the island. A forced function the analysis proves nothing calls
(it is unreachable, or a parameter never receives a value) stays JS with a logged reason.
`trioxide_rust::eligibility::clusters` computes the connected components of eligible
functions for the cost model.

*Default-mode reach (S8, measured with `benchmarks/partition/reach.mjs`).* The analysis now
proves typed arrays allocated anywhere in the program, `number[]` elements from literals,
`push` and `map` of proven numbers, and fresh object literals' fields at struct parameters,
so 63 of 92 functions across the benchmarks, the hand-written islands and the examples
qualify without `trustTypes` (90 with it). What still needs `trustTypes`: the arguments of
exported entry functions (the host passes them; the glue could check them at the call and
fall back to JS, which would make them provable); parameters reached through function values
held in arrays; typed arrays from builtins the heap doesn't model (`subarray`, buffer views,
`TextEncoder`); elements of nested arrays and of `Array.from` with a callback; fields of
objects from factories with default parameters or object spread.
`trioxide_rust::ExtraFacts::param_field` is the hook for field facts at entry.

**Explainability.** `trioxide explain [file[:fn]] [--entry <file>…] [--json]` plans the
program (analysis, partitioning and the JS passes, no island builds: `Project::plan`) from
`--entry`, else the module scripts of the root's `index.html`, else the target file (with a
note that its exports' arguments are then unknown), and
prints, per function, the decision (JS, WASM, forced or forbidden), why, every failed
eligibility rule with its position, the cost-model numbers (benefit, each cost term,
threshold, and the calls, operations and bytes behind them, flagging an island that recurses,
whose recursive calls count as loops of the default trip count) and the JS passes that fired or
skipped inside it. In `js-only` mode the candidates are still scored, so the verdicts say what
the cost model would choose, but no island is created on its own. `--entry` paths are relative
to the project root, as `build`'s entries are. `--json` prints the `Report`; the npm package's `explain()` returns the
same. This is how users come to trust the partitioner.

---

## 6. Rust backend and WASM

**RIR (Rust IR).** A small typed tree IR: functions, structs, `f64`/`i32`/`u32`/`bool`
locals, slices into linear memory, loops, and calls. It is lowered from the oxc AST plus
analysis side tables. The emitter prints Rust source (via `prettyplease`) and returns it
in memory as a `trioxide_wasm::IslandSource` (the `IslandSpec` plus `src/` files); the
builder stages it on disk and writes the manifest itself. `docs/ABI.md` specifies the exact
shape of the generated crate.

**Semantic fidelity rules.** The differential tests enforce these:
- `number` → `f64` by default; `i32` only where range analysis proves the value is an
  integer and that no operation overflows (e.g. `x | 0`, loop counters bounded by `.length`)
- JS `%` on f64 matches Rust's `%`; `Math.round`, `Math.sign`, `Math.max/min` (NaN, -0) get
  JS-exact implementations in `trioxide_rt`, checked bit for bit against golden tables
  generated by Node; transcendental functions (the spec allows
  implementation-approximated results) follow V8's fdlibm and match Node 22 exactly on the
  tables and on ~2M generated inputs each (`trioxide_rt::math::EXACT_TRANSCENDENTALS`). Browsers
  may run other versions of V8, so S6 lowers only `tan`, `asin`, `acos`, `atan`, `expm1` and
  `log2` (an opt-in, or lowering where the last bit can't reach output, is future work;
  `docs/ABI.md`, "Numerics")
- `trioxide_rt` is `no_std`, but islands build it with its `std` feature: stable Rust only
  reaches the wasm `f64.sqrt`/`floor`/`ceil`/`trunc` instructions through `std`, and libm's
  software versions measured 15× slower. Generated code is panic-free, so `std`'s panic
  machinery is dead code
- bitwise ops apply ToInt32/ToUint32 explicitly
- array indexing: `Proven` in-bounds accesses are unchecked; anything else uses a checked
  helper that returns `NaN` for out-of-bounds numeric reads (JS's `undefined` coerced in
  arithmetic). An unprovable pattern where OOB would change semantics makes the function
  ineligible
- integer division and NaN comparisons follow JS

**How the backend works (`trioxide_rust`, S6).** Lowering *is* the subset checker: a function
is eligible exactly when it and every function it calls lower to RIR with JS-exact semantics,
so the checker can't disagree with the code generator. Each unsupported construct records a
reason with its span; reasons that only echo another failure (a value whose own lowering
failed, a failing callee's result) are dropped, so diagnostics name the cause.

- *Kinds before types.* Lowering runs in rounds over the island: the kinds of locals,
  parameters, returns and fields (boolean, number, number-or-`undefined`, array with its
  origin, immutable object, object parameter) are joined over every assignment, argument and
  return until nothing changes; a final round picks Rust types and produces RIR. Exported
  functions' parameters come from the facts at the boundary; internal functions' from their
  island call sites. Object values carry their field kinds, so `new Vec2(xs[i], ys[i])` and
  `new Vec2(a.x + b.x, …)` differ.
- *`undefined` as NaN.* A read the analysis can't prove in bounds is `number | undefined`. The
  island represents it as NaN and only allows it where JS converts it to a number anyway
  (arithmetic, ordering comparisons, bitwise operators, `Math.*`, typed array stores,
  truthiness, `===` against a value that is never `undefined`); returning it, storing it in a
  `number[]` or an object field the boundary sees, or comparing two of them makes the
  function ineligible.
- *Evaluation order.* Rust evaluates an assignment's right-hand side before its place, and
  `x op= rhs` reads `x` after `rhs`; JS does the opposite. An array store evaluates its index
  into a temporary first when the stored value may assign a variable (or both have effects),
  and a compound assignment whose right-hand side may assign the target is written out
  (`y = y + …`). Elsewhere Rust's left-to-right operand order matches JS.
- *Dead code* (statements the analysis proves unreachable) has no facts and never runs; it
  lowers to `unreachable!()`.
- *Module bindings.* An island inlines module constants and has classes from the start, while
  JS throws if code runs before their declaration. Reading a constant needs the analysis to
  prove the read can't throw; constructing a class needs nothing but declarations before the
  class in its module; and neither is allowed from a module in an import cycle (whose
  importers can run first, which the analysis doesn't model).
- *Integers.* A local, parameter or return is `i32`/`u32` only when its symbol's (or every
  returned value's) range fact proves int32/uint32 without `-0`; values computed in `f64` are
  then converted exactly. An operation runs on `i32`/`u32` only when both operands do and the
  node's range fact proves the result in range; `+`/`-` on int32s feeding ToInt32 wrap, as JS
  does. Everything else is `f64`. `ToInt32` (bitwise operators, `Math.imul`) of a constant is
  folded, and of an element read takes the element's int32 directly (0 out of bounds);
  `a[i]++`, `a[i]--` and `a[i] += k` (an int32 `k` without effects, or `-=` a constant) on a
  typed array run in the element type's own wrapping arithmetic, which gives what JavaScript's
  `f64` sum and store give.
- *Arrays.* Locals holding arrays are either created in the call (`&'static mut [E]`) or
  read-only (`&[E]`); writes through a variable that may hold a parameter, copies between array
  variables, returning a parameter and passing one array twice to a callee that writes to it
  are ineligible. Accesses are unchecked only where `in_bounds` is proven (a declared fact that
  is wrong would read or write outside the array), and a `number[]` element counts as defined
  only with proof too, since TypeScript's `number[]` doesn't rule out holes. Besides the facts,
  the backend proves two island-local bounds, used only for eligibility (whether a `number[]`
  write may grow the array, whether a read may be `undefined`) and never to skip a check:
  `a[i]` and `b[i]` inside `for (let i = k; i < a.length; i++)` when only the update writes
  `i`, `a` is never reassigned and `b` was created with `a.length` elements; and a constant
  index below an array's constant length. Both hold because array lengths can't change inside
  an island.
- *Objects.* Object parameters become boundary structs (one per declared type, or per
  parameter for inline types; a union of object shapes is one too). Their fields are
  the ones the island accesses, each typed by the facts of its reads (a field the island only
  writes, or that a read can't prove a number or boolean, is ineligible); this leans on the
  analysis heap being flow-insensitive, so a proven read type holds at function entry too.
  `ExtraFacts::param_field` is the hook for a direct "fields at entry" query. Classes used only
  inside the island are immutable Rust values (`Copy` structs with methods); they need a
  usable, stable class shape and a constructor that only assigns fields. Exported functions
  may return object literals, never class instances.
- *Facts the analysis doesn't provide yet* go through `trioxide_rust::ExtraFacts`, whose
  defaults answer "unknown".
- *The emitter* builds Rust text, parses it with `syn` and prints it with `prettyplease`;
  `// SAFETY:` comments, which `prettyplease` would drop, travel as numbered marker macros.
  rustc 1.99.1's LLVM rewrites `0.0 / sitofp(x)` to `copysign(0.0, x)` when the quotient feeds
  a multiplication, losing the NaN of `0 / 0` (found by the random-program differential
  tests); inlining can expose any division to it, so generated code passes every non-literal
  `f64` divisor through `core::hint::black_box`.

**Calling islands from JS.** The facade builds the partition's islands before compiling
modules, and only islands that built change any module: after TypeScript is stripped
(`trioxide_js::emit_with`), named imports of an island's exports whose every use is a direct
call move to an import of the island's glue (`\0trioxide:island/<id>`), resolving the
imported name through the defining module's exports (`export { sq as cube }`); the original
import stays, specifier-less if need be, so evaluation order is unchanged. An export whose
binding its module reassigns is never rewritten. Calls in the defining module itself go
through an aliased glue import for exported functions, in `ready()` glue (the default; see
§7) or when the glue has no fallback: top-level-await glue that imports its module as the
`fallback` would make that cycle wait on itself. Calls inside island functions' JS versions
stay JS, so the fallback never re-enters the island. Uses other than direct calls (a function
passed as a value, namespace imports, re-exports) keep the JS function. The `fallback` is the
module's absolute source path, which bundlers resolve and compile; `trioxide build` rewrites
it to the compiled module, relative to `<out>/_islands/`.

**ABI and glue** (specified in `docs/ABI.md`). Numbers and booleans pass directly. Typed
arrays, `number[]` and plain-data structs are copied into linear memory through an exported
bump allocator in `trioxide_rt`, reset after every call. Copy-back happens only when the
analysis shows the island mutates the argument. When a call passes overlapping arrays (or
one struct twice) and one is mutated, the glue calls the function's JS version instead.
Each island gets a glue ESM module that instantiates the `.wasm` and exports JS wrappers with
the original signatures. By default (`wasm.glue: "ready"`) it doesn't await instantiation:
until the island is ready the wrappers run the JS versions, so importing an island never
changes when modules evaluate relative to other tasks. Top-level-await glue
(`wasm.glue: "tla"`) runs islands from the first call but delays every importing module past
pending microtasks and I/O, so it is opt-in. A trap keeps the writes made before it (mutated
arguments are copied back in `finally`), and object arguments whose fields aren't plain
writable data properties run the JS version.

**Build driver.** Cache key = hash(island Rust source, `trioxide_rt` sources and version,
rustc version, profile, `wasm-opt` version). The source stands in for the RIR: it is a
function of it, and also covers hand-written islands. Cache misses are staged into one cargo
workspace in the cache directory and built by a single `cargo build`, which compiles them in
parallel over a shared target directory. A missing toolchain falls back to JS with one clear
warning, plus an `--require-wasm` flag that turns it into an error.
`Project::add_debug_island` (CLI: hidden `--debug-island <dir>`) adds hand-written islands
(the differential suite's `tests/islands/`).

---

## 7. Interfaces

**Rust facade (`trioxide`):**
```rust
pub struct Options { /* mode, world, trust_types, check, tsconfig, target, sourcemap, passes, wasm, environment, dev, cache_dir, overrides, cost_model */ }
pub struct Project { /* graph + caches */ }
impl Project {
    pub fn new(root: PathBuf, options: Options) -> Result<Self>;
    pub fn build(&mut self, entries: &[PathBuf]) -> Result<BuildOutput>;      // whole program
    pub fn update(&mut self, path: &Path, source: Option<String>) -> Result<Invalidation>;
    pub fn transform(&mut self, path: &Path) -> Result<ModuleOutput>;        // per-file, Vite
    pub fn plan(&mut self, entries: &[PathBuf]) -> Result<Report>;          // build minus island builds, for explain
    pub fn explain(&self, query: &ExplainQuery) -> Report;
}
pub fn strip_types(root: &Path, path: &Path, source: &str, options: &Options) -> Result<ModuleOutput>; // differential baseline
pub struct ModuleOutput { path: PathBuf, code: String, map: Option<SourceMap /* v3 JSON */>, islands: Vec<IslandRef>, diagnostics: Vec<Diagnostic> }
pub struct BuildOutput { modules: Vec<ModuleOutput>, islands: Vec<IslandArtifact /* wasm bytes + glue */>, report: Report }
```

Problems in user code are `Diagnostic`s on the outputs (plain, serialisable data with
spans, rendered with `oxc_diagnostics`); `Err` is reserved for I/O, invalid config and
unreadable entries. The `Options` JSON schema is generated into
`schema/trioxide.schema.json`.

**Cross-stream seams** (S1 stubs, filled by later streams):
`trioxide_types::TypeOracle` (+ `NoopTypeOracle`), `trioxide_analysis::Facts` (tables keyed
by `NodeRef`/`SymbolRef`, each fact with a `Trust`), `trioxide_js::{Pass, PassManager,
FactSource}`, `trioxide_partition::Partitioner`, `trioxide_wasm::{IslandSpec,
IslandSource, IslandBuilder}` (plus `trioxide_wasm::toolchain` for `check-toolchain`).

**CLI:** `trioxide build [entries…] --out-dir dist [--watch]`, `trioxide transform <file>`
(stdout; it plans the program from the file first, so its passes have the facts `build`'s
have, but it builds no islands, so calls to island functions stay JS calls), `trioxide explain [target] [--entry <file>…] [--json]` (entries default to the
target's file), `trioxide check-toolchain [--json]`. `--config`,
`--root`, `--mode`, `--world`, `--trust-types`, `--no-wasm`, `--require-wasm`,
`--emit=js|rust|wasm|report|facts` (`--emit=facts` with `transform` prints the analysis facts
of that file: per function, class and node, with spans and trust levels),
`--color=auto|always|never`. A hidden `trioxide strip <file>` prints types-stripped-only output
for the differential suite. The CLI is the `trioxide_cli` library's `run(argv)`, which both the
binary and the napi binding's `runCli` call. Without `--config`, the config file is the nearest
`trioxide.json(c)` at or above the project root, stopping at the repository root (`.git`).
`--watch` polls modification times of every module in the graph plus the config and tsconfig.
`check-toolchain` uses `trioxide_wasm::toolchain`, the same probe the island builder uses.

**Native programs (experimental):** `trioxide native <entry> [-o <binary>]` compiles a program to
a binary through Rust; `--emit=rust` prints the Rust. The program is translated whole
(`trioxide_translate`), one to one, to calls of `trioxide_ecma`, which implements ECMA-262.
`node:http` servers that keep to a small subset are compiled with their types instead (below).

- Each operation is the abstract operation the specification names, in snake case: `a + b` is
  `js::add(&a, &b)?`, `for (const x of xs)` is `js::iterate` and `step_value`. Objects have the
  specification's internal methods and exotic objects override them.
- A Completion Record is a `Result`. `Completion` holds a value or a throw, so `?` means what it
  means in the specification. Code inside `try`/`finally` that `break`s, `continue`s or
  `return`s is a closure returning `StatementCompletion`, whose error is any abrupt completion.
- Memory is reference counted, so what isn't part of a cycle is freed at once, without pauses.
  Static analysis keeps variables off the heap (`trioxide_translate::analysis`): a variable no
  closure shares is a Rust local, one that is always a number or a boolean is an unboxed `f64` or
  `bool`, and closures hold a copy of a variable that never changes. Only one that changes and
  that closures share is a counted `Binding`. The check for use before initialisation is emitted
  only where it can fail. 32-bit integers stay integers from one bitwise operation to the next.
- What compilers for older engines and bundlers make of functions gets three things more. A `var`
  that is only used after its declaration in the block of that is a `let`
  (`block_variables.rs` in `trioxide_translate` and in `trioxide_analysis`, whose facts
  then don't include the `undefined` that nothing sees), also if it is declared again in other blocks, like the
  `i` of one loop after another. Eight or more captured variables of a function share
  one `Binding` (`Binding::scope`), so that a function captures one thing instead of dozens. And
  `arguments[i]` and `f.apply(x, arguments)` read what was passed, so the object for `arguments`
  is only made if something else uses it, or sloppy code assigns a parameter.
- `--train <command>` builds twice (`trioxide_native::training`): first with LLVM's counters, then,
  after the command has used that binary, with the profile. The counters are mapped into the
  profile's file, so a killed server leaves them too. The default build needs no training, and
  nothing in the translation depends on the profile.
- An object that doesn't escape is never allocated. The JS passes run over the program before it
  is translated, up to three times, with `inline-fn` and `scalar` on: inlining shows that an
  object stays in one function, and scalar replacement turns its properties into variables, which
  are then Rust locals. Setting a pass in `passes` applies here too. Errors come from the program
  as it was written. Objects that do escape are always on the heap.
- A top-level function that needs nothing from a call but its arguments is a Rust function, which
  calls of it by name call directly. What it takes and returns are `f64`s and `bool`s where every
  call and `return` agrees, and otherwise `js::Value`s, borrowed where the function doesn't assign
  the parameter. It has a function object only if something uses it as a value.
- So is a function declared inside another one, and an arrow function or function expression in a
  `const`, if the program only calls it. What it uses of the functions around it is passed before
  its arguments: a variable that never changes by reference or as a number, another one as its
  `Binding`. A variable that only such functions use stays on the stack if it never changes, or if
  it is always a Number or a Boolean, which is then in a `Cell`.
  A call counts as a use of all that the function captures, so a call that could come before the
  declaration of one of those still finds that out, and one that could come before the function's
  own `const` keeps it an object. So do `this`, `arguments`, `async`, generators, patterns and
  default values.
- A parameter that such a function only calls, or passes on to one that does, gets a function
  expression without an object: a Rust closure on the stack of the caller, which borrows what it
  uses (`trioxide_translate`'s `analysis/passed.rs`). The parameter is an `&impl Fn` where the types
  of the function are known, else an `&impl js::Callable`, which values are too. So `rustc` makes a
  copy of the function for each closure, where it can make the closure part of the loop that calls
  it. If a function passes closures of its own to itself, also through others, there would be no end
  to those copies, and the parameter is `&dyn` instead. Numbers and booleans
  that such functions change are in a `Cell`, and arrow functions borrow the `this` around them,
  except in constructors of derived classes. A function that is passed so can call such parameters
  of the function around it. It has an object if it is async, a generator or named, if it uses its
  own `this` or `arguments`, or if a function with an object needs the parameter.
- A call can pass such a function more arguments than it has parameters, if those are literals or
  variables that surely have a value. The callbacks of functions that were inlined, which
  `(0, () => …)` keeps nameless, are called directly too.
- So is a method of a top-level class, which takes `this` as its first parameter. `a.m(x)` calls
  it directly where the analysis proves which method that is: nothing overrides or replaces it
  for the objects that get there. Only the receiver is checked, for `null` and `undefined`.
- A call of a function that another module exports is direct as well (`crate::math::add_direct`),
  if neither module is in an import cycle, so that the function's module has been evaluated.
- An export that no other module imports is a variable like any other: only the program itself
  can import from its modules, the entry included.
- A function made at the top level can run no earlier than the next statement that calls
  anything. So classes that use each other in their methods, in any order, need no check that
  they are declared already.
- `new C(x)` of a top-level class without `extends` calls the constructor as such a function too,
  after `js::construct_with` made the instance. The analysis has to prove that only `C` gets
  there, and the constructor may not return an object.
- The translation reads the whole-program analysis of the program the passes left
  (`trioxide_translate::facts`). A value proven to always be a Number or a Boolean, such as a
  field or a parameter, is used as an `f64` or `bool` (`js::known_number(…)`), so operators on it
  are Rust's. Only `Proven` facts count: types that are just declared can be wrong at run time.
- A class is a Rust struct, and its instances are counted references to that, where nothing can
  tell the difference (`trioxide_translate::structs`). Its instances may only be in variables,
  those of closures and the top level included, in parameters and results of functions that are
  called directly, and in fields of other such classes, and the program may only read and assign
  their declared fields, call their methods, and compare them. Any other use, one that isn't
  recognised included, needs objects. A class that has other computed
  members or decorators, or whose private fields could be read before they exist, only has those. Private names need no checks at run time then:
  only instances of the class get to `a.#x`. The fields are `f64`s, `bool`s and references to
  other structs where all that is assigned to them is. The collector looks only at classes that
  can lead back to themselves (`trioxide_ecma::instance`), which is through a field that isn't a
  Number or Boolean where a closure holds their instances.
- Instances of a class can also go where any value can be, as in `Object.keys(point)` or a parameter
  that is `any` (`trioxide_translate::structs::opened`). The value is an object that stands for the
  instance (`trioxide_ecma::face`): its properties are the public fields, which it reads and
  writes in the struct, and its prototype has the methods. An instance has one such object at a
  time. It is freed with its last use and made again when it is needed, unless it has something
  that would be lost, such as an added property. Reading a field by a name that the program
  calculates (`point[key]`) finds the field without such an object (`js::get_named`). All other code uses the struct. Public methods can then
  be called with any arguments, and public fields can be assigned wherever the program assigns a
  property of that name to an object it knows nothing of. A method with such a name can be replaced for one instance too, by a
  property of the object, so calls of it go through the object. That isn't so if the program only
  assigns new objects and instances to that name, as those are for a field of something else. Assigning a value that doesn't fit the
  field's type, deleting a field or replacing any other method throws. A
  class and those that extend it share a struct, and have this together or not at all. An instance
  notes the order in which it gets the public fields that a method assigns first, or that
  something could look for before (`js::Late`), so that its object only has those, in Node's order.
  There is room for 16 such steps; a class with more, or one that extends a built-in, doesn't
  have this yet: its instances are objects as a whole then. If code copies the known properties of an
  instance (`{ ...point }`) and other code may have added one, it is an object too. Classes whose instances are thrown are put in
  objects as `structs/boxing.rs` describes, if that suffices.
- Object literals and the functions in them have this as well. One property may be assigned after an
  object was made, and gets its place in the order of keys then. Unknown code can call such a
  function with any arguments, so its parameters can be any value. A kind of object is an object as
  a whole if no typed code uses it, or if unknown code may delete its properties. If unknown code
  may assign any property, as `Object.assign(it, source)` does, its fields can hold any value.
  A method that uses `this` can be called on a copy of its object, as `{ ...object }` makes: the copy
  becomes an object of the same kind then (`js::method_receiver`). If the program could call it on
  anything else, it is an ordinary function (`structs/borrowed.rs`).
- A method that untyped code calls checks that `this` is an instance of its own class, not only of one
  that shares the struct, so `Child.prototype.own.call(new Parent())` throws.
- `it.#name` proves the class of any value `it`, since only instances have the name
  (`structs/claims.rs`). So a static method that gets its instance through untyped code uses the
  struct, after one test that throws what JavaScript does for other values. For a variable that never
  changes, that also holds for all its uses after the name's, and for those just before it if nothing
  in between can run other code. A proven instance goes to other code as the object that it is.
- A value of which nothing is known yet makes no struct an object until all else is settled.
- The class itself can be such a value too, as in `new Map([['circle', Circle]])`
  (`structs/class_values.rs`). It is the class object that goes with those objects, whose
  `[[Construct]]` makes a struct. It has to stay as it is declared, since code that knows the class
  calls its methods directly: classes that are values are objects if the program has a class that
  extends something it calculates (`Base => class extends Base`), or uses a `prototype` for more
  than a property of it, or changes the prototype of a class by name, as `super(…)` constructs what that is.
  Static fields that nothing assigns again and static methods without `this` are also shown on the
  class object, as constants, unless the program assigns properties of those names to other values,
  or looks at property descriptors; a class with other static members that is a value is an object. An assignment to a property with a
  calculated name is fine if no member's name starts as that one does, as in
  `theClass.prototype['isMobX' + name] = true` (`structs/named_writes.rs`).
- So is a class that extends Node's `EventEmitter` (`structs/emitters.rs`). The emitter's methods are
  JavaScript, get the object that stands for the instance, and keep it from then on. Its
  constructor only runs when that object is made, unless it gets options or the program mentions
  `captureRejections`. So an instance that nothing listens to or emits from costs no more than
  another. A class that calls such a method by `super`, or has a field with the name of one, stays an
  object.
- So is a class that extends `Map` or `Set` (`structs/kept.rs`). The struct has a field with a
  collection of its own, whose keys and values have Rust types like those of `new Map()`. The
  language's methods, called on an instance or by `super`, are those of that collection, and a
  method that the class overrides is called directly. No object can stand for such an instance, so
  the class stays an object if something needs one, like `console.log(it)` or a parameter that also
  gets other `Map`s.
- A class that extends `Array` holds a typed list in the same way. Where `map`, `filter` and the like
  make an instance of the class, the struct is a plain list, if making one does nothing else
  (`note_species`) and the program neither prints the result nor tests its class.
- `new` of a value that can only be one of certain classes, as in `new makers[kind](size)` with
  `const makers = { circle: Circle, square: Square }`, compares it with each of them and calls that
  class's maker directly (`new_of_value` in `lower/expression.rs`). The result is an instance of the
  nearest class that they share.
- A constructor that only passes its arguments on, which TypeScript writes for targets before ES2022
  (`constructor(..._args) { super(..._args); … }`), takes the parameters of the one it calls
  (`trioxide_translate`'s `forwards.rs`).
- `Object.defineProperty(this, "size", { …, value: 0 })` and `__publicField(this, "size", 0)`, which
  TypeScript and esbuild write for a field for those targets, become fields again before anything
  else, and so do private members: `__classPrivateFieldGet(this, _Queue_items, "f")` is
  `this.#items` again, without a `WeakMap` (`older_fields.rs`). If anything else uses the
  `WeakMap`, or a property isn't made like a field's, that stays as it is.
- A field that only code outside the class assigns, and that TypeScript erased, is a late field too.
  If two classes that extend one have it, it moves to that one.
- Functions among the arguments of `super(…)` may use `this`, which they see once it returns.
- Functions that the program never calls don't keep a class an object.
  Nor do calls of methods on a class that nothing makes instances of: they throw, as nothing gets there.
- A field of an object literal's struct that nothing assigns once the object is made is a plain Rust
  field, not a cell (`Field::is_fixed` in `trioxide_translate`'s `structs.rs`), and so is the
  vector of a list that nothing adds to or removes from. What is in such a field is borrowed for as long as the
  variable that leads to it stays the same, so `const left = node.left` counts no reference
  (`Lowerer::borrowed`). Objects can only lead back to themselves through a field that something
  assigns later, so the collector leaves out kinds without one. A long chain of
  them is freed by a loop (`js::Nested`), not by Rust's recursion.
- A variable at the top of a module that only ever holds a class (`const C = class {}`, or `var` as
  bundlers write it) becomes the declaration of that class (`trioxide_translate::class_variables`),
  unless the class has another name. What was a `var` still gives `undefined` before it runs, and
  such a class has objects if anything could see that.
- A generator method of such a class is an `async` function that a call puts into a generator
  object. A class can have `[Symbol.iterator]()` and `[Symbol.asyncIterator]()` too
  (`structs/iterables.rs` and `lower/iterables.rs`). `for`-`of`, `...`, `yield*`, destructuring,
  `new Map`, `new Set`, `Array.from`, `Object.fromEntries` and `Promise.all` call them directly,
  and go through what they return as JavaScript does, except that no object is made for each
  result of a generator whose `next` is the original one. That holds for all generators.
  Methods for `Symbol.dispose` and `Symbol.asyncDispose`, which `using` calls directly,
  `Symbol.toPrimitive` and a getter for `Symbol.toStringTag` are possible as well. An instance with
  the last two is still converted through its object.
- Such a generator has no object at all where a direct call of its function, or an instance with
  the method, is all that `for`-`of`, `yield*`, `...` in a list or a call, or `Array.from` goes
  through. A loop holds the generator's future itself and polls it for each value
  (`js::Generation`), and leaving the loop resumes it with a `return` completion, for its `finally`
  blocks. The code of `yield* walk(node)` runs as part of the generator around it, with that one's
  coroutine. Generators that go through others of themselves are boxed. If that holds for all calls
  of the function, instances and other structs that it yields go to the loop as they are
  (`js::Yields`, `structs/generators.rs`), and one that yields for another yields the same type. A
  loop's pattern then takes them apart as a declaration would. Other values that a generator yields
  are any value on their way. A program that can reach
  what generators inherit (`Changes::generators`) makes the objects.
- `for await` over a call of an async generator does the same (`js::AsyncGeneration`). The
  generator's code suspends with the coroutine of the loop, so what it awaits, the loop's function
  awaits. A value it yields is awaited first, so only instances without a `then` go as they are.
  `yield* walk(node)` in an async generator runs that code as part of it as well
  (`js::Coroutine::async_delegate_to`).
- `yield*` of a list, `Map` or `Set` that is a struct goes through it without an iterator, and what
  it holds gets to the loop as it is (`yield_items`, `async_yield_items`). In async generators,
  arrays are gone through without `%AsyncFromSyncIteratorPrototype%`.
- What makes text or a number of an instance (`${point}`, `"" + point`, `a < b`, `String(point)`,
  `-money`) calls its `toString()` or `valueOf()` directly, after both operands are evaluated, if
  the class has that and it returns a String, Number or Boolean.
- A class and those that extend it are one struct (`trioxide_translate::structs::families`). It
  has the fields of all of them, and a number that says which class an instance is of, so a
  variable for instances of the parent can hold those of its children as they are. A call of a
  method is direct where every class that the program makes instances of has the same one, and
  otherwise a `match` on that number. So is `instanceof`. `super(…)` and `super.m()` are direct
  calls. One use that keeps the objects of one of the classes keeps those of all, and so does a
  constructor that doesn't start with `super(…)`, `super` in an arrow function, or a child that
  makes a field of a method. A class that extends anything else, such as `Error`, has objects.
- Classes that extend nothing in common but meet in a variable, field, list or result, as those
  that implement one interface do, are one struct too, as if they all extended a class without
  properties. The analysis starts again when it finds two that meet. Methods dispatch on the class
  as they do there; a property can be a field in some of them and a getter in others, `?.()` gives
  `undefined` for those without the method, and `"name" in object` compares the class.
- A generic class or function that is used with several types is copied for each of them, as Rust
  does (`trioxide_translate::copies`). `Queue<Job>` and `Queue<string>` are then two structs with
  fields of one type each, and the jobs don't have to be objects. The JS passes have removed the
  types by then, so only the names of what has type parameters are taken from the source
  (`trioxide::generics`). Nothing says what is generic in JavaScript, so there every class, and
  every function with parameters, counts as that. Each call, `new` or `extends` of those gets a copy of its own at first, a
  class or function called `02.Queue`. Copies whose fields, parameters and results have the same
  types after an analysis become one again, and so do those whose instances meet in a variable or
  are seen by untyped code. Then the analysis runs again. If a class would stop being a struct,
  its modules get no copies. What the program uses in any other way, such as a class as a value,
  isn't copied, and neither is what is used in more than 24 places.
- Finding the types of structs goes through the program until nothing changes, and again from the
  start for each struct that turns out not to be possible. `structs/units.rs` notes which types each
  statement and method depends on, and leaves out those for which nothing changed. It only ends
  after going through everything once more. Functions given to methods such as `map` count as called
  directly at first. Those that something else than a list gets need objects, which the rest of the
  analysis has to know, so it stops there, and goes on with what it knew before (`structs::Earlier`).
- A constant function is either called directly, or a value of a kind of which all calls are known.
  One that its module both calls and passes on would be an object that anything can call, and what
  it returns would have no type. After the JS passes, `trioxide::called_and_passed` makes two of it:
  `const spare$own = () => row; const spare = () => spare$own();`, where calls in the module run the
  first (`shared_name` in `declared.rs`). It leaves out functions with default values, patterns or a
  rest parameter, and programs that read the text of functions.
- `if (!count.ok) return count;` passes a `Result<number>` on as a `Result<Item>`. That would make
  both one struct, with a `value` that is a number or an item. `trioxide_translate::narrowed`
  returns `{ ok: false, error: count.error }` instead, as Rust code has to. It finds the tests that
  hold where a variable is returned, assigned or yielded, and which object literals of the program
  pass them. If those have different properties, it asks for their tag. It leaves objects alone that
  the program changes, compares with `===`, uses as keys or shows to untyped code, for which a new
  object would be another one, and undoes everything if that makes no more structs.
- A function with a parameter that can be anything, but on which it only calls methods that a single
  class of the program has, like `$$renderer.component(…)`, starts with `instanceof` for that class
  and has a copy of its code for instances (`trioxide_translate::guesses`). The analysis runs again
  then, and everything is typed there. Only classes count whose instances are structs that untyped
  code sees, for which the test is a comparison. Names that arrays and other objects of the language
  have too, such as `push`, say nothing by themselves. If a guessed class stops being a struct, the
  copies are taken out again.
- `add(items: Item | Item[])` that asks `Array.isArray(items)` gets a copy for calls that pass an
  array and one for those that pass anything else, `add$array_l` and `add$array_o`, in which the
  test is `true` or `false` (`one_or_many.rs` in `trioxide`). So `items` has one type in each, and
  the items can be structs. That happens before the JS passes, while TypeScript still knows what
  each call passes, and also for functions that pass such a parameter on. Calls for which it
  doesn't know use the original. Methods are only copied if no other object can stand in for one of
  their class, functions only at the top of a module, and nothing of a module whose exports the
  program can list is copied for other modules.
- `groupBy(rows, "city")`, where `groupBy` reads `row[key]`, calls `groupBy$key_1_city` instead, a
  copy with `row["city"]` (`named_keys.rs` in `trioxide`). A property that is only known when the
  program runs could be any of an object's, so the rows would have to be objects. This needs no
  types: it is for parameters that nothing assigns, used as the name of a property or passed on to
  such a one, and calls that pass a literal. It goes on for a few rounds, because what a copy
  passes on is a literal as well. A function that gets more than 8 names has no copies, as it
  probably looks something up in a dictionary. Functions that use `arguments` have none either.
  Only messages of errors tell the difference: `row.city is not a function` instead of
  `row[key] is not a function`.
- `class Player extends Named(Entity)`, where all that `Named` does is return a class that extends
  its parameter, extends a class that is declared right before it instead, `Named$mixin_0`
  (`mixins.rs` in `trioxide`). Each call makes a class of its own in JavaScript too, so only its
  name differs. Programs that could see that, because they ask for prototypes or use `Player` as
  a value, stay as they are. The function can be in another module if the class uses none of that
  module's variables.
- Three more things are written as other TypeScript before the JS passes (all in `trioxide`), as the
  types that they need are gone later:
  - `Object.groupBy(items, key)` and `Map.groupBy` become calls of a function of the module that does
    what the specification says, one for each call (`groups.rs`), unless the program changes them.
  - `const { [id]: _, ...others } = items` becomes `const others = { ...items }; delete others[id];`
    (`omitted.rs`), as dictionaries have operations for that. If something uses `_`, that is read
    first, which only programs without getters in objects and without proxies can't notice.
  - A function whose declared result can't be `undefined` or `void`, and that ends with a `switch`
    without a `default`, gets a `throw` after that (`complete.rs`). With `strictNullChecks` it only
    type checks because TypeScript knows that the `switch` has all cases.
- `Object.create(null)` makes a dictionary like `{}` does, which has no inherited properties. An
  object literal is a dictionary too if it meets one, as in `{ items: {} }` and later
  `{ items: { ...state.items, [id]: item } }`, and all its properties could be values of that.
- The constructor of an object can be the key of a `Map` or `Set`, as in
  `parts.set(part.constructor, part)`. It may come out again somewhere else, so built-in classes
  only count as unchanged if nothing in the program does more with a `prototype` than to read it,
  or assigns a property called like one of their functions, such as `from` (`intrinsics.rs`).
  Doing that to a class or an object that the program names is fine.
- `new this.constructor(…)` makes structs. The classes that the object can be of are then
  constructed with any arguments, which are checked (`structs/class_values.rs`).
- Static members are functions and variables of the module (`trioxide_translate::statics`), if the
  program uses the class for nothing but `new`, `extends`, `instanceof` and those members, and
  mentions `constructor` as a property only to compare it or read its `name`.
  `static { this.count = 0; }` and `C.count = 0;` right after the class, which TypeScript makes of
  static fields for targets before ES2022, count as such members.
  So does a field that only assignments in the class's module make, as `static instance?: C` is for
  those targets: it is `undefined` until then.
  `C.count` is then a variable called `C.count`, which no other can be, and `this` in static code
  is `C`. Other modules import the functions, and read a field through a function that returns it.
  Fields are `undefined` before the class gives them a value, not in a dead zone: a variable
  whose type says otherwise throws. A static block without `var` is a block after the class.
- A `return` within `try` or another part of a function that is a Rust closure or `async` block
  leaves its value in a variable of the function, `returned`, if the function is called directly
  and its result is not just a `js::Value`. So such a function can return an instance too.
- A public field that the class doesn't declare, but that its methods assign to `this`, is a field
  of the struct, `undefined` until then. TypeScript leaves `x: T` and `declare x: T` out of the
  class for older targets.
- A property that is read of object literals none of which has it, such as an option that no caller
  gives, is `undefined`. `config.cache || new Cache()` is then always the new one.
- Reading what an object inherits from changes nothing (`trioxide_translate::reads`). So helpers
  that ask whether something is a plain object, by its prototype and `constructor`, don't keep
  arrays and object literals from being lists and structs. The prototype may be in constants and
  passed to functions of the module, if all that is done with it there is to compare it, to test
  it, or to read its properties.
- `this.m.bind(this)` is an arrow function that calls `this.m` and has the bound function's name and
  `length` (`trioxide_translate::bound_methods`), if the class has the method and nothing in
  the program assigns or declares a field of that name. A
  constructor's `this.m = this.m.bind(this)` does nothing in a class that is a struct, because
  taking the method from an instance keeps the objects anyway.
- A property name in quotes that is an identifier (`"x": 1`, `["x"]`) is that identifier
  (`trioxide_translate::keys`), as minifiers and generated code write either.
- A parameter's default value moves into the body (`x = 1` becomes `x = .default === undefined ? 1
  : .default`), if no later parameter is mentioned in it, and the function can then
  be called directly. Its `length` still leaves the parameter out.
- A constant that holds a function is called directly if the program does nothing but call it and
  no call can come before it is there, by other modules too if it is exported.
- A function inside another that is both called and used as a value is two (`called_values.rs`): the
  calls go to a Rust function, with types, and what is used as a value is a function that calls it. That
  isn't done if it uses its own `arguments` or `this`, has defaults or a rest parameter, is reassigned, or
  captures nothing, as an object can then call the Rust function as it is.
- `list.map(parse)` is `list.map((text) => parse(text))` where the program shows which function
  `parse` is (`trioxide_translate::named_callbacks`), which the next points then make a closure of.
  For a parameter `test`, `list.filter(test)` in TypeScript is
  `list.filter((it, index, all) => test(it, index, all))`, and a closure without `all` if none of the
  functions it can be takes that many. Not for `sort`, which can be given `undefined`, nor for names of
  methods that the program's own classes and objects have, as those could keep the function.
- An inlined method reads its receiver's name first, for the error if that isn't initialised, and
  then uses the name again instead of a temporary.
- Code that runs before a class's declaration can use a class that is a struct: `new`, `instanceof`,
  `extends` and calls of its static methods then check a flag of the class, and throw as they do
  in JavaScript. There is no flag if nothing can be that early. A function written above the class
  that calls nothing until then doesn't count: neither do tables of functions, static members
  that are functions, or what TypeScript makes of a namespace of functions (`is_quiet` in
  `analysis.rs`).
- `Object.assign(target, source)` assigns fields if both are structs and every property of
  `source` is a field of `target` (`Walker::walk_assign`). A property that some sources lack only counts if it isn't
  `undefined`, so nothing may give it that. A setter, or any other use of `Object.assign`, keeps both objects.
- `it.constructor.name` of an instance is the name of its class, as a text of the program.
- A function with a rest parameter that the program does nothing with but call takes a list, which
  its callers make (`trioxide_translate`'s `rests.rs`): `sum(a, ...others)` is `sum([a, ...others])`,
  in other modules too. Its elements are then followed like those of any other list.
- A method or constructor with a rest parameter is called directly too, by the class or by code that
  knows only its type (`Direct::rest`). Its last parameter is an ordinary array, which the call makes
  of the other arguments. An argument like `...values` can only be among those: `super(...args)`
  passes a constructor's own rest parameter on, but `new Point(...pair)` for two plain parameters
  makes the class an object, as it isn't known how many of them it gives.
  If all that calls pass for it are instances of one class, or values of one primitive type, each
  call makes a typed list of them (`Walker::pass_rest`), so the class can be a struct. `...items`
  among the arguments has to be a typed list for that. A parameter that `slices` keeps without an
  array only becomes a list for instances.
- A pattern in an object pattern is taken apart by a declaration of its own, in the same order
  (`patterns.rs`): `const { a: { b }, c } = it` is `const x = it, { a: y } = x, { b } = y, { c } = x`.
- An assignment that takes an object apart, as a statement whose targets are variables or fields of
  `this`, becomes such declarations too: `({ a: x, b: y } = f())` is
  `{ const s = f(), { a: v } = s; x = v; const { b: w } = s; y = w; }`.
- Modules use each other's structs (`crate::vector::Vector`): the instances are followed through
  all modules that import from each other at once. Namespace objects (`import * as`, `import()`)
  keep the objects of what they give access to. In an import cycle, imported functions and
  classes are still called directly, but the class's own dead zone is checked where a module of
  the cycle could use it before it is declared. A constant that holds an instance can be exported,
  and `export default x` of a constant exports the constant itself
  (`trioxide_translate::default_exports`).
- An array of such instances, of Numbers, or of any other values is a list, a struct around a
  vector of them that can also shrink and grow at the front (`trioxide_ecma::list`), if the program only reads and assigns its elements by a proven Number,
  reads `length`, asks with `in` for an index, goes through it with `for`-`of`, and calls `push`,
  `pop`, `shift`, `unshift`, `splice`, `concat`, `at`, `indexOf`, `includes`, `slice`, `fill`,
  `reverse` and, except for instances, `join` and `sort` without a function. Its elements can be
  assigned with `+=`, `??=` and so on. The methods that return changed copies (`with`, `toSorted`,
  `toReversed`, `toSpliced`), `lastIndexOf`, `flat` of a list of lists, `[first, ...rest] = list`, and
  loops over `list.entries()` and `list.keys()` work as well. A list that would hold instances and other values makes
  objects of the instances (`Walker::check_list`), and stays a list. Assigning its `length` works too,
  and one that isn't 0 may leave holes. It can be spread into another array literal, into `push`,
  `unshift` and `splice`, and into `Math.max` and the like (`trioxide_ecma`'s
  `list/changes.rs`). What it is spread into or concatenated with is the same kind of list. `map`, `filter` and the like count too where the pipelines pass makes loops of them,
  which for native programs includes a `map` alone. `new Array(length)` makes a list as well.
- What is in a field or a list is looked at where it is stored if only a part of it is needed, as
  in `rows[i][j]`, `node.left.key` or `names[i].length` (`Stored` in `trioxide_translate`'s
  `lower/mod.rs`). That saves a copy and counting a reference. Nothing that runs in between may
  be code of the program, which could change what is stored.
- `[a[i], a[j]] = [a[j], a[i]]` assigns through constants and makes no array
  (`trioxide_translate`'s `patterns.rs`), if the program can't change how arrays are iterated.
- What only ever holds integers is an `i64`: a variable such as a counter, an index or a sum of
  lengths, a field of a struct, a parameter or what a function returns (`trioxide_translate`'s
  `integers.rs` and `analysis/ranges.rs`). Their ranges depend on each other, so they are found
  for the whole program at once: each starts empty and grows until it holds everything the place
  is given. The analysis gives the range of a value up to 2^53. Beyond that the translation
  follows sums itself, and code whose result can get that large rounds it as a Number would be.
  `-0` is no integer, so what could be `-0` stays an `f64`, and so does what comes from outside,
  such as `JSON.parse`.
- A `BigInt` below 2^62 needs no memory of its own (`trioxide_ecma`'s `bigint.rs`). One in such a
  place whose range is known is a plain `i64`, `u64` or `i128`, whichever is the smallest that
  holds the range (`trioxide_translate`'s `bigints.rs`). As sums have no end, the range of what
  is only added to is what 2^53 additions can reach, which no program has the time for. What
  `BigInt.asUintN(64, …)`, `asIntN` or a mask keeps only needs the lowest bits of its operands,
  so that is calculated with wrapping operators on `u64`s, however large the `BigInt`s would get.
  Those with no such range, such as a factorial, can be of any size.
- A function in the source that a call passes to `forEach`, `some`, `every`, `find`, `findLast`,
  `findIndex`, `findLastIndex`, `map`, `flatMap`, `filter`, `reduce`, `reduceRight`, `sort` or
  `toSorted` of a list becomes a Rust closure and has no
  object (`trioxide_translate`'s `lower/callbacks.rs`). Its code uses the variables around it,
  which stay on the stack, and `this` directly, as nothing calls it once the method is done.
  `map` makes a list of what the function returns, if anything is known of that, and `flatMap` does
  if that is always a list. `list.map(…).join(", ")` makes no list if the function returns primitive
  values: the closure adds each to the text (`js::JoinedText`), and of a template literal each part.
  A last parameter can get the list itself. `Boolean`, `Number` and
  `String` count as such functions (`global_function` in `statics.rs`). Functions
  that are async or have patterns, default values or `var`s stay
  objects, and so does the array. The analysis first takes every such function for a closure,
  and starts again without those that anything else than a list turned out to call.
  Such a method can also be given a function without an object from anywhere else: what another
  function returned (`sort(by('name'))`), a field or an element of a dictionary. The closure calls
  that then, and what the list passes counts like what calls pass (`walk_given` in
  `structs/functions.rs`). `reduce` keeps what it has so far in the type of the first parameter.
- `join` of a list of instances calls their `toString()` directly, so
  the list and its elements can be structs (`element_texts` in `structs/iterables.rs`).
- What only ever holds a few literals (`'asc' | 'desc'`), or tells the kinds of a union apart
  (`{ kind: 'num', … } | { kind: 'op', … }`), is a small number (`js::Tag`): fields, variables,
  parameters, results, elements of lists, and the keys and values of `Map`s, `Set`s and
  dictionaries (`Record<Direction, number>`). That is found over the whole program from the
  literals that go there, not from declared types, by `structs.rs`, and `analysis/tags.rs` picks
  what the translation can store so. Comparing it with a literal, or a `switch` on it, compares
  numbers, so rustc makes a jump table; anything else reads its text from a table. Looking for
  any other String among them (`DIRECTIONS.includes(text)`) looks for its number first.
- A loop that reads code units of a string that stays the same (`text[i]`, `text.charCodeAt(i)`)
  finds out before it starts how the string keeps them (`lower/views.rs`). `bounds.rs` finds the
  reads whose index the program compared with `length`, which can't be `undefined` or `NaN`, and a
  variable that holds one such character (`const c = text[i]`) is a `u16` until something needs a
  String.
- A `Value` is two registers: its variant, and 8 bytes that are an integer or a pointer in
  every variant (`js::Number` keeps an `f64` as its bits). With an `f64` or a `bool` in a
  variant, rustc copies values through memory in overlapping pieces, and the processor waits
  for each to be written: small loops then take 2 to 6 times as long.
- A String whose type is known is a `js::JsString`, in variables, parameters, results, fields and
  lists, and not a `Value` that holds one. Its `length`, elements, comparisons and most methods
  are calls of Rust methods (`trioxide_ecma::text`), if their arguments have the right types too
  and nothing can change `String.prototype` (`trioxide_translate`'s `strings.rs`). A chain of `+`
  and a template are one `js::concat` of their parts, which measures them first and copies each
  once. A text of more than 128 code units at the start is kept apart from what is added to it.
- `text[i]`, `text.charAt(i)` and `text.charCodeAt(i)` compared with a literal compare code units,
  without making a String. `parseInt`, `parseFloat`, `Number(text)`, `Number.isInteger` and the
  like are direct calls, and so is `test` of a regular expression without the `g` and `y` flags
  that is a literal or a constant (`trioxide_translate`'s `globals.rs`), if the program can't
  replace them. It only remembers the match if the program could read `RegExp.$1`.
- A list without holes also notes where its elements are and how many there are, next to the borrow
  count and not behind it (`list/view.rs`). So reading or assigning an element that exists takes
  one comparison. Anything that can move elements notes that again when it is done.
- `text.replace(/pattern/, …)` and `replaceAll` with a literal make no object for the pattern. The
  receiver can have any type: one that turns out not to be a String gets its own method called.
- `Object.keys`, `values`, `entries`, `getPrototypeOf`, `getOwnPropertyNames`, `getOwnPropertySymbols` and
  `hasOwn`, `Array.isArray`, `Object.prototype.toString.call` and `Object.prototype.hasOwnProperty.call` are
  direct calls for values of any type (`trioxide_ecma::builtins::direct`), unless the program can
  replace them. What `Object.keys` returns is a list of Strings, like that of `split`. Calls through
  variables that only ever hold such a function, as after `var isArray = Array.isArray` or
  `const { hasOwnProperty } = Object.prototype`, are the same calls (`natives.rs`).
- `view.getInt32(…)` and the like give a Rust integer where the program just made `view` or TypeScript
  declares it to be a `DataView`.
- `date.getTime()`, `date.getMonth()`, `date.toISOString()` and the like give a Number or String of
  Rust where TypeScript declares a `Date` or the program just made one (`known_dates.rs`). They go
  through `js::Date`, a type for a value that should be a `Date`, as `wasm_bindgen` has them for
  JavaScript's classes. While nothing changed the object or `Date.prototype`, they call no function.
  Anything else, such as an instance of a class that extends `Date`, has its methods called as usual.
  Variables, parameters, results and fields hold such a value as a `js::OwnDate`. One that typed code
  made is only a time until something needs an object, and is that object from then on.
- Rust types for values, whether written by hand for a built-in class or generated for a
  program's own, implement `js::JsValue`, and `js::JsObject` if all their values are objects
  (`js_value.rs` in `trioxide_ecma`). They only become a JavaScript object once something needs one.
- The element type of a typed array is known where the program creates it, or where TypeScript
  declares a variable, parameter or field to hold one. The array stays a JavaScript object, but
  `a[i]` and `a[i] = x` look at its bytes directly (`trioxide_ecma::builtins::typed_element`),
  after one check that it is such an array whose elements are all there. Anything else, such as
  a detached or resized buffer, takes the usual way. `a[i]` is an `OptionalInteger` for elements
  of 8 and 16 bits, with a range of its own, and an `OptionalNumber` for others. `a.length` is
  direct too, while nothing on the way to the prototypes' own `length` replaces it.
- `Math.fround(x)` is `f64::from(x as f32)`, so rustc calculates with `f32`s where it can prove
  the result the same. A constant that holds a function of `Math`
  (`const fround = Math.fround`, `const { sqrt } = Math`) is called like the function itself
  (`analysis/math_names.rs`).
- An element of a list of Numbers takes 8 bytes, and reading one gives an `OptionalNumber`: an
  `f64` with a NaN of its own for `undefined`, so that `ToNumber` is free. Where every value that
  the program puts in a list is an integer of 32 bits above -2^31, an element takes 4 bytes, and
  -2^31 stands for `undefined` (`OptionalInteger`, whose range `analysis/ranges.rs` finds like
  those of variables). Only Booleans take 1 byte
  each (`OptionalBoolean`), and only Strings 8 (`OptionalString`). One of a list of other
  values is a `Value`, of 16 bytes. Variables, parameters, results and fields that are always a
  Number, Boolean or String, or `undefined`, have those types too, so `T | undefined` from
  TypeScript is as cheap as an `Option`. `??`, `?.`, comparisons with `undefined` and conditions
  are Rust `if`s over them. `T | null` is a `Value`. All array literals
  that can end up in one place are one kind of list. A program that can get hold of `Array.prototype` or
  `Object.prototype` to change it has no lists (`trioxide_translate::intrinsics`). Comparing
  a prototype, asking for the names of its properties, and comparing a key with `'__proto__'` are
  no ways to change it, nor is keeping one in a constant that is only used like that.
- An object literal makes a struct too if all its properties are `name: value`, and the module
  only reads and assigns those of the object. All literals that can end up in one place are one
  struct, with the properties of all of them. A declaration can take an instance or such an
  object apart, if its pattern gives properties to variables, also with default values. A literal
  can spread such an object, which copies the fields. If some objects of the kind lack a property,
  which isn't the same as `undefined` there, and the literal had one of that name before, it stays
  an object. Other patterns, computed keys, and passing it to a function that
  isn't called directly keep it an object. So does any way for the program to change
  `Object.prototype`.
- Where the literals of one kind of object give it different properties, as those of a tagged union
  do (`{ kind: 'num', value } | { kind: 'op', op }`), the struct has a Rust enum with a variant for
  each (`trioxide_translate`'s `analysis/variants.rs`). A property that tells them apart by itself
  isn't stored, as the variant says what it is. Fields that all objects have, and those that something
  assigns later, stay in the struct. So does the tag if anything can change it. Reading a
  property that the variant lacks gives `undefined`, as in JavaScript, so no proof of the variant is
  needed. There is an enum only if it takes no more space than all fields next to each other.
  `JSON.stringify` and `console.log` match on it, and know from the variant which properties
  an object has, in which order.
  So does `'error' in result`, for unions that only their properties tell apart. If a literal
  doesn't say for good which properties its objects have, as when a missing one is assigned later,
  an object that `in` searches is a dictionary.
- What holds objects of one kind besides Strings, Numbers, Booleans, `null` or `undefined`
  (`string | Element`) is a Rust enum (`js::Mixed<T>`, 16 bytes) with a variant for each: variables,
  parameters, results, fields, elements of lists, and what is in a `Map` or `Set`. Which places
  hold such unions is found from what goes there. A program asks for the object's properties only
  after it found out that it has one, so `structs/narrowing.rs` follows what `typeof`, `instanceof`,
  `Array.isArray`, comparisons, conditions, `switch`, loops and early returns say about variables
  and about properties such as `this.next` or `node.left`. It forgets that when something assigns
  the variable or a property of that name, and what it knows of properties at every call.
  TypeScript doesn't do the latter, so a program that relies on a property staying the same
  over a call keeps these objects dynamic. So do `??=`, `||=` and `&&=` of what a getter returns.
  Closures share such a variable as a `js::Binding`, like one that holds instances and changes.
  Of `this` in a struct's method, and of a variable that holds an instance and never changes, a
  function holds the instance itself (`trioxide_ecma::closure::Kept`), so an arrow function that
  uses `this` costs no more than in a method of an object.
  A constant that starts with a literal of an object or list, or with `new`, can also be used by
  functions made before that, such as the object's own: reading it too early throws the
  `ReferenceError` that Node throws. Of a Boolean, the analysis knows whether it can only be `false`
  or only `true`, so `if (retry)` leaves the object in `false | { times: number }`.
- An object literal that is used with names that aren't known, as in `counts[word] += 1`, is a
  dictionary with a Rust type for its values (`trioxide_ecma::record`, keys in JavaScript's
  order), if the program only reads, assigns, tests and deletes entries, and goes through it with
  `for`-`in` or `Object.keys`, `values` and `entries`. Reading `counts["valueOf"]`
  or another name that every object inherits throws a `TypeError`, as what JavaScript finds there
  isn't of the declared type. An array literal that is used with
  different types in fixed places, such as an entry, is a tuple, a struct with a field for each.
  Both start as an ordinary struct or list in the analysis. The use that needs the other form
  turns them, and the analysis starts again (`trioxide_translate`'s `structs/dictionaries.rs`).
  If the properties have several types and the program only reads them that way, as in
  `rows.sort((a, b) => (a[by] < b[by] ? -1 : 1))`, the object stays a struct. A Rust function
  compares the name with those of the fields and returns that field's value.
- `text.split(separator)` with a String or a regular expression literal without the `y` flag makes a list of Strings.
- A function that is kept in a variable, a field, a list or a `Map`, or passed on, is a struct with
  a pointer to its code and what it captured (`trioxide_ecma::closure`), if the program only calls,
  compares and tests it. Calls go through the pointer with the Rust types of the parameters and of
  the result, joined over all functions that can be there (`trioxide_translate`'s
  `structs/functions.rs` and `lower/closures.rs`). Reading its `name`, `typeof`, `call` and passing
  it to something unknown need an object, as does `this`.
  An async one is such a struct too: its parameters keep their types, and the coroutine holds what
  it borrows. `await f(…)` of one makes no promise: the code pointer returns the body
  (`js::Called`), which runs in place of the caller until it ends, and the microtask queue takes the
  same turns. Bodies that await each other are a stack of which only the last is resumed. A
  function that only returns such a call, as `() => next()` does, passes the body on.
  If all functions of such a kind are async or return a promise as below, and what they return can't
  have a method `then`, the kind says what the promises are for (`settles` in `structs.rs`). Then
  the pointer returns a `js::CalledAs<T>`, and the result keeps its Rust type. It is awaited in
  place, or becomes a `js::Task<T>` for a constant or a `Promise.all(…)`.
  A parameter that a function only calls, or passes on to one that does, can also get functions
  that the program knows nothing of: those become such a struct, whose code calls the value
  (`structs/foreign.rs`). That follows a function through calls of methods by their names, and a
  function expression that goes to any value doesn't untype others of its kind. A call on what has
  no value yet says nothing about its arguments until all that is opened is known (`Idle`): untyped
  code may call the method that it is in.
- `await f(…)` of an async function that can be called directly runs its body as part of the
  caller's coroutine (`Coroutine::call`), and then waits for the one turn of the microtask queue
  that the promise would take. So there is no promise and no second coroutine, and other code runs
  in the same order as in JavaScript. The result keeps its Rust type. Calls without `await` make a
  promise as before, and so do results that can have a method `then`
  (`trioxide_translate`'s `structs/awaiting.rs` and `lower/awaits.rs`). The bodies of functions that
  can call themselves are a stack too (`Coroutine::call_recursive`), so going on with one takes as
  long however deep it is.
- `await Promise.all([f(a), g(b)])` makes no promise objects either. Each call of such an async
  function starts its body in a coroutine of its own, whose promise is a `js::Task` that only the
  waiting code has (`trioxide_ecma/src/task.rs`). Its result keeps its Rust type, so instances can
  go through it and their classes stay structs. The jobs are the promises' in the same order. An
  element can be any other value, too. If nothing handles a rejection, or a function returns
  something that can have a method `then`, the task gets a real promise, which it follows. Programs
  that use `Promise` as a value or change `Promise.prototype` get promises as before
  (`Changes::promises`). `await Promise.all(list.map((it) => f(it)))` is the same for a typed list:
  the closure returns tasks (`js::Tasks`), and what they are for goes into a list of its own type.
  An async arrow function there is a coroutine for each element, which has a copy of what the
  function captures (`async_closure` in `lower/closures.rs`).
  A constant whose value is such a call holds the task, if only `await`s and awaited literals in the
  same function use it (`held` in `structs/awaiting.rs`, `Coroutine::task`).
  An async function that returns the promise of such a call, or of a `Promise.all(…)`, waits for it
  in the same way, one job later, unless a `finally` or an iterator still has to run (`late` in
  `analysis.rs`, `Coroutine::task_late` and `all_late`).
  A function or method that isn't async, but always returns such a promise, is a Rust function that
  returns the `js::Task` (`find_passing` in `analysis.rs`, `Direct::passes`). A `Promise.all(…)` in it
  is a task that settles with its last element (`Task::all`). Where something else than an `await`
  gets the promise, an object follows the task without a job in between (`Task::object`).
  The collector sees what a settled task still holds through `js::reports!` (`Task::tracing`).
  Promises that programs keep in variables, fields, lists and `Map`s, or that several `return`s give,
  are of a kind, as what object literals make is (`structs/promised.rs`, `Form::Promise`). If the
  program only awaits and compares those of a kind, also with `Promise.all(list)`, then each is a
  `js::Promised<T>`, the same as a task but shared. `Promise.resolve(value)` makes one too.
  `promise.then(…)`, `catch(…)` and `finally(…)` of such a promise return one of a kind of its own, for
  what the functions return (`structs/deriving.rs`, `lower/deriving.rs`, `Task::derive`). The functions
  are of a kind too, or any value: then the promise that the call returns is for any value.
  Anything else gives the kind up, and its promises are objects.
  Other calls of `Promise.all` make one promise and a record of what is missing, which the collector
  can see through.
- The function in `new Promise((resolve, reject) => …)` is a Rust closure (`js::promise_with`,
  `walk_executor` in `structs.rs`), as those written in calls of `map` are: what it uses of the code
  around it needs no bindings. `reject` is only made if the function has it. If the promise needs no
  object, and `resolve` and `reject` are only called, wherever the program keeps them, then those are
  functions of a kind that settle a `js::Promised<T>`, where `T` is what the calls of `resolve` pass
  (`structs/settlers.rs`, `Promised::executed`). What timers do is in
  Rust structs in their objects, not in properties (`trioxide_ecma/src/host/timers.rs`).
- A function written in `promise.then(…)`, `catch(…)` or `finally(…)` gets no object if the promise has
  the language's methods: the reaction holds its code and what it captured (`js::Later`,
  `later_call` in `lower/expression.rs`). `finally`, `Promise.race`, `any` and `allSettled` need none of
  the functions in the specification either (`run_finally` in `promise.rs`, `Combinator` in
  `task.rs`), take as many jobs, and are visible to the collector.
- An `await` whose value is ready doesn't suspend if the function would be the next to run anyway:
  a job of the microtask queue runs it, with only other async functions in between, and no other
  job waits (`would_go_on` in `trioxide_ecma/src/coroutine.rs`). Once a program calls
  `AsyncLocalStorage.enterWith` or listens to promises with `async_hooks`, every `await` suspends.
- An array literal in a constant of which the program only reads the length and elements, which is also what
  `for (const x of [a, b])` becomes, is a Rust array on the stack (`trioxide_translate`'s `stack.rs`), and `[a[i], a[j]] = [a[j], a[i]]` swaps
  the elements in place. `Array.from({ length: n }, f)` fills a list.
- Variables that several functions share have the types that others have, in a cell if something
  assigns them. A closure unpacks what it captured of constants once.
- A `Part` of a concatenation borrows its text, so `a + b.slice(i, j) + 'c'` makes one string. `text += …` appends in
  place if nothing else holds the string (`trioxide_ecma::text`). `toFixed` works on integers where the exact
  result fits (`builtins/number.rs`).
- Strings of up to 32 bytes that `JSON.parse` makes share memory with one of the last 256 different ones, if they are the
  same (`trioxide_ecma/src/string/repeated.rs`), as many values in rows of data are. Where strings of a length turn
  out to be new each time, as dates are, it stops looking for those.
- A String literal of ASCII characters is a pointer to a static with its text and hash (`js::text!`), told apart from
  a counted string by the lowest bit, so copying, comparing and dropping one touches no counter.
  So are the empty string and those of one code unit up to U+00FF.
- A reference to an instance that can be `null` or `undefined` (`js::Nullable`) is as large as a pointer,
  with two addresses for those that no instance has.
- Reading a property that is a getter of such a class is a direct call, or a `match` on the class
  as for methods. So is assigning one with a setter, and `a.b += 1` calls the getter and then the
  setter. The class has objects if some of the instances have no setter there.
- What `new Map` and `new Set` make is a table with Rust types for its keys and values
  (`trioxide_ecma::table`), if the program only calls `get`, `has`, `set`, `add`, `delete`, `clear`
  and `forEach`, reads `size`, goes through it, its `keys()`, `values()` or `entries()` with
  `for`-`of`, a spread, `Array.from`, `new Map` or `new Set`, and takes the first key with
  `keys().next()`. A table keeps the entries in the order they were added, in one `Vec`, and has
  an index of 4 bytes an entry once there are more than 8. It can change while something goes
  through it. A program that can get hold of `Map.prototype` or `Set.prototype` has objects.
- `console.log` and the like print copies of structs as objects (`trioxide_ecma::copy`), if the
  literal that made an object says which properties it has, in one known order. The copies are made once all
  arguments are evaluated, breadth first and no further in than Node prints.
- `JSON.stringify` of structs, lists, Strings and Numbers writes the text from their fields
  (`trioxide_ecma::json`), if the properties of each object have one known order and
  the only other arguments are `null` and a literal for the indentation.
- An instance of a class can be printed, written as JSON and spread like an object if it always has
  its public fields and gets them in one order: those of the class it extends, the declared ones,
  then those the constructor assigns. Its copy for `console` has a constructor with the class's name.
  JSON calls a `toJSON` without parameters directly, if that returns a primitive value or something
  whose class has no `toJSON`. A class with another one, or whose instances can contain themselves,
  stays an object if JSON needs it, and one with a `toString` does if `%s` could call it.
- `JSON.parse` whose result has a declared type reads the text into structs and lists. The JS
  passes print no types, so `trioxide`'s `json_types.rs` first writes a description into the call
  (`JSON.parse(text, "trioxide:{id:n,tags:[s]}")`), which `trioxide_translate::declared` reads.
  A type is described once and then referred to by its number, so types can contain themselves
  (`{tag:s,children:[(s^0.)]}`), and what reads such a part is a function.
  TypeScript doesn't check what is in the text. So it is checked here, and what doesn't have the
  type throws a `TypeError` that says where it is. That differs from JavaScript, which goes on
  with the wrong value. A property that the program tests itself (`typeof`, comparisons with
  `null`, `??`, `?.`, `!`, default values) can be any value, as can unions of only primitive types or
  of arrays and objects, and everything without `strictNullChecks`. A union of objects is one struct
  with the properties of all of them, which are `undefined` where an object lacks them. As a
  text has no `undefined`, `"error" in result` then asks for that. A union of primitive types and one
  array or object is a `js::Mixed`, read by what the next value starts with.
- A variable that is declared to be a Number, String or Boolean, or gets that type from its context,
  has that Rust type even if its value comes from code that isn't typed, such as the parameters of
  a callback. What isn't of the type throws a `TypeError` where it would be stored; `undefined`
  is kept, as reading past the end of an array gives that whatever the type. `declared_names.rs`
  in `trioxide` writes the types into the names of variables (`amount$trioxide_n`), as the JS passes
  keep those; `trioxide_translate` leaves them out of everything a program can see. Not trusted are
  variables that the program tests for other values (`typeof`, `null`, `??`, and `!`, `&&` and `||`
  for Numbers and Strings) or converts, what a `catch` caught or an `as` asserts, timers, which the types of
  browsers say are Numbers, and everything without `strictNullChecks`. Neither are the variables of
  constructors and the fields of classes that extend `Array`, `Promise` and the like: the language
  makes instances of those with arguments of its own, such as a length for `cart.map(…)`.
- The same goes for variables and `#private` fields that are declared to hold instances of a class
  (`#cache$trioxide_k_Cache`). If a value there comes from code that isn't typed, as in
  `options.cache || new Cache()`, it is the instance behind the object, `null` or `undefined`, and
  anything else throws a `TypeError`. That needs a class with private members, as TypeScript lets
  any object with the same members stand in for others, a name that no other class of the program
  has, and a program whose proxies are never for instances. Bundled modules don't have this yet.
  A function that is declared to return such instances says so in a directive
  (`"trioxide:returns Cache"`), which the JS passes keep and otherwise ignore.
  So does one that is declared to return a Number, String or Boolean
  (`"trioxide:returns *s"`), and what it returns is checked where nothing proves the type. The
  program doubts a result that it compares with `null` or takes the `typeof` of.
  The declared type of a constructor parameter that is a field too (`private size: number`) is in a
  directive as well (`"trioxide:property …"`), since renaming the parameter would rename the field.
  `trioxide_translate` renames it once the field has its own declaration.
  Those of other fields are in one of the class's methods
  (`"trioxide:fields total$trioxide_n …"`). A field whose values could
  be anything, as when untyped code could call the method that assigns it, is then a Number, String,
  Boolean or instance as declared, and other values throw when they are assigned. This doesn't apply
  to names of properties that some code of the program compares with `null`, tests for a falsy
  value, takes the `typeof` of or gives a value with `as` (`trioxide/src/declared_properties.rs`).
- An assignment `errors[field] = message`, or `delete errors[field]`, could be about any property of any
  object that the translation doesn't know, which would keep the types of all classes and
  literals away whose objects go to such code. The types of the object and the key say more: the
  names that the key can have, or the sorts of values that a dictionary holds. No object goes to a
  `Record<string, string>` that has a Number. `trioxide` writes that into the key
  (`errors[trioxide$writes("2", field)]`, `calculated_names.rs`), and `trioxide_translate` takes it out again
  (`structs/dictionary_writes.rs`). An `as` right before the brackets isn't trusted.
- A module that a bundler made gets these types from its source map (`originals.rs` in `trioxide`),
  which leads to the original files. The bundle stays what is compiled. A variable gets the type
  that the map's place for its name has in the original file, if a trusted variable or function is declared
  there and has the same name, or one like `name$1`. JavaScript files need types in comments
  (`@param {string}`); those in which TypeScript finds a value of another type than declared, or a
  `null`, aren't trusted, as nothing says that their authors use strict types. Files that a
  framework compiles (`.svelte.ts`) aren't used. Variables, fields and results declared as a class with
  a `#name` hold its instances (or `null` or `undefined`), as in TypeScript programs, if the bundles
  have the class once, whatever they call it.
- Objects on the heap made by the same code share their keys and attributes as a shape
  (`trioxide_ecma::properties`), and hold only their values. Objects used as dictionaries, and
  those changed in uncommon ways, have keys of their own. Shapes are never freed, so there is a
  limit to how many are made.
- `a.b` is an access to a fixed name, `js::get_v_at(&a, js::site!("b"))`. A `Site` remembers up to
  four kinds of objects it saw, by their keys and prototype, and where the property was: in the
  object itself, in one further up the prototype chain, or nowhere. An assignment also remembers
  the shape that adding the property leads to. So an access that keeps seeing the same kinds
  looks nothing up, and calls getters and setters directly. Objects that an access went through
  as part of a prototype chain are marked. When one gets other keys or another prototype, or is
  freed, a number changes that everything found in a chain was noted with, so all of it is
  looked up again. `js::get_number_at` and `js::put_number_at` do the same for own fields proven
  to be Numbers, without making a `Value`.
- The programs are compiled without jump tables (`-C jump-tables=no`, in the staged workspace's
  `.cargo/config.toml`). Every use of a value goes by its kind, often through a table, and
  processors predict comparisons better: a translated server answers a third more requests.
- An object literal with fixed keys remembers the shape of its objects too (`js::literal!`), so
  each is made in one step from its values.
- Blocks of up to 1024 bytes come from an allocator of the runtime's own
  (`trioxide_ecma::allocator`), because creating and freeing small objects is most of what many
  programs do, which it does faster than most systems. It works as mimalloc does: each thread
  has pages of blocks of one size, and fills one page before it uses the next. Larger blocks come
  from the system. It is Rust alone, so it needs no C compiler.
- On Linux, the allocator asks for pages of 2 MiB, as programs follow references all over their
  memory and the processor remembers the addresses of few pages. The first 4 MiB have small pages
  until a program needs more, because clearing large ones takes longer than a small program does.
- Memory that a program is done with goes back to the system in regions of 2 MiB, on Linux. All threads together
  keep as many empty pages as half of what is in use, and at least 8 MiB, as many programs soon need them again.
- A class field whose initialiser is a literal is defined from its value. Others are methods, as in
  the specification, called for every instance. Fields of the first kind that come before
  any other are part of the shape instances are made with, in one step.
- Cycles are freed by trial deletion (`trioxide_ecma::heap`), generationally. A cycle needs a
  reference from an object to a newer one, so only objects that get one after their creation are
  ever looked at, with what they lead to. References the runtime can't see (Rust's stack, what
  built-in closures capture) keep things alive, so a collection is safe at any time, and a cycle
  through one of those isn't freed.
- Nothing can look into a suspended function, which is a Rust future. So an `await` that can last
  has references to the variables around it (`js::keeping`, `trioxide_ecma/src/keeping.rs`), and the
  collector polls the future once to have them reported, which doesn't resume it. Without that, a
  function that awaits a promise in one of its variables would never be freed if that never
  settles. Left out are temporaries, instances whose types can't be part of a cycle, built-in
  iterators, and the variables of generators that need no object.
  `TRIOXIDE_COLLECT_EVERY=1` collects at almost every chance, for tests.
- Threads share the rounds of a `for` loop over numbers and typed arrays when nothing can tell
  (`lower/shared_rounds.rs`, `trioxide_ecma::parallel`). The compiler picks loops that run none
  of the program's other code, touch nothing that is reference counted, can't end early and only
  assign variables of their own. Before such a loop runs, it checks that no round uses an element
  that another one changes, and that arrays don't overlap. The thread waits for the others, so no
  other JavaScript runs meanwhile. Helpers start with the first loop that is large enough
  (0.1 to 0.25 ms), so smaller loops and other programs stay on one thread, as do
  servers once they run one copy per core.
  `TRIOXIDE_SHARE_LOOPS_FROM=1` shares every such loop, for tests.
- Generators and async functions are Rust coroutines (`async` blocks polled by the runtime). The
  event loop, timers, `console` and `process` are the runtime's own; it doesn't use Tokio, but
  anything can be its `EventSource`.
- Node's modules are Rust, in `trioxide_host`: `node:assert`,
  `async_hooks`, `buffer`, `child_process`, `cluster`, `console`, `constants`, `crypto`, `dgram`, `diagnostics_channel`,
  `dns`, `domain`, `events`, `fs` (`watch` is
  only for Linux), `http`, `http2`, `https`, `inspector` (nothing can debug a compiled program, which this says), `module`, `net`, `os`, `path`, `perf_hooks`, `process`, `punycode`, `querystring`, `readline`,
  `sea`, `stream`, `string_decoder`, `sys`, `test`, `timers`, `tls`, `trace_events`, `tty`, `url`, `util`, `v8`, `worker_threads` and `zlib`, and only
  those a program reaches are compiled with it: each needs a cargo feature. `library.rs` in
  `trioxide_translate` lists what each exports.
  What takes long to compile and few programs need, such as the streams of `node:fs` or
  `crypto.subtle`, is only there if the program's source names it (`OPTIONAL` in `library.rs`) or,
  for the client of `node:http`, either side of `node:https` and parts of `node:tls`, `node:util` and `node:zlib`, takes one of its exports
  (`OPTIONAL_EXPORTS`), and throws an error that says so otherwise. `Buffer`, `URL`, `URLSearchParams`, `Blob`, `Headers`,
  `Response` and the like, `WebSocket`, `MessageChannel`, `BroadcastChannel`, `navigator`, and the
  classes of `node:stream/web` are globals whose use imports their module.
- A module that a program starts as a process of its own (`fork('./child.js')`,
  `cluster.setupPrimary({ exec: 'worker.js' })`, or
  `spawn(process.execPath, ['./child.js'])`) is compiled into the same binary, which is started
  again with the module's name in `TRIOXIDE_MODULE`. The compiler has to find the path in the
  source, as for workers. Such processes send each other lines of JSON over a socket, as Node's do.
- `node:test` (`src/test_runner`) runs the tests of the program itself. The test some code belongs
  to is part of the async context, instead of a hook on every asynchronous operation. It takes its
  flags (`--test-only`, `--test-reporter`, `--test-name-pattern`, …) from `NODE_OPTIONS`, as the
  command line is the program's own. It has no `run()`, coverage or mocks of modules, and reports no
  source positions.
- `node:sqlite` (`sqlite.rs`) is on Turso, a rewrite of SQLite in Rust, whose
  files and SQL are SQLite's. SQL calls functions of the program through one function of C
  (`sqlite/functions.rs`), as that is what Turso takes. Turso always has a write-ahead log, so
  opening a file changes its journal mode, and only one process can have a file open. It lacks
  FTS5, R*Tree, stored generated columns, sessions and changesets, extensions that are C, and
  aggregates of the program in windows or with any number of arguments. A name has one function,
  whatever its number of arguments. Unlike Node this doesn't warn that the module is experimental.
- With `serverThreads` (or `--server-threads`) a server runs on several threads: a number, or
  `"cores"`. Each has a copy of the program with a realm and an event loop of its own
  (`trioxide_ecma`'s `replicas.rs`), so reference counts need no atomic operations. Without the
  option there is one thread, since requests can share variables, except for typed servers whose
  requests provably share nothing (below).
  - The other copies start once the first one listens, and run the program again. They write nothing
    to the standard streams until they get a connection, so what the program says when it starts is
    there once. Whatever else its start does happens once in each copy.
  - Copies that listen on the same address share one socket (`tcp/shared.rs`). A thread of its own
    accepts the connections and gives each to the copy with the fewest open. A connection stays with
    its copy.
  - `process.exit` and an error that nothing catches end the process. After `SIGINT`, `SIGQUIT` or
    `SIGTERM`, which every copy hears of, `process.exit` ends one copy, and the process ends with
    the last, so that no copy cuts off what others still answer.
  - `node:cluster` turns the option off, and workers of `node:worker_threads` have no part in it.
- What there is besides the language is `environment` in `trioxide.json`, or `--environment`:
  `"node"` (everything above, the default), `"web"` (those of ECMA-429's globals that trioxide
  has, and no modules), `"workers"` (those, `Buffer`, `process` and the modules of Node's that
  Cloudflare Workers have too and that compile to WebAssembly), `"ecmascript"` (ECMA-262 and `Intl` only), or
  `{ "extends", "globals", "modules" }`, which adds to one of them or takes away by name
  (`trioxide_translate`'s `environment.rs` has the list). An import of a module the environment
  lacks is an error. A global it lacks isn't on `globalThis`, so `typeof` and `in` see what they
  will there; any other use is a warning, since it throws a `ReferenceError`. Node's own modules
  still need the rest (`fetch` uses `process.nextTick`), so when something is missing they use a
  global object of their own. `trioxide build` and the Vite plugin don't read the option.
- What runs the program is another question than what it can use there: `--target`
  (`trioxide_translate`'s `target.rs`). `native` is this machine. `workers` is Cloudflare Workers.
  A target decides how the program starts, who runs its event loop, which globals come from
  outside, and the environment, unless the options have one (`workers` for Workers).
  It can also put a module in the place of one of `trioxide_host`'s, so that Workers have
  the same `node:process` and `node:util`, and only what those ask the system differs.
- For Workers the output isn't a binary but a cargo project for `workers-rs`
  (`trioxide_native/src/workers.rs`), with the runtime's sources in it. `src/lib.rs` evaluates the
  modules when an isolate starts. The program's graph starts with a module that isn't on disk and
  passes the entry's exports to `trioxide_host`'s `workers/modules.rs`. `src/index.js`, which has their names,
  waits for the evaluation and exports to workerd what that makes of them: an object with a function
  for each handler, or a class. The engine around the module runs the event loop
  (`trioxide_ecma::Embedder`): each call into the program runs until nothing but timers and the
  engine's promises are left, and each timer is one of the engine's, so that workerd knows which
  request it belongs to.
- The program's objects aren't the engine's. `trioxide_host`'s `workers/` copies what passes
  between them as `structuredClone` would, and makes requests, responses and streams anew, without
  their data passing through the program if it doesn't look at it. Everything else, such as bindings,
  is a proxy, the same one each time, so none needs code of its own. A class that the program
  exports has a counterpart of the engine's, which extends workerd's own class (`DurableObject`,
  `WorkerEntrypoint`, `WorkflowEntrypoint` or `RpcTarget`), as calls between Workers need that. Its
  methods and accessors are those of the program's class and all that it extends, and call an
  instance of the program's. `fetch`, `caches`, `crypto`, `HTMLRewriter`,
  `WebSocket`, `FixedLengthStream` and `navigator` are the engine's too. Missing are imports from `cloudflare:` other
  than those of `cloudflare:workers` in `workers/modules.rs`, BYOB readers of the
  engine's streams, aborting `request.signal`, and those of Node's modules that need files, sockets,
  processes or threads. `process.env` has the Worker's settings from the start, as in workerd.
- Web streams (`trioxide_host/src/web_streams`) follow the Streams Standard's abstract
  operations, with the promise jobs in Node's order. `Headers`, `Request`, `Response` and
  `FormData` (`trioxide_host/src/fetch`) follow the Fetch Standard, with undici's messages.
- `fetch` (`fetch_client`) has its own small HTTP/1.1 client over the same sockets
  (`connection.rs`). As undici it keeps connections open for the next request, sends the same headers
  in the same order, follows redirects and decodes `gzip`, `deflate` and `br`. It has no cookies,
  cache or CORS, as in Node. TLS is rustls with Mozilla's certificate authorities and those of
  `NODE_EXTRA_CA_CERTS`. HTTP/2 and proxies aren't supported, as by default in Node.
- `WebSocket` (`trioxide_host/src/websocket`) is a client over `node:net` and `node:tls` that behaves as
  undici's, down to its messages and limits. Rust makes and masks its frames, and decompresses
  messages; it doesn't compress its own, as undici. There are no servers, as in Node.
- Message ports (`trioxide_host`'s `messaging.rs`) and `BroadcastChannel` clone what is sent at once and
  pass it on in the next turn of the event loop. The event loop knows of a few things for them:
  messages that don't keep the program running, ports that do, and what runs when something was
  closed. Classes of the library say how `structuredClone` treats their objects
  (`set_clone_steps`), which is how ports are transferred. A stream stays where it is when it's
  transferred: what goes through it goes through a pair of ports too (`streams/transfer.js`).
- `node:worker_threads` (`worker_threads.rs`) gives every worker a thread of the system with a
  realm, heap and event loop of its own, so nothing is locked or counted atomically for threads:
  values stay `Rc`s. The modules that workers start from have to be found when the program is
  compiled (`trioxide_project`'s `workers.rs`): paths and `new URL(…, import.meta.url)` that are
  constant. They become part of the program, whose modules are then all evaluated through their
  records, since each thread evaluates its own. What goes to another thread is packed into a
  `Message` (`builtins/message.rs`), which owns plain data and is unpacked there. A thread that
  hears from others has an `Inbox` (`thread.rs`), which wakes its event loop; a port that went to
  another thread is one end of a pair of mailboxes (`trioxide_host`'s `mailbox.rs`). Only a
  `SharedArrayBuffer` has memory of its own kind (`builtins/shared_memory.rs`), read and written
  with atomic instructions, and `Atomics.wait` blocks the thread. `terminate()` takes effect when
  the worker next returns to its event loop or waits; one that does neither is given up, and its
  thread runs on unheard. What lives as long as a thread (`lasting.rs`), such as the shapes of objects, is
  freed after a worker has ended. Missing are `eval`, `SHARE_ENV`, `stdin`, enforcing `resourceLimits`,
  heap snapshots and profiles.
- `performance` is the runtime's own and only has `now`, unless something uses more of it: then it is
  the one of `node:perf_hooks` (`performance.rs`), with marks, measures, observers and
  resource timing. `http`, `net` and `fetch` only make entries when that module is there and, but
  for resources, something observes them. Histograms count as HdrHistogram does (`histogram.rs`),
  and the event loop keeps the few numbers that `eventLoopUtilization` needs. There are no entries of
  type `gc`, `dns` and `http2`.
- `node:http2` has its protocol in Rust (`trioxide_host`'s `http2/`): frames, HPACK, the state of
  streams and windows, and what a message may be. It knows no sockets and calls nothing: it's given
  bytes and has a queue of events and output that `http2/session.rs` takes, which does what
  `node_http2.cc` does in Node. The classes above it are written as Node's are, and so is the order of
  frames, which programs that count on it would notice. Missing are diagnostics channels and
  counting memory for `maxSessionMemory`.
- `process.memoryUsage()` counts what a thread's heap (`allocator.rs`) has and what of it is in use, with
  the bytes of `ArrayBuffer`s among the rest. `node:v8` reads and writes V8's format for values; what it
  says of V8 itself is zero, and it has no heap snapshots, `queryObjects` or `promiseHooks`. The active
  domain of `node:domain` is part of the async context, which an uncaught error is reported in.
- Of the packages in `node_modules`, native programs leave out what they can't reach
  (`trioxide_project/src/shake.rs`), by the rules of bundlers: `sideEffects` in `package.json`,
  `/* @__PURE__ */`, and `namespace.name` only using that export. The program's own modules and
  CommonJS files stay whole.
- Native programs also compile the packages they import from `node_modules`, resolved as Node does, and
  JSON (`ModuleGraph::include_packages`). A `CommonJS` file becomes two ES modules
  (`trioxide_project/src/commonjs.rs`): one gives its code to the runtime, in the function that Node
  wraps it in, and one with the file's own path runs it and exports `module.exports` and the names that
  Node's scanner finds in the source. The strict file that the program starts with runs at once, so its
  code is at the top of the second one, unless it has something there that only a function can (`return`,
  `arguments`, `new.target`): its functions and classes are then analysed like those of an ES module, and its classes can be
  structs. `require` is `src/commonjs.rs`, with Node's cache, cycles
  and errors. A specifier that isn't constant finds the files that are in the program anyway. An ES module that is
  required runs then, not before. A file without `'use strict'` is sloppy
  (`trioxide_common`'s `sloppy.rs`): it is parsed as CommonJS, and its functions call the operations in
  `trioxide_ecma`'s `operations/sloppy.rs`, for what strict code does otherwise: `this`, assignments and `delete`s that
  fail, new global variables, `arguments` that is tied to parameters, and functions in blocks. The passes and
  the whole-program analysis leave such files alone, so strict ones are faster. `with` becomes lookups in its
  object while the program runs (`with_statements.rs` in `trioxide_translate`), only for the names inside that mean
  something outside. No file is a script, but Test262's are, so code in a function that is passed to `$script` is
  compiled as one: its `var`s and functions become properties of the global object (`scripts.rs`). Its top-level `let`, `const`
  and classes stay variables, which evaluated code reads and assigns through functions, as those around a direct `eval`. A function's `caller` and `arguments` are missing. `node:module` lacks what loads or
  changes code: `register`, `registerHooks`, `stripTypeScriptTypes` and
  `syncBuiltinESMExports`.
- `node:async_hooks`: programs that name `createHook`, `executionAsyncId` and the like get ids and hooks
  (`async_hooks.rs`). The runtime (`trioxide_ecma`'s `hooks.rs`) then tells of timers, promises, jobs
  and the event loop's operations. The types and classes of Node's own resources are not all the same.
  Otherwise nothing is told, and only the context goes along. The context is one immutable value (`trioxide_ecma`'s `context.rs`), as in V8: promise
  jobs, timers and callbacks from the event loop are bound to it when they are registered, and cost
  nothing while there is none.
- The parts of `node:stream` that make one stream of others (`streams/duplexify.js`) and that go between
  Node's streams and web streams (`streams/adapters.js`) are optional. `net.connect` tries a host's addresses
  as Node does (`net/connect.js`).
- `process` is the runtime's own and only has what most programs read (`OWN_MEMBERS` in
  `library.rs`), unless something uses more of it: then it is the one of `node:process`, an
  emitter with `exit`, `beforeExit`, signals and unhandled errors.
- `node:fs` is Rust (`trioxide_host`'s `fs/`) and describes each operation once (`prepare.rs`): it checks
  the arguments and returns what does the work. The program waits for that, or Tokio does it on one of
  four threads, as in libuv, and calls back or settles a promise. Only streams of files, watchers and
  `openAsBlob` are still JavaScript.
- `node:crypto` and the global `crypto` (`trioxide_host`'s `crypto/` and
  `web_crypto/`, all but the streams in Rust) use RustCrypto's crates. They have
  the hashes of OpenSSL's that are still in use, HMAC, PBKDF2, HKDF, scrypt, and AES (ECB, CBC,
  CTR, GCM and key wrapping) and ChaCha20-Poly1305. Encrypting a chunk at a time with
  authentication isn't something the crates offer, so `ciphers.rs` puts GCM and
  ChaCha20-Poly1305 together from their ciphers and hashes. RSA, ECDSA and ECDH with P-256, P-384,
  P-521 and secp256k1, DSA, Ed25519, X25519, Ed448 and X448 are a part of their own
  (`asymmetric/`), in which a key is its bytes in PKCS#8 or SubjectPublicKeyInfo, kept with what they
  mean once something needed it.
  Primes and the Diffie-Hellman key exchange (`primes.rs`, `exchange.rs`) use the crates that RSA does, and do
  what OpenSSL does with parameters that aren't good. RSA's crate has the same hash function for the
  data and the mask of PSS, where keys can ask for two, so `pss.rs` encodes that itself. Missing are
  RSA keys below 1024 or above 8192 bits, and ciphers for keys other than AES in CBC mode. `crypto.subtle` says that it doesn't know the algorithms
  that are missing. `X509Certificate` has its own reader of DER (`x509.rs`).
- `node:tls` (`trioxide_host/src/tls`) is a `net.Socket` whose data goes through a filter in Rust, which is
  rustls: it takes what arrived and what the program sends, and returns what to send and what the
  program gets. So it works over any stream. A certificate that is wrong doesn't end the handshake:
  JavaScript decides, as in Node. Callbacks that choose certificates or protocols run between the
  client's first message and the rest. `pfx` is read
  (`tls/pfx.rs`) if it's encrypted with AES. rustls doesn't write sessions down, so the program gets a
  random name for one that `tls/sessions.rs` keeps, and it's only resumed by a connection that trusts
  and shows the same. Missing are TLS below 1.2, pre-shared keys, OCSP, renegotiation, and
  `setServername`; options that change whom a connection trusts and aren't there throw.
- Sockets are Tokio's, over TCP or, on Unix, with a path (`tcp/connection.rs`). It shares the program's thread (each worker has its own) and is the event loop's
  `EventSource`: when no timer or job is due the loop lets Tokio run until something happened,
  and callbacks run only from the loop. So the order of timers, events, `setImmediate`,
  `process.nextTick` and promise jobs is Node's.
- A server moves its code to pages of 2 MiB when it first listens (`tcp/large_pages.rs`), on Linux
  and x86-64 only. A request of a large program runs code from more pages of 4 KiB than the
  processor keeps the addresses of.
- The HTTP parser is strict where leniency allows request smuggling: a request with both
  `Content-Length` and `Transfer-Encoding`, two lengths, or bare line feeds is refused, as by
  Node.
- Types only say what isn't there at run time (they are stripped first), so a wrong annotation
  can't make a program misbehave.
- Decorators follow the stage 3 proposal, with metadata; `experimentalDecorators` and
  `emitDecoratorMetadata` are lowered by oxc, and its helpers are functions of the runtime.
- `export let` in a namespace becomes a property of the namespace object, as in TypeScript's
  output (`trioxide_js::lower_namespace_variables`, which the JS output uses too). `export =` is
  the module's default export, and `import x = require()` an import.
- What can't be translated is a compile error, since the binary has no JS engine to fall back
  to. Not supported yet: Node's
  other modules, and npm packages without source.
- Functions made of strings (`new Function`) and `eval` called indirectly run in an interpreter that
  is part of the runtime (`trioxide_ecma/src/interpret`): oxc parses the text and checks it for early
  errors, and a compiler turns it into instructions for a stack machine. Its functions, scopes and
  classes are the ones that compiled code uses, and it calls the same abstract operations, so each side can
  use what the other makes. It adds about 1.9 MB, so it is a feature, `interpret`, for programs that name
  `eval`, or use `Function` for more than `instanceof` and its prototype (`features.rs`).
- A direct call of `eval` also gets what is around it (`direct_evals.rs` in `trioxide_translate`): each
  scope's names, with functions that read and assign them, so the analyses keep those variables where any
  code can change them. If the code is a constant, it gets only the names that are in it. What sloppy
  code declares goes to an object of the function around the call, and names in that function are looked up
  there first, as in the object of a `with`. Other functions aren't slower.
- A thread can have several realms (`trioxide_ecma/src/realm.rs`), each with its own built-ins. Compiled code
  belongs to the first, and only functions made of strings to others. `ShadowRealm` makes such realms, with the
  globals of the program's environment. `importValue` gives
  what the program's one instance of a module exports, and that module's code still uses the first realm.
- `Intl` has `Collator`, `ListFormat`, `Segmenter` and `Locale` on ICU4X. The rest is on CLDR's
  own data (`trioxide_ecma/data`), since ICU4X can't write all that ECMA-402 asks for, and lacks
  the plural rules of 71 languages. `Intl.DateTimeFormat` is a port of ICU's
  `DateTimePatternGenerator`, `DateIntervalFormat` and time zone names, with ICU4X for the
  calendars. `data/cldr.mjs` packs the data, and asks Node what CLDR's
  JSON leaves out. It takes megabytes, so the runtime has it behind features: `intl` for
  programs that use `Intl` or a method that takes a locale, `intl-dates` for those that format
  dates for one, and `intl-names` for those that may use `Intl.DisplayNames`
  (`trioxide_translate`'s `features.rs`).
- Where ECMA-402 and Node 22 differ, `Intl` follows ECMA-402: `resolvedOptions().timeZone` is the
  name that was asked for, and a locale's extensions stay only if no option overrides them. It
  lacks the calendars `islamic` and `islamic-rgsa`. Currencies have the digits that they are
  written with only in standard notation. Lists in about a hundred languages that ICU4X has no data
  for are written as in the root locale.
- `Temporal` is on `temporal_rs`, the crate V8 uses, behind the feature `temporal`, for programs that
  write its name. Versions from 1.0 need a newer ICU4X than tsrs allows. Time zones follow the
  system's rules, through jiff as `Date` does. `Intl.DateTimeFormat`,
  `Intl.DurationFormat` and `toLocaleString` write its values with the fields that each class has
  (`intl/dates/temporal.rs`), the same as they write a `Date`, where V8 has other patterns for some
  locales.
- `Math` matches Node 22 bit for bit (`trioxide_rt::math`).
- Known differences from Node: Chinese, Dangi and Hebrew dates of the far past and future can be a
  day off; stack traces have no locations; `toString` of a function returns its source as a
  pass changed it, if one did, and only where the program visibly asks a function for it
  (`f.toString()`, `String(f)`, a function as a computed key).

**Typed native servers (experimental):** A program that imports `node:http` is first compiled with
its types. This is a separate path
from everything above, a demo of how far the Rust backend reaches, not a target of the
partitioner. A server it can't compile is translated as any other program, and the CLI says what
kept it out. That matters for speed: on `examples/http-server` the typed server answers about 20
times as many requests a second as the translated one, which today is several times slower than
Node (`examples/http-server/README.md`). Numeric functions go through `trioxide_rust` as islands do, and their crates are
linked natively, called through their scalar ABI shims. `trioxide_native` lowers the rest of the
entry module (handlers, helpers, module state) to calls of `trioxide_node`. As with islands,
lowering is the subset checker. Declared types are trusted for the numeric functions only, because
the lowering checks every argument passed to them. Handlers of a copy run on one thread, so they
interleave only at `await`, as in Node. `examples/http-server/README.md` lists what is
supported; its test compares the binaries with Node. `serverThreads` works here too
(`trioxide_node`'s `replicas.rs`). Requests to such a server provably share nothing if no function
assigns a module variable, since those only hold primitives, and no request prints
(`NativeProgram::shared`). Then it runs on every core unless `serverThreads` says otherwise.
Translated programs only get a list of variables that functions change (`trioxide_translate`'s
`shared.rs`), which isn't a proof.

**SvelteKit apps (experimental):** `trioxide svelte [app] [-o <dir>]` compiles a small SvelteKit
app to one WASM module and a static site around it; `--emit=rust` prints the Rust. Like native
servers it is a demo beside the partitioner, with the same rules: lowering is the subset checker,
nothing falls back to JS, and numeric functions go through `trioxide_rust`. The app's own
`svelte/compiler` parses components and scopes styles (`trioxide_svelte/src/read.mjs`); templates,
scripts, `load` functions and routes are lowered to calls of `trioxide_ui`. WASM can't reach the
DOM, so a fixed `host.js` provides it. `examples/sveltekit/README.md` lists what is supported and
how it differs; its test performs the same steps on both builds in Chromium.

**npm:** `import { transform, build, explain } from 'trioxide'` and
`import trioxide from 'trioxide/vite'`. The `trioxide` npm bin calls into the napi binding,
so there is one implementation (the oxlint/rolldown pattern). Prebuilt platform binaries
ship as `@trioxide/binding-<platform>` optional dependencies, using napi-rs platform names
(`linux-x64-gnu`, `linux-arm64-gnu`, `linux-x64-musl`, `linux-arm64-musl`, `darwin-x64`,
`darwin-arm64`, `win32-x64-msvc`) rather than Rust triples. The options type
(`TrioxideOptions`) is generated from the JSON schema, so it cannot drift from `Options`.

**Vite plugin hooks:** `config` (exclude `.ts/.tsx/.mts/.cts` from Vite's oxc transform, so
trioxide's JS is not re-parsed as TypeScript), `configResolved` (merge `trioxide.json` with
the plugin options, decide app/library: `library` only for `build.lib`), `buildStart`
(create the Project and run whole-program analysis from Rollup inputs, taking the module
scripts of HTML inputs as entries), `resolveId`/`load` for `\0trioxide:island/<id>` glue
modules, `transform` (serve `ModuleOutput`, `moduleType: 'js'`), `generateBundle` (emit
`.wasm` assets with hashed names and point the glue at them; the glue's `new URL` carries
`/* @vite-ignore */`, so Vite doesn't look for the placeholder as a file), `writeBundle` (write
the `.wasm` files an SSR build dropped, since it drops assets unless `build.ssrEmitAssets` is
on), `hotUpdate` (Vite 6+'s
replacement for `handleHotUpdate`: `Project::update`, then invalidate the dependants whose
output actually changed, so ordinary edits keep Vite's normal HMR propagation). In dev, WASM
is off unless `dev.wasm: true`; dev glue gets its `.wasm` inlined as a `data:` URL, which
Vite's `new URL(…, import.meta.url)` handling leaves alone. Without `dev.wasm` the dev server
never analyses the program: each `transform` runs the passes with no facts, so every
fact-dependent rewrite is skipped and dev output is less optimised than a build's (it
behaves the same). Measured on `examples/dom-app` (S10): 0.8–1.3 ms for the first transform
and 0.1–0.3 ms per edit, against 44–49 ms and 41–42 ms per edit when analysing on transform,
because every edit re-analyses the whole program. That stays the trade-off until
per-update incremental analysis exists.

**Glue ↔ emitter contract:** glue refers to its `.wasm` as
`new URL(WASM_URL_PLACEHOLDER, import.meta.url)` (`"__TRIOXIDE_WASM_URL__"`,
`trioxide_wasm::WASM_URL_PLACEHOLDER`); whoever emits the glue replaces the placeholder with the
`.wasm`'s URL relative to the glue.

---

## 8. Testing strategy

Parallel sessions rely on this to stay safe.

- **Snapshot tests** (`insta`): `tests/fixtures/<case>/input.ts` → `output.snap` (every
  module of the build), later also `island_*.rs` and `report.json`. Every pass and lowering
  rule needs fixtures.
- **Differential execution** (the core correctness gate): each fixture exports a `main()`
  that prints results. A Node runner executes four variants (types stripped only,
  trioxide JS, trioxide JS+WASM for fixtures with directives or hand-written islands, and
  `mode: "auto"` over the whole corpus and the examples, so every island the partitioner
  picks is checked) and asserts identical output. CI fails on any divergence. CI also runs
  the auto leg with every eligible cluster as an island (`TRIOXIDE_EVERY_CLUSTER=1`), which
  stresses automatic islands far beyond what the cost model picks.
- **Generated programs**: a small generator of random programs in the numeric subset
  (expressions, loops, typed arrays), fed through the differential runner, to fuzz the Rust
  backend's semantics (`tests/differential/random.test.js`: 500 programs with a fixed seed in
  CI, `RANDOM_SEED`/`RANDOM_PROGRAMS` for longer runs).
- **Native programs** (`tests/native/`): every fixture of `tests/native/fixtures`, which cover the
  language and its library piece by piece, and every `main()` of `tests/fixtures`,
  `tests/islands` and `tests/wasm` compiled into one binary per `tsconfig.json` by `trioxide native`, must print what
  Node prints. `UNSUPPORTED` in `native.test.js` lists those that can't be compiled yet. The Rust
  of the programs in `tests/native/generated` is snapshotted, without the passes except for
  `scalars.ts`. `tests/native/http` sends the same requests, malformed ones included, over raw
  sockets to a server in Node and to its binary, and expects the same bytes back.
  `tests/native/server-threads` checks how servers on several threads share connections, write and
  end. CI splits them
  over several jobs. `tests/native/.cargo/config.toml` makes these programs quicker to build; on
  `main`, CI builds them as users' are.
- **WASM lowering fixtures**: `tests/wasm/<rule>/` (one per lowering rule, run by the
  differential suite) and `"use wasm"` variants of every hand-written island
  (`tests/islands/<case>/wasm/`), with the generated crate snapshotted in `generated.snap`;
  `tests/wasm-errors/<rule>/`, one per eligibility rule, snapshot the diagnostics. Fixtures whose
  `main()` passes values the analysis only knows from TypeScript (subarray views, arrays with
  holes, objects kept in arrays) set `trustTypes: true` in their `trioxide.jsonc`.
- **Conformance smoke** (`tests/conformance/`, `TRIOXIDE_CONFORMANCE=1`, its own CI step):
  four vendored, dependency-free TS libraries (mitt, heap-js, neverthrow, simplex-noise, with
  their licenses) built stripped, in the default configuration, with `trustTypes` and with
  every pass on. Each output must parse, pass the library's own test suite (run unchanged
  by vitest) with the same per-test results as the stripped build, and print what the
  stripped build prints from a deterministic driver.
- **Benchmarks** (`pnpm --filter trioxide-benchmarks bench`, which writes one markdown report):
  one harness (`benchmarks/lib/harness.mjs`) runs every variant in processes of its own over
  rounds in alternating order and reports the median and the range of the speedups, under
  V8's defaults and cold (`--no-opt --no-maglev`: V8's optimising tiers already inline and
  scalar-replace hot loops, so passes 5 and 8 pay off in code that isn't hot yet). Suites:
  each JS pass on its own case (`passes/`); whole programs (the examples and realistic
  programs in `programs/`) stripped, as trioxide's JS, with every pass and in `auto` with WASM;
  the cost-model calibration kernels (`partition/`, JS-only against WASM, from which
  `fit.mjs` fits the weights); and compiler throughput (`trioxide build` wall time and peak
  memory on the conformance corpus and the analysis bench's corpus). Plain Node timing, no
  tinybench; criterion stays for the analysis bench (`cargo bench -p trioxide_analysis`).
  `benchmarks/README.md` records the numbers and the machine.
- **Every PR**: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, `pnpm test`,
  and the differential suite. The WASM jobs need `rustup target add wasm32-unknown-unknown`.

---

## 9. Milestones

| M | Scope | Exit criteria |
|---|-------|---------------|
| M0 | Workspace scaffold, CI, lints, Rust 1.99.1 pin, crate skeletons with the §7 interfaces stubbed, oxc + tsrs building together, fixture + differential harness | CI green; `trioxide transform` on a TS file prints types-stripped JS |
| M1 | Passthrough pipeline end to end: Project, module graph, napi binding, npm package, Vite plugin returning stripped JS with sourcemaps | `examples/dom-app` builds with the plugin, and the output matches plain Vite |
| M2 | `trioxide_types` (tsrs adapter, span map, type conversion, optional `check`), then analysis: linker, call graph, effects, soundness refinement, builtin models, ranges, escape | Span-mapping tests; analysis snapshot tests (facts printed per node) for ~40 fixtures |
| M3 | JS passes 1–4 (foundation) | Differential suite green; measurable wins on fixtures |
| M4 | JS passes 5–12 | Benchmarks show speedups on array-pipeline and object-heavy fixtures |
| M5 | Rust backend: subset checker, RIR, emitter, `trioxide_rt`, ABI, glue, cargo driver + cache | `"use wasm"` functions in `examples/image-filters` run as WASM and match JS output exactly |
| M6 | Partitioner, cost model, directives, `explain` | `examples/mixed` auto-partitions sensibly; `explain` output reviewed |
| M7 | Vite polish (HMR, dev mode, asset emission), binary distribution (GitHub releases + npm platform packages), docs | `npm i -D trioxide` + plugin works on a fresh Vite 8 app |

### Work streams and dependencies (for parallel sessions)

```
S1 Foundation (M0+M1 core) ──┬──► S2 Analysis (M2) ──┬──► S4 JS foundation passes (M3) ──► S5 JS speed passes (M4, can split in 2)
                             │                       ├──► S6 Rust subset + RIR + emitter ──┐
                             │                       │                                      ├──► S8 Partitioner + explain (M6) ──► S9 Integration, examples, benchmarks
                             ├──► S3 Vite plugin + npm + CLI distribution (M1 polish, M7)   │
                             └──► S7 trioxide_rt + ABI + glue + cargo driver (hand-written Rust first) ─┘
```

S2 starts with `trioxide_types`, the tsrs adapter, which the rest of the analysis consumes.
S1 must land first and alone because it fixes the interfaces. S2, S3 and S7 can then run in
parallel. S4 and S6 can run in parallel once S2's fact tables exist. S7 can define the ABI
before S6 is done, using hand-written island crates.

---

## 10. Risks

- **oxc churn**: exact pins, a single upgrade owner per bump, and analysis kept behind our
  own side tables so AST changes stay local.
- **tsrs churn and packaging**: it is not published, has no API stability promise, and
  releases almost daily, and upstream does not take issues or PRs. Mitigations: a git
  commit pin, the `trioxide_types` adapter as the only consumer, and a Cargo feature so
  trioxide still builds (with `Declared`/`Unknown`-only facts) without it.
- **Double parsing and memory**: every file is parsed by both oxc and tsrs, and tsrs leaks
  its arenas. This is acceptable for builds; dev mode uses periodic program rebuilds or a
  worker process (§3).
- **Unsound types leading to miscompiles**: the trust levels (D1) plus the differential
  suite; `trustTypes` stays opt-in.
- **Boundary overhead erasing WASM wins**: the cost model is conservative by default and
  `explain` shows the numbers.
- **Rust toolchain friction**: JS fallback (D5), `check-toolchain`, and a later
  direct-to-wasm backend kept possible by the RIR design.
- **Scope creep in the subset** (strings, closures, exceptions): v1 keeps a narrow numeric
  subset. Strings and handle-based object interop come after v1.

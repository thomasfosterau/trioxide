# trioxide

A TypeScript-aware optimising compiler built on [oxc](https://oxc.rs). Per function,
trioxide either emits **optimised, readable JavaScript** or transpiles it to **Rust compiled
to WebAssembly**, with generated glue between the two. It ships as a standalone binary and as
a Vite plugin.

It is not a minifier: output keeps names, structure and comments. Types come from
[tsrs](https://github.com/oxc-project/tsrs), the Rust port of the TypeScript 7 checker, and
every fact trioxide relies on carries a trust level, because TypeScript's types are unsound.
Nothing that changes semantics happens on a fact that isn't proven.

See [`docs/PLAN.md`](docs/PLAN.md) for the design.

## Status

Early, with no stable API yet. What works:

- **JavaScript:** whole-program analysis on TypeScript's types, and optimisation passes from
  constant folding and dead-code removal to loop-invariant code motion, printed
  with sourcemaps. It honours tsconfig `target`, `jsx`, `paths`, class-field and decorator
  settings.
- **WASM islands:** numeric functions a cost model expects to run faster in WebAssembly are
  compiled through Rust, and stay JavaScript when no Rust toolchain is installed.
  `"use wasm"` forces one. [`docs/ABI.md`](docs/ABI.md) describes how they are called.
- **`trioxide explain`:** why each function became JavaScript or WASM, and which passes fired
  or were skipped.
- **The CLI, Vite plugin and npm package**, with dev-server hot reload, and prebuilt binaries
  for Linux, macOS and Windows.

Two experiments compile without a JavaScript fallback, so code they can't compile is an error:

- **`trioxide native`** compiles a program to a native binary, following ECMA-262's abstract
  operations. Most of the language works. Decorators and Node's modules don't yet, and
  reference cycles aren't freed. The
  binaries can be much slower than Node. Programs that import `node:http` take a separate
  path, which runs on Tokio and supports a small subset of server code.
- **`trioxide svelte`** compiles a small SvelteKit app to WASM. Its
  [README](examples/sveltekit/README.md) lists what it supports.

[`benchmarks/README.md`](benchmarks/README.md) has measurements of the JavaScript and WASM
output.

## Installing

- **npm:** `npm i -D trioxide` gives you the `trioxide` command, the JS API and the Vite
  plugin; see [`packages/trioxide/README.md`](packages/trioxide/README.md). A prebuilt binding
  for your platform comes along as an optional dependency (`@trioxide/binding-<platform>`)
  for Linux x64/arm64 (glibc and musl), macOS x64/arm64 and Windows x64.
- **Standalone binary:** download `trioxide-<version>-<target>.tar.gz` (`.zip` on Windows)
  from the [GitHub releases](https://github.com/thomasfosterau/trioxide/releases) and check
  it against `SHA256SUMS`.
- **From source:** with Rust 1.100.1 or newer (via [rustup](https://rustup.rs)),

  ```sh
  cargo install --locked --git https://github.com/thomasfosterau/trioxide trioxide_cli
  # or, if your default toolchain is older:
  rustup toolchain install 1.100.1 && cargo +1.100.1 install --locked --git https://github.com/thomasfosterau/trioxide trioxide_cli
  ```

  installs `trioxide` into `~/.cargo/bin`. Add `--tag v<version>` for a release, or
  `--no-default-features` to build without the tsrs type checker (much faster to compile;
  types are then never more than `Declared`).

## Using it

```sh
trioxide transform src/main.ts                    # print one file as JavaScript
trioxide build src/main.ts --out-dir dist         # everything reachable, with sourcemaps
trioxide build src/main.ts --out-dir dist --watch # and again on every change
trioxide explain src/main.ts                      # what became JS or WASM, and why
trioxide native src/main.ts -o main               # a native binary (experimental)
trioxide native src/index.ts --target workers     # a workers-rs project (experimental)
trioxide check-toolchain                          # can WASM islands be built here?
```

Options live in `trioxide.json` or `trioxide.jsonc`, found at or above the project root up to
the repository root (or pass `--config`); the schema is
[`schema/trioxide.schema.json`](schema/trioxide.schema.json). Diagnostics are coloured on a
terminal; `--color=never` or `NO_COLOR` turns that off.

`trioxide native src/main.ts -o main --train ./load.sh` optimises a program for how it is used. It
builds the program with counters first, runs `./load.sh`, which finds that binary in
`$TRIOXIDE_PROGRAM` and may end it however it likes, and builds it again for what ran. This needs
`rustup component add llvm-tools`.

A native server answers requests on one thread, as in Node, unless its requests provably share
nothing: then it uses every core. So far trioxide can only prove that for servers that it compiles
with their types, whose functions change no module variables and whose requests print nothing.

`"serverThreads"` or `--server-threads` sets the number of threads for any server: `"cores"`, or a
number, such as `1` to turn this off. Each thread runs a copy of the program and gets some of the
connections, as with `node:cluster` but in one process. So variables that requests share, such as a
cache or a counter, are shared only by requests on the same thread. Trioxide names the variables that
functions change; there can be other shared state that it doesn't find. `TRIOXIDE_THREADS` changes the
number when a server on several threads starts.

On Linux (x86-64), a server moves its code to pages of 2 MiB when it starts to listen, which takes a few
milliseconds and some memory and makes large servers faster. Profilers then can't name its functions;
`TRIOXIDE_LARGE_PAGES=0` leaves the code where it is.

`--target workers` compiles a Cloudflare Worker to a Rust project for
[workers-rs](https://github.com/cloudflare/workers-rs), in `worker` or where `-o` says. The entry
exports its handlers by default, and Durable Objects and other entrypoints by name, as Workers do. `wrangler dev` and `wrangler deploy` build the
project in that directory; its `wrangler.toml` is yours to add bindings to, and trioxide leaves it as
it is from then on. Node's modules are there as far as Workers have them and they need no files,
sockets or processes. Imports from `cloudflare:` other than `cloudflare:workers` don't work yet.

For native programs, `environment` says which globals and Node modules there are, so a program
meant for somewhere else can't come to depend on Node: `"node"` (the default), `"web"`, `"workers"`
(the default for `--target workers`), `"ecmascript"`, or one of these with changes:

```json
{
  "environment": {
    "extends": "web",
    "globals": { "process": true },
    "modules": { "node:buffer": true }
  }
}
```

In a Vite 8 app:

```ts
// vite.config.ts
import { defineConfig } from 'vite';
import trioxide from 'trioxide/vite';

export default defineConfig({ plugins: [trioxide()] });
```

From Node:

```js
import { transform, Project } from 'trioxide';

const { code, map } = transform('const x: number = 1;', 'src/x.ts');
```

## Building

Requirements: [rustup](https://rustup.rs), Node 22+ and pnpm 12 (`packageManager`). The Rust
toolchain (1.100.1 with the `wasm32-unknown-unknown` target) comes from `rust-toolchain.toml`; run
`rustup toolchain install` in the checkout if rustup doesn't install it on first use.

```sh
cargo build                     # every crate; the first build compiles tsrs and takes a few minutes
cargo test --workspace          # unit, snapshot and CLI tests
pnpm install
pnpm --filter trioxide build    # the napi binding (debug); build:release for an optimised one
pnpm -r test                    # npm package, plugin, dom-app and differential tests
```

The browser tests use Playwright's Chromium if it is installed, else `CHROMIUM_PATH` or a
system Chrome; they never download a browser.

Releases: pushing a `v*` tag runs `.github/workflows/release.yml`, which cross-builds the
binary and the binding for every platform, attaches the binaries and `SHA256SUMS` to a GitHub
release and publishes the npm packages (when the `NPM_TOKEN` secret is set). On pull requests
that touch the release path it runs as a dry run for one platform, and after merges for all.

## Layout

| Path | What |
|------|------|
| `crates/trioxide` | Facade: `Options`, `Project`, outputs, the per-module pipeline |
| `crates/trioxide_common` | Ids, diagnostics and decision-log records shared by all crates |
| `crates/trioxide_project` | Module graph, resolution, tsconfig, content-hash cache |
| `crates/trioxide_types` | Type lattice, `TypeOracle`, and the tsrs adapter (only user of tsrs) |
| `crates/trioxide_analysis` | Fact tables with trust levels |
| `crates/trioxide_js` | Pass manager, optimisation passes, TS strip and codegen |
| `crates/trioxide_partition` | JS vs WASM decisions |
| `crates/trioxide_rust` | Rust backend (subset checker, RIR, emitter) |
| `crates/trioxide_wasm` | Island contract, cargo driver, glue |
| `crates/trioxide_rt` | Runtime for generated island crates (`no_std`, wasm32) |
| `crates/trioxide_cli` | The `trioxide` CLI (a library, so the npm bin runs the same code) |
| `crates/trioxide_napi` | Node-API binding |
| `packages/trioxide` | The npm package: JS API, `trioxide/vite`, bin, platform packages in `npm/` |
| `crates/trioxide_native` | `trioxide native`: programs as native binaries, through Rust (experimental) |
| `crates/trioxide_translate` | Translates TypeScript to Rust one to one, for `trioxide native` |
| `crates/trioxide_ecma` | The runtime of that Rust: ECMA-262's abstract operations and built-ins |
| `crates/trioxide_host` | Node's modules for that Rust: `node:http`, `net`, `stream`, …, on Tokio |
| `crates/trioxide_node` | The runtime of `node:http` servers compiled with their types, on Tokio and hyper |
| `crates/trioxide_svelte` | `trioxide svelte`: small SvelteKit apps as WASM, through Rust (experimental) |
| `crates/trioxide_ui` | The runtime of those apps: Svelte's state and blocks, SvelteKit's routing, the DOM |
| `examples/http-server` | A `node:http` server compiled to a native binary and compared with Node |
| `examples/sveltekit` | A SvelteKit app compiled to WASM and compared with SvelteKit's own build |
| `examples/dom-app` | A Vite + TS DOM app, built with and without trioxide and compared |
| `tests/fixtures` | Snapshot fixtures |
| `tests/workers` | Runs a compiled Cloudflare Worker and the original in workerd and compares answers |
| `tests/native` | Runs fixtures as native binaries and in Node and compares output |
| `tests/differential` | Runs fixtures stripped-only vs through trioxide and compares output |

## License

MIT

# A SvelteKit app in WASM

A small, ordinary SvelteKit app: a counter, a todo list and a page with a `load` function.
`trioxide svelte` compiles its components, its `load` functions and its routing to Rust, and the
Rust to one `app.wasm`. The only JavaScript left is [`app.js`](../../crates/trioxide_ui/src/host.js),
which is the same for every app: it gives the WASM module the DOM, which WASM can't reach itself.
This is an experiment, not something to deploy.

```sh
pnpm install
cargo run -p trioxide_cli -- svelte examples/sveltekit   # writes examples/sveltekit/build-wasm
npx serve --single examples/sveltekit/build-wasm
```

It needs Node, a Rust toolchain with the `wasm32-unknown-unknown` target, and a server that answers
unknown paths with `index.html`. `pnpm dev` and `pnpm build` still run the same sources as plain
SvelteKit. [`example.rs.txt`](test/snapshots/example.rs.txt) is the Rust it generates
(`--emit=rust` prints it).

## How it works

- The app's own Svelte parses the components and scopes their styles.
- `crates/trioxide_svelte` lowers templates, scripts and `load` functions to calls of a small
  runtime, `crates/trioxide_ui`: `$state` and `$derived` are signals, and each `{…}` is an effect
  that updates one text or attribute. There is no virtual DOM and no interpreter.
- Functions that only compute with numbers, such as the one in [`primes.ts`](src/lib/primes.ts),
  are compiled by trioxide's Rust backend, the one that makes WASM islands.

`pnpm test` builds this app and [`test/features`](test/features) with SvelteKit and with trioxide,
performs the same steps on both in Chromium, and expects the same page after each: elements,
styles, inputs, focus, title, URL and console.

## Is it smaller or faster?

Smaller, no. For this app, uncompressed and with gzip:

| | uncompressed | gzip |
|---|---|---|
| SvelteKit's JavaScript | 105 KB | 43 KB |
| `app.wasm` and `app.js` | 224 KB | 86 KB |

Speed hasn't been measured. Every DOM update crosses from WASM to JavaScript, so expect a gain only
where an app computes a lot.

## What is supported

Anything else is a compile error that points at the code; nothing falls back to JavaScript.

- **Routes:** `+page.svelte`, `+page.ts` with a synchronous `load` that uses `params` and `error`,
  nested `+layout.svelte`, `(groups)`, `[parameters]`, and `+layout.ts` with options. The app is
  client-side only, with SvelteKit's default error page.
- **Templates:** elements, components with props and content, `{#if}`, `{#each}` with keys, index
  and `{:else}`, `{@render children()}`, `class:`, event attributes, `bind:value` and
  `bind:checked` on `<input>`, `<svelte:head>` with a `<title>`, scoped styles.
- **Scripts:** `$state`, `$derived`, `$derived.by`, `$props`, `page.url.pathname`; functions,
  `if`, `for…of`; numbers, strings, booleans, `null`, arrays and objects with known types; common
  array, string and `Math` methods; `console.log` of one value.
- **Modules:** imported `.ts` files with functions, types and constants.

There is no `$effect`, `onMount`, `fetch`, `async`, `{#await}`, `<select>`, stores, server code or
npm packages yet.

## Differences from SvelteKit

- An uncaught exception stops the app; in SvelteKit the rest usually keeps working.
- `load` doesn't run again when a link leads to the page that is already shown.
- Going back scrolls where the browser puts it, which may be before the page is as long as it was.
- Strings are UTF-8, so half of a surrogate pair is replaced.

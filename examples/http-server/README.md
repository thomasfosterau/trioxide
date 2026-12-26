# A Node HTTP server as a native binary

[`src/server.ts`](src/server.ts) is an ordinary `node:http` server. `trioxide native` compiles it
to Rust on [Tokio](https://tokio.rs) and hyper, and the Rust to a binary of about 1 MB that needs
no Node. This is an experiment, not something to deploy.

```sh
cargo run -p trioxide_cli -- native examples/http-server/src/server.ts --out server
PORT=3000 ./server
curl 'localhost:3000/greet?name=Tokio'
curl 'localhost:3000/fib?n=30'
curl -d 'some text' localhost:3000/echo
```

It needs a Rust toolchain, and the first build downloads and compiles Tokio.
[`generated.snap`](generated.snap) is the Rust it generates (`--emit=rust` prints it).

## How it works

- The numeric functions in [`src/math.ts`](src/math.ts) are compiled by trioxide's Rust backend,
  the one that makes WASM islands.
- The server code is lowered by `crates/trioxide_native` to calls of a small runtime,
  `crates/trioxide_node`.
- This server runs on one thread, so handlers interleave only at `await`, as in Node, and module
  variables need no locks. `--server-threads cores` runs a copy on each core, each with module
  variables of its own: this server then counts the requests of each thread.

`pnpm test` runs this server and [`test/edges.ts`](test/edges.ts) both in Node and as binaries,
sends them the same requests and expects the same responses.

## What is compiled this way

- `createServer` with a sync or async handler, and `listen(port, host?, callback?)`
- `req.method`, `req.url`, `for await (const chunk of req)`
- `res.statusCode =`, `setHeader`, `writeHead`, `write`, `end`, with text bodies and with header
  values that are ASCII literals or numbers
- `new URL(…)` with `pathname`, `search` and `searchParams.get`; `process.env.NAME`;
  `setTimeout` from `node:timers/promises`; `console.log`; `JSON.stringify` of object and array
  literals
- numbers, strings, booleans, module variables, `if`, functions and async functions with
  annotated parameters
- numeric functions, also imported from other modules, with loops and recursion but no arrays

A server that uses anything else is still compiled, by translating all of its code and Node's
`http` module one to one to Rust ([PLAN.md §7](../../docs/PLAN.md)). `trioxide native` then says
which code kept it out of the subset. That server behaves more like Node's, down to the bytes it
sends (`tests/native/http`), but its values have no static types, so it is much slower:

| `GET /greet?name=Bob`, 64 connections | Requests a second | Memory after | Binary |
|---|---|---|---|
| Compiled with its types | 129,000 | 4 MB | 1.0 MB |
| Translated | 6,200 | 23 MB | 6.1 MB |
| Node 22 | 45,000 | 70 MB | |

The median of three runs of 4 seconds, on a shared 4-core machine that also ran the client, so
only the rough proportions mean anything.

## Differences from Node

- Header names are sent in lowercase, and there is no `Keep-Alive: timeout=5` header.
- hyper parses requests, so what it accepts and its limits can differ from Node's for malformed
  or unusual ones.
- A `Content-Length` the program sets must match the body.

An uncaught exception ends the process, as in Node. That includes a client that disconnects while
the handler reads its body with `for await`.

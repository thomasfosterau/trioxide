# A Next.js server as a native binary

A small shop with the App Router: pages that React renders on the server for each request, client
components, a server action and a route handler that returns JSON. `next build` builds it, and
`trioxide native` compiles the result, with Next.js's and React's own code in it, to a binary that
needs no Node.

```sh
pnpm --filter trioxide-example-nextjs build    # Next.js's own build, then build/index.cjs
pnpm --filter trioxide-example-nextjs native   # build/index.cjs compiled to build/shop
(cd examples/nextjs && PORT=3000 build/shop)
```

## The adapter

`next start` finds its files by names it computes, which a compiler can't follow. `adapter.js` uses
Next.js's [adapter API](https://nextjs.org/docs/app/api-reference/config/next-config-js/adapterPath)
to write `build/index.cjs`, a server that requires each page and chunk by name and serves the
client's files. `server.cjs` is what every such server shares. `pnpm start` runs it with Node.

Next.js runs its client reference manifests with `vm.compileFunction`, which compiled programs don't
have. The adapter writes those manifests into the server as functions, and `server.cjs` hands them
out when Next.js asks `vm` for them. Nothing in the app needs `eval` or WebAssembly to run.

The adapter covers what this app uses. It leaves out middleware, the image optimiser, the edge
runtime and pages that are stored and revalidated.

## Tests

`pnpm test` sends the same requests to the binary and to Node and expects the same responses, byte
for byte apart from the date. `pnpm bench` measures the requests each serves in a second.
`TRIOXIDE_BIN` names a CLI and `SERVER_BIN` a compiled server to use instead of building them.
Compiling takes about 11 minutes on four cores and up to 8 GB of memory: the server is about 40 MB of
Rust, which is split into crates of a few megabytes each.

Next.js asks for some files by their full paths, which the compiler puts into the binary. So run it
where it was built: next to `.next`, in the same directory.

## Speed

Requests per second with 8 connections, on a virtual machine with four cores, after Node has warmed
up (2026-12-26):

| Path                   |  Node | Native | Native/Node |
|------------------------|------:|-------:|------------:|
| `/`                    |   601 |    169 |        0.28 |
| `/about`               |   738 |    177 |        0.24 |
| `/products`            |   332 |     71 |        0.21 |
| `/products/small-lamp` |   587 |    147 |        0.25 |
| `/api/products`        | 3,180 |    803 |        0.25 |

The binary is slower because the code that runs is bundled JavaScript without types: nearly all of it
stays reads of objects' properties, calls through function objects and counted references, for which
Node's optimising compilers make specialised, inlined code.

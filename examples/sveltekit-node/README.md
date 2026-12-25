# A SvelteKit server as a native binary

A small shop: pages with server `load` functions, a search form, a form action, and an endpoint that
returns JSON. SvelteKit's Node adapter builds it as for any deployment, and `trioxide native`
compiles that build, with SvelteKit's and Svelte's own runtime code in it, to a binary that needs no
Node.

```sh
pnpm --filter trioxide-example-sveltekit-node build    # SvelteKit's own build, in build/
pnpm --filter trioxide-example-sveltekit-node native   # build/index.js compiled to build/shop
(cd examples/sveltekit-node && PORT=3000 ORIGIN=http://localhost:3000 build/shop)
```

The binary reads the same environment variables as `node build` and serves the client's files from
the folder it is in, where the adapter put them. Compiling takes a few minutes.

`pnpm test` sends the same requests to the binary and to Node and expects the same responses, byte
for byte apart from the date. `pnpm bench` measures the requests each serves in a second. `TRIOXIDE_BIN`
names a CLI and `SERVER_BIN` a compiled server to use instead of building them.

## Speed

Requests per second with 8 connections on one machine, one run each. "Trained" is a build with
`trioxide native --train`.

| Path | Native | Trained | Node | Node without optimising compilers |
|---|---|---|---|---|
| `/` | 1,001 | 1,309 | 4,510 | 1,314 |
| `/about` | 1,028 | 1,351 | 5,766 | 1,314 |
| `/products` | 402 | 518 | 2,172 | 667 |
| `/products/small-lamp` | 853 | 1,044 | 4,163 | 1,053 |
| `/api/products` | 1,838 | 2,549 | 9,035 | 2,101 |

Without its optimising compilers (`node --no-maglev --no-opt`), Node is about as fast as the trained
binary on most paths. So what is missing is what those compilers do with what they saw at run time:
inline functions that are passed around as values, and then drop the objects and closures that no
longer leave the function. SvelteKit's build is JavaScript without types, so static analysis seldom
proves which function a call reaches or what an object holds.

The time is spread out. Of the instructions of a request for `/about`, about 66% are for SvelteKit's,
Svelte's and the adapter's code, 22% for Node's modules (`node:http`, streams, `fetch`), and 12% for
the event loop and promises. By kind, reading properties takes 22%, dropping references and freeing
15%, objects and classes 12%, and calls 9%.

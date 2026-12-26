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

Requests per second with 8 connections on one machine, the median of three runs of 2 seconds, after
every path was requested for 5 seconds. Such numbers differ by 10% and more between runs. "Trained"
is a build with `trioxide native --train`.

| Path | Native | Trained | Node | Node without optimising compilers |
|---|---|---|---|---|
| `/` | 1,143 | 1,430 | 5,504 | 1,248 |
| `/about` | 1,137 | 1,410 | 5,799 | 1,261 |
| `/products` | 494 | 650 | 2,212 | 653 |
| `/products/small-lamp` | 927 | 1,173 | 3,870 | 1,140 |
| `/api/products` | 2,067 | 3,097 | 8,841 | 2,236 |

With `--server-threads cores` the server runs a copy of the program on each core. Nothing is shared
between them, so that costs a request no more CPU time. `/products` with 32 connections, on a 4-core
machine that also ran the client, medians of three:

| Threads or processes | Native, requests a second | Memory | Node with `node:cluster` | Memory |
|---|---|---|---|---|
| 1 | 861 | 16 MB | 2,325 (without it) | 133 MB |
| 2 | 1,690 | 25 MB | 4,575 | 269 MB |
| 4 | 3,434 | 42 MB | 7,082 | 483 MB |

Without its optimising compilers (`node --no-maglev --no-opt`), Node is about as fast as the trained
binary on most paths. What those compilers add is mostly not
inlining: with `--no-turbo-inlining --no-maglev-inlining`, Node still served about 80% as many
requests for `/products` as with it, and 60 to 95% for the others, which is about twice what the
trained binary serves. The rest is code for the types they saw, which reads properties, calls
functions and makes objects several times faster than the runtime here does.

Inlining from training was tried, and is not worth building. On `/products`, 70% of the calls reach
built-ins and not functions of the program. Half of the others are in the serialiser of the page's
data. Inlining its functions by hand saved 3% of its instructions and about 10% of its time, which
is a few percent of the request.

The time is spread out. Of the instructions of a request for `/about`, about 66% are for SvelteKit's,
Svelte's and the adapter's code, 22% for Node's modules (`node:http`, streams, `fetch`), and 12% for
the event loop and promises. By kind, reading properties takes 22%, dropping references and freeing
15%, objects and classes 12%, and calls 9%.

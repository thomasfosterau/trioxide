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

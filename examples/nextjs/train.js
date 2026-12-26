// Uses the server that `trioxide native --train "node train.js"` builds with counters, so that the
// final build is optimised for what these requests run.

import { spawn } from "node:child_process";
import { once } from "node:events";

const PATHS = ["/", "/about", "/products", "/products/small-lamp", "/products/none", "/api/products"];
const ROUNDS = 100;

const port = 4000 + Math.floor(Math.random() * 1000);
const child = spawn(process.env.TRIOXIDE_PROGRAM, {
  env: { ...process.env, PORT: String(port), HOST: "127.0.0.1", NODE_ENV: "production" },
  stdio: ["ignore", "pipe", "inherit"],
});
await once(child.stdout, "data");
for (let i = 0; i < ROUNDS; i++) {
  for (const path of PATHS) await (await fetch(`http://127.0.0.1:${port}${path}`)).text();
}
child.kill();
await once(child, "exit");

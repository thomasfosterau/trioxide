// Builds the app and starts it twice: in Node, and as the binary `trioxide native` makes of it.
// Set TRIOXIDE_BIN to use a prebuilt CLI, and SERVER_BIN to use a prebuilt server.

import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { copyFileSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";

const here = import.meta.dirname;

export function build() {
  execFileSync("pnpm", ["build"], { cwd: here, stdio: ["ignore", "ignore", "inherit"] });
  // The app finds its files beside its own module, which for a binary is where the binary is.
  const server = join(here, "build/shop");
  if (process.env.SERVER_BIN) {
    copyFileSync(process.env.SERVER_BIN, server);
    return server;
  }
  let trioxide = process.env.TRIOXIDE_BIN;
  if (!trioxide) {
    const repo = join(here, "../..");
    execFileSync("cargo", ["build", "-p", "trioxide_cli"], { cwd: repo, stdio: "inherit" });
    trioxide = join(repo, "target/debug/trioxide");
  }
  execFileSync(trioxide, ["native", join(here, "build/index.js"), "-o", server], { stdio: "inherit" });
  return server;
}

async function freePort() {
  const server = createServer().listen(0);
  await once(server, "listening");
  const { port } = server.address();
  server.close();
  await once(server, "close");
  return port;
}

async function start(command, args) {
  const port = await freePort();
  const child = spawn(command, args, {
    cwd: here,
    env: { ...process.env, PORT: String(port), HOST: "127.0.0.1", ORIGIN: "http://shop.test" },
    stdio: ["ignore", "pipe", "inherit"],
  });
  await Promise.race([
    once(child.stdout, "data"),
    once(child, "exit").then(([code]) => Promise.reject(new Error(`${command} exited with ${code}`))),
  ]);
  return { child, port };
}

/** The server in Node and the compiled one. */
export async function startBoth() {
  const server = build();
  return Promise.all([start(process.execPath, [join(here, "build/index.js")]), start(server, [])]);
}

// Runs each server twice, in Node (types stripped) and as the binary `trioxide native` makes,
// sends both the same requests and expects the same responses and output.

import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { Agent, request } from "node:http";
import { createServer } from "node:net";
import { join } from "node:path";
import { after, before, describe, test } from "node:test";

const example = join(import.meta.dirname, "..");
const repo = join(example, "../..");
const out = join(example, "test/.out");
let trioxide = process.env.TRIOXIDE_BIN;

before(() => {
  if (!trioxide) {
    execFileSync("cargo", ["build", "-p", "trioxide_cli"], { cwd: repo, stdio: "inherit" });
    trioxide = join(repo, "target/debug/trioxide");
  }
  rmSync(out, { recursive: true, force: true });
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, "package.json"), '{ "type": "module" }');
});

function strip(source, name) {
  writeFileSync(join(out, name), execFileSync(trioxide, ["strip", join(example, source)]));
}

function native(source, name) {
  const binary = join(out, name);
  execFileSync(trioxide, ["native", join(example, source), "--out", binary], { stdio: "inherit" });
  return binary;
}

async function freePort() {
  const server = createServer().listen(0);
  await once(server, "listening");
  const { port } = server.address();
  server.close();
  await once(server, "close");
  return port;
}

/** Starts a server and waits for its first line of output. */
async function start(command, args) {
  const port = await freePort();
  const child = spawn(command, args, {
    env: { ...process.env, PORT: String(port) },
    stdio: ["ignore", "pipe", "pipe"],
  });
  const server = { child, port, stdout: "", stderr: "" };
  child.stderr.on("data", (chunk) => (server.stderr += chunk));
  await new Promise((resolve, reject) => {
    child.once("exit", (code) => reject(new Error(`exited with ${code}: ${server.stderr}`)));
    child.stdout.on("data", (chunk) => {
      server.stdout += chunk;
      if (server.stdout.includes("\n")) resolve();
    });
  });
  return server;
}

/** What a client sees, without what differs between any two servers or runs. */
function send(server, { method = "GET", path, body }) {
  return new Promise((resolve, reject) => {
    const agent = new Agent();
    const req = request({ host: "127.0.0.1", port: server.port, method, path, agent }, (res) => {
      const chunks = [];
      res.on("data", (chunk) => chunks.push(chunk));
      res.on("error", reject);
      res.on("end", () => {
        const { date, connection, "keep-alive": keepAlive, ...headers } = res.headers;
        assert.ok(date, "a Date header");
        agent.destroy();
        resolve({
          status: res.statusCode,
          message: res.statusMessage,
          headers,
          body: Buffer.concat(chunks).toString(),
        });
      });
    });
    req.on("error", reject);
    req.end(body);
  });
}

function pair(name, node, binary) {
  const servers = {};
  before(async () => {
    servers.node = await start(process.execPath, [join(out, node())]);
    servers.native = await start(binary(), []);
  });
  after(() => {
    servers.node?.child.kill();
    servers.native?.child.kill();
  });
  return {
    servers,
    async same(request) {
      const expected = await send(servers.node, request);
      const actual = await send(servers.native, request);
      assert.deepEqual(actual, expected, `${name} ${request.method ?? "GET"} ${request.path}`);
      return actual;
    },
  };
}

describe("the example", () => {
  const { servers, same } = pair(
    "server.ts",
    () => {
      strip("src/server.ts", "server.js");
      strip("src/math.ts", "math.js");
      return "server.js";
    },
    () => native("src/server.ts", "server"),
  );

  test("responds as in Node", async () => {
    const hello = await same({ path: "/" });
    assert.equal(hello.body, "Hello from request #1!\n");
    await same({ path: "/greet" });
    await same({ path: "/greet?name=Zo%C3%AB%20%F0%9F%A6%80%22" });
    assert.equal((await same({ path: "/fib?n=25" })).body, '{"n":25,"result":75025}');
    assert.equal((await same({ path: "/primes?n=1000" })).body, '{"n":1000,"result":168}');
    for (const n of ["41", "-1", "1.5", "x", "Infinity", "", "%200x10%20"]) {
      await same({ path: `/fib?n=${n}` });
    }
    await same({ method: "POST", path: "/echo", body: "héllo\n\"🦀\"" });
    await same({ method: "POST", path: "/echo", body: "x".repeat(300_000) });
    await same({ method: "GET", path: "/echo" });
    await same({ method: "DELETE", path: "/nowhere/%20?a=b" });
    await same({ method: "HEAD", path: "/" });
    await same({ path: "/slow" });
    // Both counted the same requests.
    await same({ path: "/" });
  });

  test("serves other requests while one waits", async () => {
    const started = performance.now();
    const slow = Promise.all(Array.from({ length: 20 }, () => send(servers.native, { path: "/slow" })));
    await send(servers.native, { path: "/" });
    const other = performance.now() - started;
    for (const response of await slow) assert.equal(response.body, "waiting... done\n");
    const all = performance.now() - started;
    assert.ok(other < 250, `another request took ${other} ms`);
    assert.ok(all < 20 * 250, `20 requests of 250 ms took ${all} ms`);
  });

  test("prints the same", () => {
    const line = (server) => server.stdout.replace(String(server.port), "PORT");
    assert.equal(line(servers.native), line(servers.node));
  });
});

describe("the edges of the subset", () => {
  const { servers, same } = pair(
    "edges.ts",
    () => {
      strip("test/edges.ts", "edges.js");
      return "edges.js";
    },
    () => native("test/edges.ts", "edges"),
  );

  test("respond as in Node", async () => {
    const paths = [
      "/head-only", "/chunked", "/writes", "/empty", "/no-content", "/not-modified", "/number",
      "/string", "/string?q=%C3%A9", "/string?q={a}", "/string?q=}", "/string?", "/shadow",
      "/shadow?q=1", "/countdown", "/countdown", "/other",
    ];
    for (const path of paths) await same({ path });
    for (const path of ["/chunked", "/writes", "/empty", "/other", "/no-content"]) {
      await same({ method: "HEAD", path });
    }
    const numbers = [
      "0", "-0", "1e21", "1e-7", "123456789012345680000", "0.1", "0b11", ".5e1", "-Infinity",
      "nan", "5e-324", "%E2%80%83 7 ",
    ];
    for (const n of numbers) await same({ path: `/number?q=${encodeURI(decodeURI(n))}` });
    await same({ method: "PUT", path: "/body", body: "some text" });
    await same({ method: "PUT", path: "/body" });
  });

  test("print the same", () => assert.equal(servers.native.stdout, servers.node.stdout));

  test("an uncaught exception ends the process", async () => {
    for (const server of [servers.node, servers.native]) {
      const exit = once(server.child, "exit");
      await send(server, { path: "/crash" }).catch(() => {});
      assert.deepEqual(await exit, [1, null]);
      assert.match(server.stderr, /ERR_STREAM_WRITE_AFTER_END/);
    }
  });
});

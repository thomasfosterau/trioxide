// The app as a native binary answers as it does in Node, byte for byte.

import assert from "node:assert/strict";
import { once } from "node:events";
import { readdirSync } from "node:fs";
import { request } from "node:http";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { startBoth } from "../servers.js";

let servers;
before(async () => (servers = await startBoth()));
after(() => servers?.forEach(({ child }) => child.kill()));

async function send({ port }, path, { body, ...options } = {}) {
  const sent = request({ host: "127.0.0.1", port, path, ...options }).end(body);
  const [response] = await once(sent, "response");
  const chunks = await response.toArray();
  const headers = response.rawHeaders.map((value, i) => (response.rawHeaders[i - 1] === "Date" ? "now" : value));
  return { status: response.statusCode, headers, body: Buffer.concat(chunks).toString("latin1") };
}

async function same(path, options) {
  const [node, native] = await Promise.all(servers.map((server) => send(server, path, options)));
  assert.deepEqual(native, node);
  return node;
}

for (const [path, status, text] of [
  ["/", 200, "Clicked 0 times"],
  ["/about", 200, "rendered on the server"],
  ["/products", 200, "Heavy chair"],
  ["/products?q=lamp", 200, "Folding lamp"],
  ["/products?q=%F0%9F%92%A1", 200, "Nothing matches"],
  ["/products/small-lamp", 200, "$15.00"],
  ["/products/none", 404, "No such product"],
  ["/products/__data.json?q=rug", 200, "rug"],
  ["/api/products?q=sale", 200, '"tags":'],
  ["/nothing", 404, "Not Found"],
  ["/about/", 308, ""],
]) {
  test(`GET ${path}`, async () => {
    const response = await same(path);
    assert.equal(response.status, status);
    assert.ok(Buffer.from(response.body, "latin1").toString().includes(text));
  });
}

test("form actions", async () => {
  const form = (body, more) => ({
    method: "POST",
    headers: { origin: "http://shop.test", "content-type": "application/x-www-form-urlencoded", ...more },
    body,
  });
  const path = "/products/small-lamp";
  assert.match((await same(path, form("quantity=3"))).body, /Ordered 3/);
  assert.match((await same(path, form("quantity=0"))).body, /Choose how many/);
  assert.match((await same(path, form("quantity=3", { accept: "application/json" }))).body, /"success"/);
  assert.equal((await same(path, form("quantity=3", { origin: "http://other.test" }))).status, 403);
});

test("static files, with encodings, ranges and etags", async () => {
  const files = readdirSync(join(import.meta.dirname, "../build/client/_app/immutable/chunks"));
  const file = files.find((name) => name.endsWith(".js"));
  const path = `/_app/immutable/chunks/${file}`;
  const { headers } = await same(path);
  await same(path, { headers: { "accept-encoding": "gzip, br" } });
  await same(path, { headers: { range: "bytes=2-9" } });
  const etag = headers[headers.indexOf("etag") + 1];
  assert.equal((await same(path, { headers: { "if-none-match": etag } })).status, 304);
  assert.equal((await same(path, { method: "HEAD" })).body, "");
});

test("SIGTERM ends it once connections are closed", async () => {
  const codes = servers.map(async ({ child }) => {
    child.kill("SIGTERM");
    return once(child, "exit");
  });
  assert.deepEqual(await Promise.all(codes), [[0, null], [0, null]]);
});

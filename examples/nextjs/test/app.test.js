// The app as a native binary answers as it does in Node, byte for byte.

import assert from "node:assert/strict";
import { once } from "node:events";
import { request } from "node:http";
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
  // Next.js makes a random id for each request, and ends two keys of the page's data with it.
  const answer = Buffer.concat(chunks).toString().replace(/"[\w-]{21}([vm])"/g, '"id$1"');
  return { status: response.statusCode, headers, body: answer };
}

async function same(path, options) {
  const [node, native] = await Promise.all(servers.map((server) => send(server, path, options)));
  assert.deepEqual(native, node);
  return node;
}

for (const [path, status, text] of [
  ["/", 200, "Clicked"],
  ["/about", 200, "rendered on the server"],
  ["/products", 200, "Heavy chair"],
  ["/products?q=lamp", 200, "Folding lamp"],
  ["/products?q=%F0%9F%92%A1", 200, "Nothing matches"],
  ["/products/small-lamp", 200, "$15.00"],
  ["/products/none", 404, "could not be found"],
  ["/api/products?q=sale", 200, '"tags":'],
  ["/nothing", 404, "could not be found"],
  ["/about/", 308, ""],
]) {
  test(`GET ${path}`, async () => {
    const response = await same(path);
    assert.equal(response.status, status);
    assert.ok(response.body.includes(text));
  });
}

test("the data of a page, as its links request it", async () => {
  const response = await same("/products/small-lamp", { headers: { rsc: "1" } });
  assert.ok(response.headers.includes("text/x-component"));
  assert.match(response.body, /Small lamp/);
});

test("server actions, from a form without scripts", async () => {
  const path = "/products/small-lamp";
  const fields = [...(await same(path)).body.matchAll(/<input type="hidden" name="([^"]*)"(?: value="([^"]*)")?/g)];
  assert.notEqual(fields.length, 0);
  const decode = (text = "") => text.replaceAll("&quot;", '"').replaceAll("&amp;", "&");
  const order = async (quantity) => {
    const entries = [...fields.map(([, name, value]) => [decode(name), decode(value)]), ["quantity", quantity]];
    const parts = entries.map(
      ([name, value]) => `--part\r\ncontent-disposition: form-data; name="${name}"\r\n\r\n${value}\r\n`,
    );
    const headers = { "content-type": "multipart/form-data; boundary=part" };
    return (await same(path, { method: "POST", headers, body: `${parts.join("")}--part--\r\n` })).body;
  };
  assert.match(await order("3"), /Ordered 3/);
  assert.match(await order("0"), /Choose how many/);
});

test("the scripts of a page", async () => {
  const [, script] = /<script src="([^"]*)"/.exec((await same("/")).body);
  assert.equal((await same(script)).status, 200);
});

test("SIGTERM ends it once connections are closed", async () => {
  const codes = servers.map(async ({ child }) => {
    child.kill("SIGTERM");
    return once(child, "exit");
  });
  assert.deepEqual(await Promise.all(codes), [[0, null], [0, null]]);
});

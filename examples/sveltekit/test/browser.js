// Runs a SvelteKit app twice in Chromium, as SvelteKit builds it and as `trioxide svelte` does,
// and performs the same steps in both.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { extname, join, resolve } from "node:path";

import { launchChromium } from "../../../packages/trioxide/test/browser.js";

const example = resolve(import.meta.dirname, "..");
const repo = resolve(example, "../..");

/** TRIOXIDE_BIN, else the debug binary, which cargo brings up to date first. */
export function trioxide() {
  if (process.env.TRIOXIDE_BIN) return process.env.TRIOXIDE_BIN;
  execFileSync("cargo", ["build", "--quiet", "-p", "trioxide_cli"], { cwd: repo, stdio: "inherit" });
  return join(repo, "target/debug/trioxide");
}

const types = {
  ".css": "text/css",
  ".html": "text/html",
  ".js": "text/javascript",
  ".json": "application/json",
  ".wasm": "application/wasm",
};

/** Serves a directory, with its index.html where there is no file. */
async function serve(root) {
  const server = createServer((req, res) => {
    const path = join(root, decodeURIComponent(new URL(req.url, "http://localhost").pathname));
    const file = extname(path) && existsSync(path) ? path : join(root, "index.html");
    res.setHeader("Content-Type", types[extname(file)] ?? "application/octet-stream");
    res.end(readFileSync(file));
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  return server;
}

/** What someone using the page can tell. */
function observe() {
  const root = document.body.querySelector("div").cloneNode(true);
  for (const extra of root.querySelectorAll("script, template, #svelte-announcer")) extra.remove();
  const comments = document.createTreeWalker(root, NodeFilter.SHOW_COMMENT);
  const found = [];
  while (comments.nextNode()) found.push(comments.currentNode);
  for (const comment of found) comment.remove();
  // Their order can't be seen.
  for (const element of root.querySelectorAll("*")) {
    const attributes = [...element.attributes].sort((a, b) => (a.name < b.name ? -1 : 1));
    for (const { name } of attributes) element.removeAttribute(name);
    for (const { name, value } of attributes) element.setAttribute(name, value);
  }
  const inputs = [...document.querySelectorAll("input")];
  const styled = [...document.querySelectorAll("nav, main, main *")];
  return {
    url: location.pathname + location.search,
    title: document.title,
    announced: document.getElementById("svelte-announcer")?.innerText.trim(),
    html: root.innerHTML.replace(/svelte-[a-z0-9]+/g, "svelte").replace(/\s+/g, " ").trim(),
    inputs: inputs.map((input) => [input.value, input.checked, input.disabled]),
    focus: document.activeElement?.outerHTML.replace(/svelte-[a-z0-9]+/g, "svelte").replace(/<body[^]*/, "body"),
    styles: styled.map((element) => {
      const style = getComputedStyle(element);
      return [element.tagName, style.display, style.color, style.textDecorationLine, style.padding].join(" ");
    }),
    length: history.length,
  };
}

/** Builds `root` both ways; `run` performs steps in both and compares after each. */
export async function compare(root, run) {
  const sites = { kit: join(root, "build"), wasm: join(root, "build-wasm") };
  for (const site of Object.values(sites)) rmSync(site, { recursive: true, force: true });
  const kit = join(example, "node_modules/vite/bin/vite.js");
  execFileSync(process.execPath, [kit, "build", "--logLevel", "error"], { cwd: root, stdio: "pipe" });
  execFileSync(trioxide(), ["svelte", root], { stdio: "inherit" });

  const browser = await launchChromium();
  const servers = [];
  const pages = {};
  const logs = { kit: [], wasm: [] };
  const requests = [];
  try {
    for (const [name, site] of Object.entries(sites)) {
      const server = await serve(site);
      servers.push(server);
      const context = await browser.newContext({ baseURL: `http://127.0.0.1:${server.address().port}` });
      const page = await context.newPage();
      page.on("console", (message) => logs[name].push(message.text()));
      page.on("pageerror", (error) => logs[name].push(`uncaught: ${error.message}`));
      if (name === "wasm") page.on("request", (request) => requests.push(new URL(request.url()).pathname));
      pages[name] = page;
    }
    const step = async (description, act) => {
      await Promise.all(Object.values(pages).map((page) => act(page)));
      let seen;
      // SvelteKit navigates and updates asynchronously.
      for (const deadline = Date.now() + 5000; ; ) {
        seen = { kit: await pages.kit.evaluate(observe), wasm: await pages.wasm.evaluate(observe) };
        const same = JSON.stringify(seen.kit) === JSON.stringify(seen.wasm);
        if ((same && seen.kit.html) || Date.now() > deadline) break;
        await new Promise((done) => setTimeout(done, 20));
      }
      assert.deepEqual(seen.wasm, seen.kit, description);
      assert.ok(seen.kit.html, description);
      return seen.wasm;
    };
    await run(step);
    assert.deepEqual(logs.wasm, logs.kit, "console output");
    return { requests, logs: logs.wasm };
  } finally {
    await browser.close();
    for (const server of servers) server.close();
  }
}

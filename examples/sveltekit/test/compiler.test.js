// What the compiler generates for the example, and what it says about code it can't compile.
// `node --test --test-update-snapshots test/compiler.test.js` updates the snapshots.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { test } from "node:test";

import { trioxide } from "./browser.js";

const here = import.meta.dirname;
const binary = trioxide();
const asIs = { serializers: [(value) => value] };

function rust(app) {
  const args = ["svelte", app, "--emit=rust"];
  return spawnSync(binary, args, { encoding: "utf8", env: { ...process.env, NO_COLOR: "1" } });
}

test("the Rust generated for the example", (t) => {
  const { status, stdout, stderr } = rust(join(here, ".."));
  assert.equal(status, 0, stderr);
  t.assert.fileSnapshot(stdout, join(here, "snapshots/example.rs.txt"), asIs);
});

for (const name of ["unsupported", "unreadable"]) {
  test(`errors: ${name}`, (t) => {
    const { status, stderr } = rust(join(here, name));
    assert.equal(status, 1);
    const text = stderr.replaceAll(join(here, name), "").replace(/ +$/gm, "");
    t.assert.fileSnapshot(text, join(here, `snapshots/${name}.txt`), asIs);
  });
}

// The example, as SvelteKit builds it and as WASM: the same steps must look the same.

import assert from "node:assert/strict";
import { join } from "node:path";
import { test } from "node:test";

import { compare } from "./browser.js";

test("the example behaves as SvelteKit's build does", async () => {
  const { requests, logs } = await compare(join(import.meta.dirname, ".."), async (step) => {
    const click = (name) => (page) => page.getByRole("button", { name, exact: true }).click();
    const link = (name) => (page) => page.getByRole("link", { name }).click();

    await step("the start page", (page) => page.goto("/"));
    await step("counting up", click("+1"));
    await step("a larger step", (page) => page.getByLabel("Step").fill("6"));
    await step("more", click("+6"));
    const many = await step("a branch appears", click("+6"));
    assert.equal(many.title, "Count: 13");
    assert.match(many.html, /That is a lot/);
    await step("an empty number input", (page) => page.getByLabel("Step").fill(""));
    await step("adds nothing", click("+0"));
    await step("a decimal step", (page) => page.getByLabel("Step").fill("20.5"));
    await step("below zero", click("−20.5"));
    await step("reset", click("Reset"));

    await step("another page", link("Todos"));
    await step("a disabled button does nothing", (page) => page.getByLabel("New todo").press("Enter"));
    await step("typing", (page) => page.getByLabel("New todo").fill("  Compare — “them” 🦀 "));
    const added = await step("adding", (page) => page.getByLabel("New todo").press("Enter"));
    assert.match(added.html, /2 of 3 todos left/);
    await step("ticking", (page) =>
      page.getByRole("checkbox", { name: "Compile" }).click(),
    );
    await step("only open ones", click("open"));
    await step("ticking the last hides it", (page) =>
      page.getByRole("checkbox").click(),
    );
    await step("done ones", click("done"));
    await step("removing", click("Remove Compile it to WASM"));
    await step("all", click("all"));
    await step("removing", click("Remove Write a SvelteKit app"));
    const empty = await step("removing the last", (page) =>
      page.getByRole("button", { name: /Remove/ }).click(),
    );
    assert.match(empty.html, /Nothing to do/);

    const primes = await step("a page with data", link("Primes"));
    assert.match(primes.html, /168/);
    await step("the same page with other data", link("Ten times more"));
    await step("an error", link("Not a number"));
    await step("back", (page) => page.goBack());
    await step("back again", (page) => page.goBack());
    await step("forward", (page) => page.goForward());
    await step("state starts anew", link("Todos"));

    await step("opened directly", (page) => page.goto("/primes/100"));
    await step("a parameter that is encoded", (page) => page.goto("/primes/%31%30"));
    await step("an error opened directly", (page) => page.goto("/primes/-1"));
    await step("no such page", (page) => page.goto("/nowhere"));
    await step("a trailing slash", (page) => page.goto("/todos/"));
  });
  assert.deepEqual(logs, []);
  // Nothing of the app is JavaScript.
  assert.deepEqual([...new Set(requests)].filter((path) => path.endsWith(".js")), ["/app.js"]);
});

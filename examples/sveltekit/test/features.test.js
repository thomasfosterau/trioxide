// The parts of Svelte and SvelteKit that the example doesn't use.

import assert from "node:assert/strict";
import { join } from "node:path";
import { test } from "node:test";

import { compare } from "./browser.js";

test("the supported features behave as in SvelteKit's build", async () => {
  const { logs } = await compare(join(import.meta.dirname, "features"), async (step) => {
    const click = (name) => (page) => page.getByRole("button", { name }).click();
    const link = (name) => (page) => page.getByRole("link", { name }).click();

    const start = await step("the start page", (page) => page.goto("/"));
    assert.match(start.html, /0\.30000000000000004/);
    assert.match(start.html, /second: 2 → 1/);
    const moved = await step("changing objects in state", click("Move"));
    assert.match(moved.html, /moved first: 15 → 7\.5/);
    await step("and those put into it later", click("Move"));
    await step("hiding content", click("Toggle"));
    await step("checking", (page) => page.getByRole("checkbox").click());
    await step("showing it again", click("Toggle"));
    await step("setting a bound checkbox", click("Flip"));
    await step("logging", click("Log"));

    await step("typing in a row", (page) => page.getByLabel("note a").fill("kept"));
    await step("rows keep their elements", click("Rotate"));
    await step("adding a row", click("Push"));
    await step("rotating again", click("Rotate"));
    await step("the fallback", click("Clear"));
    await step("and back", click("Push"));

    await step("text", (page) => page.getByLabel("Name").fill("Svelte"));
    await step("null to a string", click("Text"));
    await step("and back to null", click("Text"));

    await step("layouts keep their state", click("Kept"));
    await step("a page in a group", link("Seven"));
    await step("a nested layout's state", click("Seen"));
    await step("the page's state", click("Clicked"));
    await step("is kept when only a parameter changes", link("Eight"));
    await step("a static path before a parameter", link("New"));
    await step("back", (page) => page.goBack());
    await step("an encoded parameter", link("Encoded"));
    await step("an error from load", link("None"));
    await step("back from it", (page) => page.goBack());
    await step("home", link("Home"));
  });
  assert.equal(logs[0], "points 4 1 false null é 0.30000000000000004 0");
});

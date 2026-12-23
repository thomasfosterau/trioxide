// Reads a SvelteKit app for trioxide: its routes, and its components as parsed by the app's own
// Svelte. Prints JSON (`App` in app.rs); positions are UTF-8 byte offsets.
//
// Usage: node read.mjs <app directory>

import { existsSync, readFileSync, readdirSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative, sep } from "node:path";
import { pathToFileURL } from "node:url";

const root = process.argv.at(-1);
const svelte = createRequire(join(root, "package.json")).resolve("svelte/compiler");
// It is a CommonJS bundle.
const { compile, parse } = (await import(pathToFileURL(svelte).href)).default;

const problems = [];
const components = new Map();
const modules = new Set();
const routes = [];

/** A function from UTF-16 to UTF-8 offsets in `text`. */
function byteOffsets(text) {
  const offsets = new Uint32Array(text.length + 1);
  let bytes = 0;
  for (let i = 0; i < text.length; i++) {
    offsets[i] = bytes;
    const code = text.charCodeAt(i);
    if (code < 0x80) bytes += 1;
    else if (code < 0x800) bytes += 2;
    // A surrogate pair is four bytes; counted at its second half.
    else if (code >= 0xd800 && code < 0xdc00) bytes += 0;
    else if (code >= 0xdc00 && code < 0xe000) bytes += 4;
    else bytes += 3;
  }
  offsets[text.length] = bytes;
  return (offset) => offsets[offset];
}

/** The elements in the template, including those inside blocks and snippets. */
function* elements(node) {
  if (node === null || typeof node !== "object") return;
  if (node.type === "RegularElement") yield node;
  for (const value of Object.values(node)) yield* elements(value);
}

/**
 * The styles of a component. Also gives each element that they can apply to its `scope`: the
 * class Svelte adds to it, found by compiling the component with numbered elements.
 */
function styles(source, ast, filename) {
  if (!ast.css) return compile(source, { filename, runes: true, generate: false }), "";
  const all = [...elements(ast.fragment)];
  let numbered = "";
  let end = 0;
  for (const [index, { start, name }] of all.entries()) {
    const at = start + 1 + name.length;
    numbered += `${source.slice(end, at)} data-trioxide="${index}"`;
    end = at;
  }
  let scope;
  const cssHash = ({ hash }) => (scope = `svelte-${hash(filename)}`);
  const options = { filename, runes: true, css: "external", cssHash };
  const css = compile(source, options).css?.code ?? "";
  const { code } = compile(numbered + source.slice(end), { ...options, generate: "server" }).js;
  // What follows a number, up to the next, is about its element.
  for (const [, index, rest] of code.matchAll(/data-trioxide\W+(\d+)([^]*?)(?=data-trioxide|$)/g)) {
    if (rest.includes(scope)) all[index].scope = scope;
  }
  return css;
}

/** The template without the insides of its expressions, which trioxide parses itself. */
function trim(node, offset, key) {
  if (Array.isArray(node)) return node.map((child) => trim(child, offset));
  if (node === null || typeof node !== "object") return node;
  const at = { start: offset(node.start), end: offset(node.end) };
  if (["expression", "test", "key", "context"].includes(key)) {
    return { ...at, name: node.type === "Identifier" ? node.name : null };
  }
  const out = {};
  for (const [key, value] of Object.entries(node)) {
    if (key !== "loc" && key !== "name_loc") out[key] = trim(value, offset, key);
  }
  return node.start === undefined ? out : { ...out, ...at };
}

function resolve(specifier, importer) {
  if (specifier.startsWith("$lib/")) return withExtension(join(root, "src/lib", specifier.slice(5)));
  if (specifier.startsWith(".") && !specifier.startsWith("./$")) {
    return withExtension(join(dirname(importer), specifier));
  }
  if (specifier.startsWith("#")) return createRequire(importer).resolve(specifier);
  return null;
}

function withExtension(path) {
  const candidates = [path, path.replace(/\.js$/, ".ts"), `${path}.ts`, join(path, "index.ts")];
  return candidates.find((candidate) => /\.\w+$/.test(candidate) && existsSync(candidate)) ?? null;
}

function component(path) {
  if (components.has(path)) return;
  const source = readFileSync(path, "utf8");
  const offset = byteOffsets(source);
  const file = relative(root, path).split(sep).join("/");
  components.set(path, null);
  let ast;
  let css;
  try {
    ast = parse(source, { modern: true });
    css = styles(source, ast, file);
  } catch (error) {
    if (!error.position) throw error;
    const [start, end] = error.position.map(offset);
    problems.push({ file: path, message: error.message.split("\n")[0], start, end });
    components.delete(path);
    return;
  }
  const imports = {};
  for (const statement of ast.instance?.content.body ?? []) {
    if (statement.type !== "ImportDeclaration") continue;
    const specifier = statement.source.value;
    let target = null;
    try {
      target = resolve(specifier, path);
    } catch {
      // Reported as an unsupported import.
    }
    if (!target) continue;
    imports[specifier] = target;
    if (target.endsWith(".svelte")) component(target);
    else if (/\.ts$/.test(target)) modules.add(target);
  }
  const unsupported = ast.module ?? (ast.options ? ast.options : null);
  if (unsupported) {
    problems.push({
      file: path,
      message: "`<script module>` and `<svelte:options>` aren't supported",
      start: offset(unsupported.start),
      end: offset(unsupported.end),
    });
  }
  components.set(path, {
    path,
    source,
    script: ast.instance
      ? { start: offset(ast.instance.content.start), end: offset(ast.instance.content.end), name: null }
      : null,
    fragment: trim(ast.fragment, offset),
    css,
    imports,
  });
}

function directory(path, segments, layouts) {
  const entries = readdirSync(path, { withFileTypes: true });
  const has = (name) => entries.some((entry) => entry.name === name);
  const known = ["+page.svelte", "+page.ts", "+layout.svelte", "+layout.ts"];
  for (const entry of entries) {
    if (entry.isFile() && entry.name.startsWith("+") && !known.includes(entry.name)) {
      problems.push({
        file: join(path, entry.name),
        message: "this kind of file isn't supported: only +page.svelte, +page.ts, +layout.svelte and the options in +layout.ts are",
        start: 0,
        end: 0,
      });
    }
  }
  if (has("+layout.ts")) layoutOptions.push(join(path, "+layout.ts"));
  if (has("+layout.svelte")) {
    layouts = [...layouts, join(path, "+layout.svelte")];
    component(layouts.at(-1));
  }
  if (has("+page.svelte")) {
    const page = join(path, "+page.svelte");
    const load = has("+page.ts") ? join(path, "+page.ts") : null;
    component(page);
    if (load) modules.add(load);
    routes.push({ segments, page, load, layouts });
  }
  for (const entry of entries) {
    if (!entry.isDirectory()) continue;
    // A group, `(name)`, isn't part of the path.
    const inner = /^\(.*\)$/.test(entry.name) ? segments : [...segments, entry.name];
    directory(join(path, entry.name), inner, layouts);
  }
}

const layoutOptions = [];
directory(join(root, "src/routes"), [], []);
const app = {
  template: readFileSync(join(root, "src/app.html"), "utf8"),
  routes,
  layout_options: layoutOptions,
  components: [...components.values()].filter(Boolean),
  modules: [...modules],
  problems,
};
process.stdout.write(JSON.stringify(app));

// The differential suite of `trioxide native` (docs/PLAN.md §8): every fixture that exports
// `main()` is compiled through Rust and must print exactly what Node prints for the same
// source with its types stripped.
//
// Each program also runs with a collection of cycles at nearly every chance, which must not change
// anything: freeing something in use would.
//
// A fixture that Node can't run has the right output in `expected.txt` instead.
//
// Fixtures are compiled into one program, so the runtime is linked once; its argument picks
// the fixture to run. Those with their own tsconfig.json get a program for each different one. Those
// about typed objects (`structs*`) get one too: a module that patches `Array.prototype` or the like
// turns typed objects off in all of its program. So do those about generators, which more turns
// off. Those for Node's modules get several, as rustc would need more memory than CI has for them
// all at once.
// Fixtures come from `fixtures/` here, which covers the language and its
// library piece by piece, and from tests/fixtures, tests/islands and tests/wasm.
//
// Set TRIOXIDE_BIN to use a prebuilt binary; otherwise `cargo build -p trioxide_cli` runs first.
// Set FIXTURE to a substring to compile and run only matching fixtures.
// Set PART to `1/3` to compile and run only the first of three parts, as CI's jobs do.

import assert from 'node:assert/strict';
import { execFile, execFileSync, spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, '../..');
const outDir = path.join(here, '.out');
const run = promisify(execFile);

/** Fixtures that `trioxide native` can't compile yet, and why. */
const UNSUPPORTED = {
  'tests/fixtures/jsx': 'its JSX runtime is an npm package',
};

function discover(dir, found = []) {
  for (const name of readdirSync(dir).sort()) {
    const child = path.join(dir, name);
    if (name === 'node_modules') continue;
    if (statSync(child).isDirectory()) discover(child, found);
    else if (name === 'input.ts' && /export .*\bmain\b/.test(readFileSync(child, 'utf8'))) found.push(dir);
  }
  return found;
}

const fixtures = ['tests/native/fixtures', 'tests/fixtures', 'tests/islands', 'tests/wasm']
  .flatMap((root) => discover(path.join(repo, root)))
  .map((dir) => path.relative(repo, dir))
  .filter((name) => !name.startsWith('tests/fixtures/analysis/'))
  .filter((name) => !process.env.FIXTURE || name.includes(process.env.FIXTURE));
const supported = fixtures.filter((name) => !(name in UNSUPPORTED));
const [part, parts] = (process.env.PART ?? '1/1').split('/').map(Number);
assert.ok(part >= 1 && part <= parts, `PART is ${process.env.PART}`);

/** The program: runs the fixture its argument names, and prints what that returns. */
function entry(names, directory) {
  const cases = names.map((name) => `  ${JSON.stringify(name)}: () => import('${directory}/${name}/input.js'),`);
  return `const fixtures: Record<string, () => Promise<{ main(): unknown }>> = {
${cases.join('\n')}
};
const result = await (await fixtures[process.argv[2]]()).main();
if (result !== undefined) console.log(String(result));
`;
}

let trioxide = process.env.TRIOXIDE_BIN;

/** How many fixtures for Node's modules share a program. */
const MODULE_FIXTURES = 36;

/** Whether a fixture is about typed objects, and leaves the built-ins as they are, also as values. */
const isTyped = (name) => /^tests\/native\/fixtures\/(structs|strings|swaps|lexing|globals-direct|declared|dates-typed)(?!-patched|-instances|-thrown-elsewhere)/.test(name);

/** The same for generators without objects, which any `prototype` in the program turns off. */
const isGenerating = (name) => /fixtures\/structs-(generators|generator-loops|iterator-methods|own-iterators|async-generators|async-delegation|async-loops|memory-together)$/.test(name);

/** The fixtures that share a program, by the contents of their tsconfig.json and their part. */
const programs = new Map();
let modules = 0;
for (const name of supported) {
  const own = path.join(repo, name, 'tsconfig.json');
  const config = readFileSync(existsSync(own) ? own : path.join(repo, 'tests/fixtures/tsconfig.json'), 'utf8');
  // 0 is the fixtures for no module.
  const group = name.startsWith('tests/native/fixtures/node/') ? 1 + Math.floor(modules++ / MODULE_FIXTURES) : 0;
  if (group % parts !== part - 1) continue;
  const key = `${group} ${isTyped(name)} ${isGenerating(name)} ${config}`;
  if (!programs.has(key)) {
    programs.set(key, { root: path.join(outDir, `program-${programs.size}`), config, names: [] });
  }
  programs.get(key).names.push(name);
}

/** The program each fixture of this part is in. */
const binaries = new Map(
  [...programs.values()].flatMap(({ root, names }) => names.map((name) => [name, path.join(root, 'fixtures')])),
);

/** Strips the types of every module of `name` into \`.out/node\`. */
function strip(name) {
  const from = path.join(repo, name);
  const to = path.join(outDir, 'node', name);
  mkdirSync(to, { recursive: true });
  for (const file of readdirSync(from)) {
    if (file.endsWith('.js')) copyFileSync(path.join(from, file), path.join(to, file));
    if (!/(?<!\.d)\.ts$/.test(file)) continue;
    const code = execFileSync(trioxide, ['strip', '--root', from, path.join(from, file)], { encoding: 'utf8' });
    writeFileSync(path.join(to, file.replace(/\.ts$/, '.js')), code);
  }
}

/** Compiled programs don't know their source positions: stacks have one line without any. */
function withoutPositions(text) {
  return text.replace(/^( *)at .*(?:\n\1at .*)*/gm, '$1at <anonymous>');
}

/** Runs a program to its end, whatever its exit code. */
async function execute(file, args, env = {}) {
  try {
    const { stdout, stderr } = await run(file, args, {
      encoding: 'utf8',
      timeout: 60_000,
      env: { ...process.env, ...env },
    });
    return { code: 0, stdout, stderr };
  } catch (error) {
    if (typeof error.code !== 'number') throw error;
    return { code: error.code, stdout: error.stdout, stderr: error.stderr };
  }
}

// Built before any test is registered: without a program there is nothing to test.
if (!trioxide) {
  execFileSync('cargo', ['build', '--quiet', '-p', 'trioxide_cli'], { cwd: repo, stdio: 'inherit' });
  trioxide = path.join(repo, 'target/debug/trioxide');
}
rmSync(path.join(outDir, 'node'), { recursive: true, force: true });
mkdirSync(path.join(outDir, 'node'), { recursive: true });
writeFileSync(path.join(outDir, 'node/package.json'), '{ "type": "module" }\n');
for (const name of binaries.keys()) strip(name);
for (const { root, config, names } of programs.values()) {
  mkdirSync(root, { recursive: true });
  writeFileSync(path.join(root, 'tsconfig.json'), config);
  // They share a cache, so the runtime is compiled once.
  writeFileSync(path.join(root, 'trioxide.json'), '{ "cacheDir": "../.cache" }\n');
  writeFileSync(path.join(root, 'entry.ts'), entry(names, '../../../..'));
  const built = spawnSync(
    trioxide,
    ['native', path.join(root, 'entry.ts'), '--root', root, '-o', path.join(root, 'fixtures')],
    { encoding: 'utf8' },
  );
  assert.equal(built.status, 0, `trioxide native failed:\n${built.stderr}`);
}

for (const name of fixtures) {
  if (name in UNSUPPORTED ? part !== 1 : !binaries.has(name)) continue;
  test(name, { concurrency: true, skip: UNSUPPORTED[name] }, async () => {
    const expected = path.join(repo, name, 'expected.txt');
    if (existsSync(expected)) {
      const native = await execute(binaries.get(name), [name]);
      assert.equal(native.stdout, readFileSync(expected, 'utf8'), native.stderr);
      return;
    }
    const module = path.join(outDir, 'node', name, 'input.js');
    const script = `const result = await (await import(${JSON.stringify(module)})).main();
      if (result !== undefined) console.log(String(result));`;
    const [node, native, collecting, sharing] = await Promise.all([
      execute(process.execPath, ['--input-type=module', '--eval', script]),
      execute(binaries.get(name), [name]),
      execute(binaries.get(name), [name], { TRIOXIDE_COLLECT_EVERY: '1' }),
      // Threads share loops however small.
      /loops|typed-array/.test(name) && execute(binaries.get(name), [name], { TRIOXIDE_SHARE_LOOPS_FROM: '1' }),
    ]);
    assert.equal(node.code, 0, `the fixture failed in Node:\n${node.stderr}`);
    assert.equal(native.stdout, withoutPositions(node.stdout), native.stderr);
    assert.equal(native.code, 0, native.stderr);
    // Warnings have the id of their process.
    const withoutId = (own) => ({ ...own, stderr: own.stderr.replace(/^\(node:\d+\)/gm, '(node)') });
    assert.deepEqual(withoutId(collecting), withoutId(native));
    if (sharing) assert.deepEqual(withoutId(sharing), withoutId(native));
  });
}

// A program with threads (`node:worker_threads`) prints what it prints in Node.
//
// It is compiled on its own, since only programs with workers have what threads need.
//
// Set TRIOXIDE_BIN to use a prebuilt binary; otherwise `cargo build -p trioxide_cli` runs first.

import assert from 'node:assert/strict';
import { execFile, execFileSync, spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, '../../..');
const run = promisify(execFile);
let trioxide = process.env.TRIOXIDE_BIN;
if (!trioxide) {
  execFileSync('cargo', ['build', '--quiet', '-p', 'trioxide_cli'], { cwd: repo, stdio: 'inherit' });
  trioxide = path.join(repo, 'target/debug/trioxide');
}

const root = path.join(here, '../.out/workers');
const node = path.join(root, 'node');
mkdirSync(node, { recursive: true });
writeFileSync(path.join(node, 'package.json'), '{ "type": "module" }\n');
writeFileSync(path.join(root, 'package.json'), '{ "type": "module" }\n');
copyFileSync(path.join(repo, 'tests/fixtures/tsconfig.json'), path.join(root, 'tsconfig.json'));
// It shares a cache with the other native tests, so the runtime is compiled once.
writeFileSync(path.join(root, 'trioxide.json'), '{ "cacheDir": "../.cache" }\n');
for (const name of ['main', 'shared', 'worker']) {
  const source = path.join(here, `${name}.ts`);
  copyFileSync(source, path.join(root, `${name}.ts`));
  const code = execFileSync(trioxide, ['strip', '--root', here, source], { encoding: 'utf8' });
  writeFileSync(path.join(node, `${name}.js`), code);
}
const program = path.join(root, 'main');
const built = spawnSync(trioxide, ['native', path.join(root, 'main.ts'), '--root', root, '-o', program], {
  encoding: 'utf8',
});
assert.equal(built.status, 0, built.stderr);

/** Compiled programs don't know their source positions: stacks have one line without any. */
const withoutPositions = (text) => text.replace(/^( *)at .*?( \{|,)?$(?:\n\1at .*?( \{|,)?$)*/gm, '$1at <anonymous>$2$3');

test('threads', async () => {
  const options = (env) => ({ cwd: root, timeout: 60_000, env: { ...process.env, ...env } });
  const [expected, actual, collecting] = await Promise.all([
    run(process.execPath, [path.join(node, 'main.js')], options()),
    run(program, options()),
    run(program, options({ TRIOXIDE_COLLECT_EVERY: '1' })),
  ]);
  assert.equal(actual.stdout, withoutPositions(expected.stdout), actual.stderr);
  assert.equal(collecting.stdout, actual.stdout, collecting.stderr);
});

test('the memory of ended workers is freed', { skip: process.platform !== 'linux' }, async () => {
  const { stdout } = await run(program, ['many'], { cwd: root, timeout: 60_000 });
  // Each needs about two megabytes.
  assert.ok(Number(stdout) < 20, `100 workers left ${stdout.trim()} MB`);
});

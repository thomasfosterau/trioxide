// Programs with CommonJS files, JSON and packages: each prints what it prints in Node.
//
// `packages` stands for `node_modules`, which Git ignores.

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, readdirSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';

const here = import.meta.dirname;
const repo = path.resolve(here, '../../..');
const outDir = path.join(here, '../.out/commonjs');

let trioxide = process.env.TRIOXIDE_BIN;
if (!trioxide) {
  execFileSync('cargo', ['build', '--quiet', '-p', 'trioxide_cli'], { cwd: repo, stdio: 'inherit' });
  trioxide = path.join(repo, 'target/debug/trioxide');
}

function program(name) {
  const directory = path.join(outDir, name);
  rmSync(directory, { recursive: true, force: true });
  cpSync(path.join(here, name), directory, { recursive: true });
  if (existsSync(path.join(directory, 'packages'))) {
    renameSync(path.join(directory, 'packages'), path.join(directory, 'node_modules'));
  }
  // Not what is above, which says that all files are ES modules.
  writeFileSync(path.join(directory, 'package.json'), '{}\n');
  // They share a cache with the other native tests, so the runtime is compiled once.
  writeFileSync(path.join(directory, 'trioxide.json'), '{ "cacheDir": "../../.cache" }\n');
  const entry = path.join(directory, readdirSync(directory).find((file) => /^main\.\w+$/.test(file)));
  const binary = path.join(directory, 'program');
  execFileSync(trioxide, ['native', entry, '--root', directory, '-o', binary], {
    stdio: ['ignore', 'ignore', 'pipe'],
  });
  return { entry, binary };
}

for (const name of ['requires', 'imports', 'sloppy', 'with', 'eval', 'calls', 'groups', 'own-arguments', 'paths', 'entry', 'top-return', 'unreached']) {
  test(name, () => {
    const { entry, binary } = program(name);
    const expected = execFileSync(process.execPath, [entry], { encoding: 'utf8' });
    assert.equal(execFileSync(binary, { encoding: 'utf8' }), expected);
    const collecting = { ...process.env, TRIOXIDE_COLLECT_EVERY: '1' };
    assert.equal(execFileSync(binary, { encoding: 'utf8', env: collecting }), expected);
  });
}

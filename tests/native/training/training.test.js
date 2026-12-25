// `trioxide native --train`: builds a program for how a command uses it.
//
// Set TRIOXIDE_BIN to use a prebuilt binary; otherwise `cargo build -p trioxide_cli` runs first.

import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, '../../..');
let trioxide = process.env.TRIOXIDE_BIN;
if (!trioxide) {
  execFileSync('cargo', ['build', '--quiet', '-p', 'trioxide_cli'], { cwd: repo, stdio: 'inherit' });
  trioxide = path.join(repo, 'target/debug/trioxide');
}

const root = path.join(here, '../.out/training');
const program = path.join(root, 'program');
mkdirSync(root, { recursive: true });
copyFileSync(path.join(here, 'program.ts'), path.join(root, 'program.ts'));
copyFileSync(path.join(repo, 'tests/fixtures/tsconfig.json'), path.join(root, 'tsconfig.json'));
writeFileSync(path.join(root, 'trioxide.json'), '{ "environment": "web", "cacheDir": ".cache" }');

function train(command) {
  const args = ['native', path.join(root, 'program.ts'), '--root', root, '-o', program, '--train', command];
  return spawnSync(trioxide, args, { encoding: 'utf8' });
}

test('a program is built for what a training counted, even if that killed it', () => {
  const built = train('"$TRIOXIDE_PROGRAM" & sleep 1; kill -9 $!');
  assert.equal(built.status, 0, built.stderr);
  const profiles = readdirSync(path.join(root, '.cache/native/training')).filter((name) => name.endsWith('.profdata'));
  assert.equal(profiles.length, 1);
  assert.equal(execFileSync(program, { encoding: 'utf8' }), '21\n');
});

test('a training that fails or runs nothing is an error', () => {
  const failed = train('exit 3');
  assert.equal(failed.status, 1);
  assert.match(failed.stderr, /exit 3: the training failed \(exit status: 3\)/);
  const nothing = train('true');
  assert.equal(nothing.status, 1);
  assert.match(nothing.stderr, /the training didn't run the program, whose path is in \$TRIOXIDE_PROGRAM/);
});

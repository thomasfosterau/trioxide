// Programs compiled for other environments than Node (`environment` in trioxide.json): they have
// no more than their environment does, and what they do have works.
//
// Set TRIOXIDE_BIN to use a prebuilt binary; otherwise `cargo build -p trioxide_cli` runs first.

import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, writeFileSync } from 'node:fs';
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

/** Compiles a program for an environment and runs it. */
function run(name, environment) {
  const root = path.join(here, '../.out/environments', name);
  mkdirSync(root, { recursive: true });
  copyFileSync(path.join(here, `${name}.ts`), path.join(root, `${name}.ts`));
  copyFileSync(path.join(repo, 'tests/fixtures/tsconfig.json'), path.join(root, 'tsconfig.json'));
  // They share a cache with the other native tests, so the runtime is compiled once.
  writeFileSync(path.join(root, 'trioxide.json'), JSON.stringify({ environment, cacheDir: '../../.cache' }));
  const program = path.join(root, name);
  const built = spawnSync(trioxide, ['native', path.join(root, `${name}.ts`), '--root', root, '-o', program], {
    encoding: 'utf8',
  });
  assert.equal(built.status, 0, built.stderr);
  const { status, stdout, stderr } = spawnSync(program, { encoding: 'utf8', timeout: 60_000 });
  assert.equal(status, 0, stderr);
  return stdout;
}

test('the web has no more than its globals', () => {
  assert.equal(
    run('web', 'web'),
    `process: undefined, false
Buffer: undefined, false
setImmediate: undefined, false
clearImmediate: undefined, false
undefined undefined
ReferenceError: process is not defined
https://example.com/b?c=d
some text
some text
hello
186,120,22,191 36
true a false
true
3
`,
  );
});

test('the bare language has only its own globals, and what is added', () => {
  // A global that is missing here is new: either the language's, or one that
  // `trioxide_translate/src/environment.rs` has to list.
  const language = `AggregateError Array ArrayBuffer AsyncDisposableStack Atomics BigInt BigInt64Array
    BigUint64Array Boolean DataView Date DisposableStack Error EvalError FinalizationRegistry Float16Array
    Float32Array Float64Array Function Infinity Int16Array Int32Array Int8Array Iterator JSON Map Math NaN
    Number Object Promise Proxy RangeError ReferenceError Reflect RegExp Set SharedArrayBuffer String
    SuppressedError Symbol SyntaxError TypeError URIError Uint16Array Uint32Array Uint8Array
    Uint8ClampedArray WeakMap WeakRef WeakSet decodeURI decodeURIComponent encodeURI encodeURIComponent
    escape eval globalThis isFinite isNaN parseFloat parseInt undefined unescape`.split(/\s+/);
  const names = run('language', { extends: 'ecmascript', globals: { console: true } });
  assert.deepEqual(names.trimEnd().split('\n'), [...language, 'console'].sort());
});

test('an environment can be changed by name', () => {
  const environment = {
    extends: 'web',
    globals: { fetch: false },
    modules: { 'node:buffer': true, events: true },
  };
  assert.equal(run('custom', environment), 'undefined undefined undefined false\n74657874\n[ 1 ]\n');
});

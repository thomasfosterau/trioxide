// Programs that are tests with `node:test` report what they do in Node, with each reporter and with
// the flags that Node also takes from NODE_OPTIONS.
//
// Set TRIOXIDE_BIN to use a prebuilt binary; otherwise `cargo build -p trioxide_cli` runs first.

import assert from 'node:assert/strict';
import { execFile, execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, '../../..');
let trioxide = process.env.TRIOXIDE_BIN;
if (!trioxide) {
  execFileSync('cargo', ['build', '--quiet', '-p', 'trioxide_cli'], { cwd: repo, stdio: 'inherit' });
  trioxide = path.join(repo, 'target/debug/trioxide');
}

const root = path.join(here, '../.out/node-test');
const node = path.join(root, 'node');

before(() => {
  mkdirSync(node, { recursive: true });
  for (const dir of [root, node]) writeFileSync(path.join(dir, 'package.json'), '{ "type": "module" }\n');
  copyFileSync(path.join(repo, 'tests/fixtures/tsconfig.json'), path.join(root, 'tsconfig.json'));
  // It shares a cache with the other native tests, so the runtime is compiled once.
  writeFileSync(path.join(root, 'trioxide.json'), '{ "cacheDir": "../.cache" }\n');
  for (const name of ['suites', 'filters']) {
    const source = path.join(root, `${name}.ts`);
    copyFileSync(path.join(here, `${name}.ts`), source);
    const code = execFileSync(trioxide, ['strip', '--root', root, source], { encoding: 'utf8' });
    writeFileSync(path.join(node, `${name}.js`), code);
    execFileSync(trioxide, ['native', source, '--root', root, '-o', path.join(root, name)], { stdio: 'pipe' });
  }
});

function start(command, args, env) {
  const { NODE_TEST_CONTEXT, ...own } = process.env;
  return new Promise((resolve) => {
    execFile(command, args, { cwd: root, timeout: 60_000, env: { ...own, ...env } }, (error, stdout, stderr) => {
      resolve({ code: error ? (error.code ?? error.signal) : 0, stdout, stderr });
    });
  });
}

/** Leaves out how long tests took and where they are, which compiled programs don't know. */
const comparable = (text) =>
  text
    .replace(/^ *location: .*\n/gm, '')
    .replace(/^ *stack: \|-\n(?:.*\n)*?(?= *(?:\.\.\.|[a-z_]+:(?: .*)?)$)/gm, '')
    .replace(/^test at .*\n/gm, '')
    .replace(/(Test (?:hook )?"[^"]*") at \S+:\d+:\d+ generated/g, '$1 generated')
    .replace(/(duration_ms:?) [\d.]+/g, '$1 0')
    .replace(/\(\d[\d.]*ms\)/g, '(0ms)')
    .replace(/ time="[\d.]+"/g, ' time="0"');

/**
 * The words of what `util.inspect` shows of errors. It puts those without a stack in brackets, and whether
 * one has a stack differs, since Node leaves its own functions out.
 */
const words = (text) =>
  text
    .replace(/^ *at .*?( \{|,)?$/gm, '$1')
    .replace(/^ *\.{3} \d+ lines matching cause stack trace \.{3}$/gm, '')
    .replace(/[\s[\]]+/g, '\n');

async function compare(name, flags, files = () => ({}), simplify = comparable) {
  const env = { NODE_OPTIONS: flags.join(' ') };
  const [expected, actual] = await Promise.all([
    start(process.execPath, [path.join(node, `${name}.js`)], { ...env, ...files('node') }),
    start(path.join(root, name), [], { ...env, ...files('compiled') }),
  ]);
  assert.equal(simplify(actual.stdout), simplify(expected.stdout), actual.stderr);
  assert.equal(actual.stderr, expected.stderr);
  assert.equal(actual.code, expected.code);
  return actual;
}

/** Snapshots that this test writes, as only Node's command line can. */
const expectedSnapshots = path.join(root, 'expected.snapshot');
const snapshots = () => ({ SNAPSHOTS: expectedSnapshots, SNAPSHOT_FILE: path.join(root, 'expected.json') });

for (const reporter of ['tap', 'spec', 'dot', 'junit']) {
  test(`every outcome, reported as ${reporter}`, async () => {
    const simplify = reporter === 'tap' ? comparable : (text) => words(comparable(text));
    const { code } = await compare('suites', [`--test-reporter=${reporter}`], undefined, simplify);
    assert.equal(code, 1);
  });
}

test('the reporter without flags', () => compare('filters', []));

test('snapshots', async () => {
  rmSync(expectedSnapshots, { force: true });
  await start(process.execPath, ['--test-update-snapshots', path.join(node, 'suites.js')], snapshots());
  const { stdout } = await compare('suites', ['--test-reporter=tap'], snapshots);
  assert.match(stdout, /^ok \d+ - has snapshots$/m);
  assert.match(stdout, /^ok \d+ - has a snapshot in a file$/m);

  const own = { SNAPSHOTS: path.join(root, 'own.snapshot'), SNAPSHOT_FILE: path.join(root, 'own.json') };
  await start(path.join(root, 'suites'), [], { ...own, NODE_OPTIONS: '--test-update-snapshots' });
  assert.equal(readFileSync(own.SNAPSHOTS, 'utf8'), readFileSync(expectedSnapshots, 'utf8'));
  assert.equal(readFileSync(own.SNAPSHOT_FILE, 'utf8'), readFileSync(path.join(root, 'expected.json'), 'utf8'));
});

for (const flags of [
  ['--test-only'],
  ['--test-name-pattern=banana'],
  ['--test-name-pattern="/^FRUIT citrus/i"', '--test-name-pattern', 'leek'],
  ['--test-skip-pattern=e'],
  ['--test-name-pattern=fruit', '--test-skip-pattern=citrus'],
]) {
  test(flags.join(' '), () => compare('filters', ['--test-reporter=spec', ...flags]));
}

test('several reporters', async () => {
  const report = (kind) => path.join(root, `${kind}.xml`);
  const flags = (kind) => [
    '--test-reporter=dot',
    '--test-reporter-destination=stderr',
    '--test-reporter=junit',
    `--test-reporter-destination=${report(kind)}`,
  ];
  const run = (kind, command, args) => start(command, args, { NODE_OPTIONS: flags(kind).join(' ') });
  const expected = await run('node', process.execPath, [path.join(node, 'filters.js')]);
  const actual = await run('compiled', path.join(root, 'filters'), []);
  assert.deepEqual(actual, expected);
  const read = (kind) => comparable(readFileSync(report(kind), 'utf8'));
  assert.equal(read('compiled'), read('node'));
});

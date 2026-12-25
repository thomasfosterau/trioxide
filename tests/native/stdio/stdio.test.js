// What a program does with the streams it's started with is what it does in Node, whether they are
// pipes, files or a terminal. The terminal is one that `script` makes, on Linux.
//
// Set TRIOXIDE_BIN to use a prebuilt binary; otherwise `cargo build -p trioxide_cli` runs first.

import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, openSync, writeFileSync } from 'node:fs';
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

const root = path.join(here, '../.out/stdio');
mkdirSync(root, { recursive: true });
writeFileSync(path.join(root, 'package.json'), '{ "type": "module" }\n');
copyFileSync(path.join(repo, 'tests/fixtures/tsconfig.json'), path.join(root, 'tsconfig.json'));
// It shares a cache with the other native tests, so the runtime is compiled once.
writeFileSync(path.join(root, 'trioxide.json'), '{ "cacheDir": "../.cache" }\n');
const source = path.join(root, 'main.ts');
copyFileSync(path.join(here, 'main.ts'), source);
const script = path.join(root, 'main.js');
writeFileSync(script, execFileSync(trioxide, ['strip', '--root', root, source], { encoding: 'utf8' }));
const program = path.join(root, 'main');
const built = spawnSync(trioxide, ['native', source, '--root', root, '-o', program], { encoding: 'utf8' });
assert.equal(built.status, 0, built.stderr);

/** Runs a program, which gets each part of the input once it wrote what goes before that. */
async function run([file, ...args], input, stdio = 'pipe') {
  const child = spawn(file, args, { stdio: [stdio, 'pipe', 'pipe'], timeout: 20_000 });
  let output = '';
  let errors = '';
  const steps = [...input];
  let seen = 0;
  const advance = () => {
    while (steps.length > 0) {
      const [awaited, text] = steps[0];
      const at = output.indexOf(awaited, seen);
      if (at === -1) return;
      seen = at + awaited.length;
      steps.shift();
      if (text === null) child.stdin.end();
      else child.stdin.write(text);
    }
  };
  child.stdout.on('data', (chunk) => {
    output += chunk;
    advance();
  });
  child.stderr.on('data', (chunk) => (errors += chunk));
  child.stdin?.on('error', () => {});
  advance();
  const code = await new Promise((resolve) => child.on('close', resolve));
  child.stdin?.destroy();
  return { code, output, errors };
}

async function compare(args, input, makeInput = () => 'pipe', wrap = (command) => command) {
  const commands = [[process.execPath, script], [program]];
  const [expected, actual] = await Promise.all(
    commands.map((command) => run(wrap([...command, ...args]), input, makeInput())),
  );
  assert.deepEqual(actual, expected);
}

const text = 'one\ntwo ü\r\nthree';
for (const name of ['iterate', 'text', 'readable', 'pipe', 'lines']) {
  test(`${name}, of a pipe`, () => compare([name], [['', text], ['', null]]));
  test(`${name}, of a file`, () => {
    const file = path.join(root, `${name}.txt`);
    writeFileSync(file, text);
    return compare([name], [], () => openSync(file));
  });
  test(`${name}, of nothing`, () => compare([name], [], () => 'ignore'));
}
test('a large input', () => compare(['iterate'], [['', 'x'.repeat(3_000_000)], ['', null]]));
test('a large input, through', () => compare(['pipe'], [['', 'x'.repeat(3_000_000)], ['', null]]));
test('questions', () => compare(['ask'], [['name? ', 'Ada\n'], ['age? ', '36\n']]));
for (const name of ['ignore', 'pause', 'unref']) test(name, () => compare([name], [['', 'text']]));

const quote = (word) => `'${word}'`;
const inTerminal = (command) => [
  'script',
  '-qec',
  `stty cols 30 rows 10; TERM=xterm exec ${command.map(quote).join(' ')}`,
  '/dev/null',
];
const terminal = { skip: process.platform !== 'linux' };
const typed = (name, input) => test(`${name}, in a terminal`, terminal, () => compare([name], input, () => 'pipe', inTerminal));
typed('terminal', [
  ['> ', 'hello world'],
  ['world', '\x1b[D\x1b[D!'],
  ['!', '\r'],
  ['line', 'he'],
  ['> \x1b[3Ghe', '\t\t'],
  ['help', '\x1b[A'],
  ['wor!ld', '\x03'],
]);
typed('raw', [['ready', 'a'], ['"a"', '\x03'], ['u0003"', 'q']]);
typed('lines', [['', 'first\n'], ['line first', 'second\n'], ['line second', '\x04']]);
test('the terminal is as before afterwards', terminal, () => {
  const wrap = (command) => {
    const line = `stty -a | grep -o '.icanon' | head -1; ${command.map(quote).join(' ')}; stty -a | grep -o '.icanon' | head -1`;
    return ['script', '-qec', line, '/dev/null'];
  };
  return compare(['raw'], [['ready', 'q']], () => 'pipe', wrap);
});
test('a terminal that changes its size', terminal, () => {
  // `stty` sets one number at a time, so changing both is two changes, which a program can see apart.
  const wrap = (command) => {
    const line = `stty cols 30 rows 10; (sleep 1; stty cols 50 < /dev/tty) & ${command.map(quote).join(' ')}`;
    return ['script', '-qec', line, '/dev/null'];
  };
  return compare(['resize'], [], () => 'pipe', wrap);
});

// `serverThreads`: servers that several threads answer for, each with a copy of the program.
//
// Set TRIOXIDE_BIN to use a prebuilt binary; otherwise `cargo build -p trioxide_cli` runs first.

import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { copyFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { Agent, get } from 'node:http';
import { createServer } from 'node:net';
import path from 'node:path';
import { describe, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, '../../..');
let trioxide = process.env.TRIOXIDE_BIN;
if (!trioxide) {
  execFileSync('cargo', ['build', '--quiet', '-p', 'trioxide_cli'], { cwd: repo, stdio: 'inherit' });
  trioxide = path.join(repo, 'target/debug/trioxide');
}

const root = path.join(here, '../.out/server-threads');
mkdirSync(root, { recursive: true });
writeFileSync(path.join(root, 'package.json'), '{ "type": "module" }\n');
copyFileSync(path.join(repo, 'tests/fixtures/tsconfig.json'), path.join(root, 'tsconfig.json'));
// It shares a cache with the other native tests, so the runtime is compiled once.
writeFileSync(path.join(root, 'trioxide.json'), '{ "cacheDir": "../.cache", "serverThreads": 3 }\n');

function build(name) {
  copyFileSync(path.join(here, `${name}.ts`), path.join(root, `${name}.ts`));
  const program = path.join(root, name);
  const built = spawnSync(trioxide, ['native', path.join(root, `${name}.ts`), '--root', root, '-o', program], {
    encoding: 'utf8',
  });
  assert.equal(built.status, 0, built.stderr);
  return program;
}

/** Runs a server for as long as `use` takes, which gets it once it listens. */
async function serve(program, env, use) {
  const child = spawn(program, { cwd: root, env: { ...process.env, ...env } });
  const server = { child, stdout: '', stderr: '' };
  child.stderr.on('data', (chunk) => (server.stderr += chunk));
  try {
    await new Promise((resolve, reject) => {
      child.once('exit', (code) => reject(new Error(`exited with ${code}: ${server.stderr}`)));
      child.stdout.on('data', (chunk) => {
        server.stdout += chunk;
        if (server.stdout.includes('\n')) resolve();
      });
    });
    await use(server);
  } finally {
    child.kill('SIGKILL');
  }
}

/** The body of the response, over a connection that stays open until `agent` is destroyed. */
function read(agent, port, url = '/') {
  return new Promise((resolve, reject) => {
    const request = get({ host: '127.0.0.1', port, path: url, agent }, (response) => {
      let body = '';
      response.setEncoding('utf8');
      response.on('data', (chunk) => (body += chunk));
      response.on('end', () => resolve(body));
      response.on('error', reject);
    });
    request.on('error', reject);
  });
}

/** What `use` gives, with an agent that keeps each connection. */
async function connected(use) {
  const agent = new Agent({ keepAlive: true });
  try {
    return await use(agent);
  } finally {
    agent.destroy();
  }
}

const count = (values) => {
  const counts = new Map();
  for (const value of values) counts.set(value, (counts.get(value) ?? 0) + 1);
  return [...counts.values()];
};

describe('a server compiled with its types', () => {
  const program = build('typed');

  async function freePort() {
    const server = createServer().listen(0, '127.0.0.1');
    await once(server, 'listening');
    const { port } = server.address();
    server.close();
    await once(server, 'close');
    return port;
  }

  test('shares out connections evenly, and only writes once that it listens', async () => {
    const port = await freePort();
    await serve(program, { PORT: port }, async (server) => {
      await connected(async (agent) => {
        const first = await Promise.all(Array.from({ length: 6 }, () => read(agent, port)));
        // Two requests waited together on each of three threads, which counts down as they end.
        assert.deepEqual(first.sort(), ['1 2', '1 2', '1 2', '2 2', '2 2', '2 2']);
      });
      assert.equal(server.stdout, 'listening\n');
    });
  });

  test('answers on other threads while one is busy', async () => {
    const port = await freePort();
    await serve(program, { PORT: port }, () =>
      connected(async (agent) => {
        const ended = [];
        await Promise.all([
          read(agent, port, '/busy').then(() => ended.push('busy')),
          read(agent, port).then(() => ended.push('other')),
        ]);
        assert.deepEqual(ended, ['other', 'busy']);
      }),
    );
  });

  test('has as many threads as `TRIOXIDE_THREADS` says', async () => {
    const port = await freePort();
    await serve(program, { PORT: port, TRIOXIDE_THREADS: 1 }, () =>
      connected(async (agent) => {
        const answers = await Promise.all(Array.from({ length: 4 }, () => read(agent, port)));
        assert.deepEqual(answers.sort(), ['1 4', '2 4', '3 4', '4 4']);
      }),
    );
  });
});

describe('a server that is translated', () => {
  const program = build('translated');
  const ports = (server) => /^listening (\d+) (\d+)\n/.exec(server.stdout).slice(1).map(Number);

  test('shares out connections evenly, on each of its ports', () =>
    serve(program, {}, async (server) => {
      const [port, other] = ports(server);
      assert.notEqual(port, other);
      for (const own of [port, other]) {
        await connected(async (agent) => {
          const bodies = await Promise.all(Array.from({ length: 6 }, () => read(agent, own)));
          const answers = bodies.map((body) => JSON.parse(body));
          assert.deepEqual(count(answers.map((it) => it.copy)), [2, 2, 2]);
          assert.ok(answers.every((it) => it.port === own));
        });
      }
      assert.equal(server.stdout, `listening ${port} ${other}\n`);
    }));

  test('answers on other threads while one is busy, and what each writes arrives', () =>
    serve(program, {}, async (server) => {
      const [port] = ports(server);
      await connected(async (agent) => {
        const ended = [];
        await Promise.all([
          read(agent, port, '/busy').then(() => ended.push('busy')),
          read(agent, port, '/log').then(() => ended.push('other')),
          read(agent, port, '/log').then(() => ended.push('other')),
        ]);
        assert.deepEqual(ended, ['other', 'other', 'busy']);
      });
      assert.equal(server.stdout.split('\n').slice(1).join('\n'), 'logged\nlogged\n');
    }));

  test('ends on a signal once every thread is done', () =>
    serve(program, {}, async (server) => {
      const [port] = ports(server);
      const exited = once(server.child, 'exit');
      const slow = read(false, port, '/slow');
      await new Promise((resolve) => setTimeout(resolve, 200));
      server.child.kill('SIGTERM');
      assert.equal(JSON.parse(await slow).requests, 1);
      assert.deepEqual(await exited, [0, null]);
    }));

  test('ends whole when one thread calls `process.exit` or throws', async () => {
    for (const [url, code, message] of [
      ['/exit', 3, /^$/],
      ['/throw', 1, /Error: not caught/],
    ]) {
      await serve(program, {}, async (server) => {
        const [port] = ports(server);
        const closed = once(server.child, 'close');
        // Whichever thread gets it.
        await connected((agent) => Promise.all([read(agent, port), read(agent, port)]));
        await assert.rejects(read(false, port, url));
        assert.deepEqual(await closed, [code, null]);
        assert.match(server.stderr, message);
      });
    }
  });
});

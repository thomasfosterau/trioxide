import childProcess, {
  ChildProcess,
  exec,
  execFile,
  execFileSync,
  execSync,
  spawn,
  spawnSync,
  type SpawnOptions,
} from 'node:child_process';
import { once } from 'node:events';
import { closeSync, openSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { text } from 'node:stream/consumers';
import { inspect, promisify } from 'node:util';

function attempt(name: string, run: () => unknown) {
  try {
    console.log(name, run());
  } catch (error: any) {
    console.log(name, error.name, error.code, error.message);
  }
}

/** What a program does, in order. */
async function watch(name: string, file: string, args: string[], options: SpawnOptions = {}) {
  const child = spawn(file, args, options);
  console.log(name, typeof child.pid, child.spawnfile, child.spawnargs, child.stdio.length);
  const events: unknown[] = [];
  for (const event of ['spawn', 'exit', 'close', 'error']) {
    child.on(event, (...given) => events.push([event, ...given.map((it) => (it instanceof Error ? inspectError(it) : it))]));
  }
  let output = '';
  child.stdout?.setEncoding('utf8').on('data', (chunk) => (output += chunk));
  let errors = '';
  child.stderr?.on('data', (chunk) => (errors += chunk));
  await once(child, 'close').catch(() => {});
  await new Promise((resolve) => setTimeout(resolve, 5));
  console.log(events, { output, errors }, child.exitCode, child.signalCode, child.killed);
}

function inspectError(error: any) {
  const { stack, ...rest } = error;
  return { message: error.message, ...rest };
}

const strip = ({ pid, ...rest }: any) => ({ pid: typeof pid, ...rest });

export async function main() {
  console.log(Object.keys(childProcess));
  await watch('echo', 'echo', ['one', 'two']);
  await watch('failing', 'sh', ['-c', 'echo bad >&2; exit 3']);
  await watch('signal', 'sh', ['-c', 'kill -TERM $$']);
  await watch('missing', 'no-such-program', ['a']);
  await watch('shell', 'echo $NAME; echo "$0"', [], { shell: true, env: { NAME: 'a value', PATH: process.env.PATH } });
  await watch('directory', 'pwd', [], { cwd: '/' });
  await watch('no directory', 'pwd', [], { cwd: '/no/such/place' });
  await watch('name', 'sh', ['-c', 'echo "$0"; echo $#'], { argv0: 'other' });
  await watch('ignored', 'sh', ['-c', 'cat; echo end'], { stdio: 'ignore' });
  await watch('timeout', 'sleep', ['10'], { timeout: 30 });
  await watch('late', 'sleep', ['10'], { timeout: 30, killSignal: 'SIGKILL' });
  await watch('session', 'sh', ['-c', 'echo done'], { detached: true });

  // Data in both directions.
  const cat = spawn('cat');
  cat.stdin.write('one\n');
  cat.stdin.write(Buffer.from('zwei ü\n'));
  cat.stdin.end('three');
  console.log(await text(cat.stdout), await once(cat, 'close'));
  const large = spawn('cat');
  large.stdin.end('x'.repeat(1_000_000));
  console.log((await text(large.stdout)).length);

  // More descriptors than the usual ones, and files.
  const more = spawn('sh', ['-c', 'echo to four >&4; cat <&3 >&5'], { stdio: ['ignore', 'pipe', 'pipe', 'pipe', 'pipe', 'pipe'] });
  (more.stdio[3] as any).end('from three');
  console.log(await Promise.all([text(more.stdio[4] as any), text(more.stdio[5] as any)]));
  const path = join(tmpdir(), `trioxide-child-${process.pid}`);
  const file = openSync(path, 'w');
  const writing = spawn('sh', ['-c', 'echo out; echo err >&2; echo five >&5'], { stdio: ['ignore', file, file, null, undefined, file] });
  console.log(writing.stdout, writing.stdio, await once(writing, 'close'));
  closeSync(file);
  console.log(JSON.stringify(readFileSync(path, 'utf8')));
  rmSync(path);
  const first = spawn('echo', ['through another']);
  const second = spawn('tr', ['a-z', 'A-Z'], { stdio: [first.stdout, 'pipe', 'inherit'] });
  console.log(await text(second.stdout));

  // Killing.
  const sleeping = spawn('sleep', ['10']);
  console.log(sleeping.kill(0), sleeping.killed, sleeping.kill('SIGINT'), sleeping.killed);
  console.log(await once(sleeping, 'exit'), sleeping.kill(), sleeping.signalCode);
  attempt('unknown signal', () => spawn('true').kill('SIGNONE' as any));
  const controller = new AbortController();
  const aborted = spawn('sleep', ['10'], { signal: controller.signal });
  const failed = once(aborted, 'error');
  controller.abort(new Error('why'));
  const [reason] = await failed;
  console.log(reason.name, reason.code, reason.cause.message, await once(aborted, 'close'));
  const disposed = spawn('sleep', ['10']);
  disposed.unref();
  disposed.ref();
  disposed[Symbol.dispose]();
  console.log(await once(disposed, 'close'));

  // With a callback or a promise.
  for (const [command, options] of [
    ['echo out; echo err >&2', {}],
    ['echo out; exit 7', {}],
    ['echo 1234567890', { maxBuffer: 4 }],
    ['sleep 10', { timeout: 20 }],
    ['printf abc', { encoding: 'buffer' }],
    ['printf abc', { encoding: 'hex' }],
  ] as const) {
    await new Promise<void>((resolve) => {
      const child = exec(command, options as any, (error: any, stdout, stderr) => {
        console.log(command, error && { ...error, message: error.message }, stdout, stderr);
        resolve();
      });
      if (!(child instanceof ChildProcess)) throw new Error('not one');
    });
  }
  console.log(await promisify(execFile)('echo', ['promised']));
  const failing = promisify(exec)('echo partial; exit 2');
  console.log(failing.child.spawnfile);
  await failing.catch((error) => console.log(error.message, error.code, error.stdout));
  execFile('no-such-program', (error: any) => console.log(error.code, error.path, error.cmd));

  // At once.
  console.log(strip(spawnSync('echo', ['sync'])));
  console.log(strip(spawnSync('cat', { input: 'given', encoding: 'utf8' })));
  console.log(strip(spawnSync('sh', ['-c', 'echo $1 >&2; kill -9 $$', 'sh', 'arg'], { encoding: 'utf8' })));
  for (const options of [{ timeout: 30 }, { timeout: 30, killSignal: 'SIGKILL' }] as const) {
    const { error, ...rest }: any = spawnSync('sleep', ['10'], options);
    console.log(inspectError(error), strip(rest));
  }
  const limited: any = spawnSync('sh', ['-c', 'echo 1234567890; sleep 10'], { maxBuffer: 4, encoding: 'utf8' });
  console.log(limited.error.code, limited.stdout, limited.signal);
  const missing: any = spawnSync('no-such-program', ['a']);
  console.log(Object.keys(missing), inspectError(missing.error), missing.pid, missing.status, missing.output);
  console.log(spawnSync('cat', { input: 'y'.repeat(300_000) }).stdout.length);
  console.log(execSync('echo command; echo $((1 + 2))').toString(), execSync('printf text', { encoding: 'utf8' }));
  console.log(execFileSync('sh', ['-c', 'echo "$@"', 'sh', 'a b', 'c'], { encoding: 'utf8' }));
  attempt('failing command', () => execSync('echo shown; exit 4', { stdio: 'pipe' }));
  attempt('failing file', () => execFileSync('false'));
  attempt('missing file', () => execFileSync('no-such-program', ['b']));

  // Arguments that are refused.
  attempt('no file', () => spawn(''));
  attempt('file', () => spawn(5 as any));
  attempt('null byte', () => spawn('a\0b'));
  attempt('args', () => spawn('a', 'b' as any));
  attempt('options', () => spawn('a', [], 'b' as any));
  attempt('cwd', () => spawn('a', { cwd: 5 as any }));
  attempt('shell', () => spawn('a', { shell: 5 as any }));
  attempt('uid', () => spawn('a', { uid: 1.5 }));
  attempt('detached', () => spawn('a', { detached: 'yes' as any }));
  attempt('timeout', () => spawn('a', { timeout: -1 }));
  attempt('killSignal', () => spawn('a', { killSignal: 'SIGNONE' as any }));
  attempt('maxBuffer', () => execSync('a', { maxBuffer: -1 }));
  attempt('stdio', () => spawn('a', { stdio: 'other' as any }));
  attempt('stdio item', () => spawn('a', { stdio: ['pipe', {} as any] }));
  attempt('text in stdio', () => spawn('a', { stdio: [Buffer.from('a') as any] }));
  attempt('two channels', () => spawn('a', { stdio: ['ipc', 'ipc'] }));
  attempt('channel', () => spawnSync('a', { stdio: ['ipc'] }));
  attempt('descriptor', () => spawn('true', { stdio: [99] }));
  attempt('callback', () => execFile('a', [], {}, 'b' as any));
  attempt('command', () => exec(5 as any));
}

// A program that runs its own modules as other processes, and talks to them.
import { type ChildProcess, execFileSync, fork, spawn } from 'node:child_process';
import { once } from 'node:events';
import { join } from 'node:path';
import { text } from 'node:stream/consumers';
import { fileURLToPath } from 'node:url';

const file = join(import.meta.dirname, 'child.js');

if (process.argv[2] === 'itself') {
  process.send!(`itself: ${process.argv.slice(3)}`);
  process.disconnect();
} else await main();

/** Runs a task and prints what comes of it. */
async function run(task: string, use?: (child: ChildProcess) => void) {
  const child = fork(file, [task, 'more'], { silent: true });
  console.log(task, child.connected, typeof child.channel?.ref);
  const messages: unknown[] = [];
  child.on('message', (message) => messages.push(message));
  child.on('disconnect', () => console.log('disconnected', child.connected, child.channel));
  use?.(child);
  const output = text(child.stdout!);
  const errors = text(child.stderr!);
  const [code, signal] = await once(child, 'close');
  console.log(await output, code, signal);
  if (messages.length < 10) console.log(messages);
  else console.log(messages.length, messages.every((it: any, index) => it === 'done' || it.index === index));
  if (code !== 0) console.log((await errors).includes('child failed'));
}

async function main() {
  await run('echo', (child) => {
    console.log(child.send('first'), child.send({ a: [1, 2] }), child.send(5), child.send(null as any));
    child.send('last', (error) => console.log('sent', error));
  });
  await run('end');
  await run('fail');
  await run('many');
  await run('wait', (child) => setTimeout(() => child.send('now'), 50));

  const self = fork(fileURLToPath(import.meta.url), ['itself', 'a', 'b']);
  console.log(await once(self, 'message'), await once(self, 'close'));

  // As fork does it, but without a channel.
  console.log(execFileSync(process.execPath, [file, 'plain'], { encoding: 'utf8' }));
  const plain = spawn(process.execPath, [file, 'plain', '-x']);
  console.log(await text(plain.stdout));

  const child = fork(file, ['wait'], { stdio: ['ignore', 'ignore', 'ignore', 'ipc'] });
  for (const wrong of [undefined, () => {}, 5n]) {
    try {
      child.send(wrong as any);
    } catch (error: any) {
      console.log(error.code, error.message);
    }
  }
  child.disconnect();
  child.send('late', (error: any) => console.log(error.code, error.message));
  child.on('error', (error: any) => console.log('error', error.code, error.message));
  child.disconnect();
  console.log(await once(child, 'exit'));
  try {
    fork(file, { stdio: ['pipe'] });
  } catch (error: any) {
    console.log(error.code, error.message);
  }

  const missing = fork(join(import.meta.dirname, 'missing.js'), { silent: true });
  const errors = text(missing.stderr!);
  console.log(await once(missing, 'close'), (await errors).includes('Cannot find module'));
}

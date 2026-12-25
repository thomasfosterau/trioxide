// `watch` and `watchFile` of node:fs. What the system reports for one change may be several events,
// and how many can differ from run to run, so this prints each once.

import { once } from 'node:events';
import fs from 'node:fs';
import { watch } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';

const root = fs.mkdtempSync('/tmp/trioxide-fs-watch-');
const at = (path: string) => join(root, path);
const write = (path: string, text = 'text') => fs.writeFileSync(at(path), text);

function attempt(name: string, run: () => unknown) {
  try {
    console.log(name, run());
  } catch (error: any) {
    const { code, errno, filename, message, path, syscall } = error;
    const clean = (value: unknown) => (typeof value === 'string' ? value.replaceAll(root, '<root>') : value);
    console.log(name, error.name, clean(message), code, errno, syscall, clean(path), clean(filename));
  }
}

/** The events of a watcher while something happens. */
async function during(watcher: fs.FSWatcher, act: () => unknown) {
  const events = new Set<string>();
  const add = (type: string, name: unknown) => events.add(`${type} ${String(name)}`);
  watcher.on('change', add);
  await act();
  await wait(60);
  watcher.off('change', add);
  return [...events].sort();
}

async function watchFiles() {
  write('file.txt');
  const file = fs.watch(at('file.txt'));
  console.log(await during(file, () => write('file.txt', 'more')));
  console.log(await during(file, () => fs.chmodSync(at('file.txt'), 0o600)));
  console.log(await during(file, () => fs.renameSync(at('file.txt'), at('renamed.txt'))));
  console.log(await during(file, () => fs.rmSync(at('renamed.txt'))));
  const closed = once(file, 'close');
  file.close();
  file.close();
  await closed;
  console.log(file.ref() === file, file.unref() === file);
}

async function watchDirectories() {
  const seen: string[] = [];
  const directory = fs.watch(root, (type, name) => seen.push(`${type} ${name}`));
  console.log(await during(directory, () => write('ä.txt')));
  console.log(await during(directory, () => fs.mkdirSync(at('inner'))));
  console.log(await during(directory, () => write('inner/deep.txt')));
  console.log(await during(directory, () => fs.renameSync(at('ä.txt'), at('b.txt'))));
  console.log(await during(directory, () => fs.unlinkSync(at('b.txt'))));
  console.log(seen.length > 0);
  // Several of the same, of which one closes.
  const [other, encoded] = [fs.watch(root), fs.watch(root, 'hex')];
  directory.close();
  console.log(await during(other, () => write('c.txt')), await during(encoded, () => write('c.txt')));
  other.close();
  encoded.close();
  const bytes = fs.watch(root, { encoding: 'buffer' }, (_, name) => {
    console.log(name);
    bytes.close();
  });
  write('d.txt');
  await once(bytes, 'close');

  const controller = new AbortController();
  const aborted = fs.watch(root, { signal: controller.signal });
  controller.abort();
  await once(aborted, 'close');
  await once(fs.watch(root, { signal: controller.signal }), 'close');
}

async function watchAll() {
  fs.mkdirSync(at('tree/one/two'), { recursive: true });
  write('tree/one/a.txt');
  const tree = fs.watch(at('tree'), { recursive: true });
  console.log(await during(tree, () => write('tree/one/a.txt', 'changed')));
  console.log(await during(tree, () => write('tree/one/two/b.txt')));
  console.log(await during(tree, () => fs.mkdirSync(at('tree/three'))));
  console.log(await during(tree, () => write('tree/three/c.txt')));
  console.log(await during(tree, () => fs.rmSync(at('tree/one/a.txt'))));
  tree.on('close', () => console.log('closed'));
  tree.close();
  attempt('recursive', () => fs.watch(at('missing'), { recursive: true }));
  attempt('recursive', () => fs.watch(root, { recursive: 5 } as any));
}

async function iterate() {
  const controller = new AbortController();
  const { signal } = controller;
  const found = new Set<string>();
  const making = setInterval(() => write('iterated.txt', `${Date.now()}`), 10);
  try {
    for await (const { eventType, filename } of watch(root, { signal })) {
      found.add(`${eventType} ${filename}`);
      if (found.size === 2) controller.abort('enough');
    }
  } catch (error: any) {
    console.log(error.name, error.code, error.cause);
  }
  clearInterval(making);
  console.log([...found].sort());
  for (const options of [{ signal }, { persistent: 5 }, { overflow: 'a' }, { maxQueue: 'a' }, { encoding: 'a' }, 5]) {
    await watch(root, options as any)[Symbol.asyncIterator]().next().catch((error) => console.log(error.code, error.message));
  }
  await watch(at('missing'))[Symbol.asyncIterator]().next().catch((error) => console.log(error.code, error.syscall));
  const writing = setTimeout(() => write('left.txt'), 10);
  for await (const event of watch(root)) {
    console.log(event);
    break;
  }
  clearTimeout(writing);
}

async function poll() {
  const options = { interval: 10 };
  const next = (path: string, more = {}) =>
    new Promise<[any, any]>((resolve) => {
      const listener = (now: fs.Stats, before: fs.Stats) => {
        fs.unwatchFile(path, listener);
        resolve([now, before]);
      };
      fs.watchFile(path, { ...options, ...more }, listener);
    });
  // One that doesn't exist yet.
  const [none, before] = await next(at('polled.txt'));
  console.log(none.size, none.mtimeMs, none.ino, before.size, none instanceof fs.Stats, none.isFile());
  console.log((await next(at('polled.txt'), { bigint: true }))[0]);

  write('polled.txt', 'a');
  const sizes: string[] = [];
  const watcher = fs.watchFile(at('polled.txt'), options, (now, old) => sizes.push(`${old.size} ${now.size}`));
  const other = () => {};
  console.log(fs.watchFile(at('polled.txt'), options, other) === watcher, watcher.listenerCount('change'));
  await wait(50);
  write('polled.txt', 'abc');
  await wait(50);
  fs.rmSync(at('polled.txt'));
  await wait(50);
  write('polled.txt', 'ab');
  await wait(50);
  console.log(sizes.filter((own) => !own.startsWith('1 0') && !own.startsWith('3 0')).at(-1), sizes.length >= 3);
  fs.unwatchFile(at('polled.txt'), other);
  console.log(watcher.listenerCount('change'), watcher.unref() === watcher, watcher.ref() === watcher);
  watcher.on('stop', () => console.log('stopped'));
  fs.unwatchFile(at('polled.txt'));
  fs.unwatchFile(at('polled.txt'));
  await wait(5);
  attempt('listener', () => fs.watchFile(at('a'), options, undefined as any));
  attempt('listener', () => (fs as any).watchFile(at('a')));
  attempt('interval', () => fs.watchFile(at('a'), { interval: -1 }, other));
  attempt('path', () => fs.watchFile(5 as any, other));
}

export async function main() {
  await watchFiles();
  await watchDirectories();
  await watchAll();
  await iterate();
  await poll();
  attempt('missing', () => fs.watch(at('missing')));
  attempt('path', () => fs.watch(5 as any));
  attempt('encoding', () => fs.watch(root, { encoding: 'a' } as any));

  // Those that aren't referenced don't keep the program running.
  fs.watch(root, { persistent: false });
  fs.watch(root).unref();
  fs.watchFile(at('a'), { persistent: false }, () => {});
  fs.rmSync(root, { recursive: true });
}

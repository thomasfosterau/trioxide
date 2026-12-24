// node:fs with callbacks, and node:fs/promises.

import * as fs from 'node:fs';
import promises, { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { promisify } from 'node:util';

let root = '';
const at = (path: string) => join(root, path);
const clean = <T>(value: T) =>
  typeof value === 'string' ? value.replaceAll(root, '<root>') : value;

function describe(error: unknown) {
  const { message, ...rest } = error as Error & Record<string, unknown>;
  const own = Object.entries(rest).filter(([key]) => key !== 'info');
  console.log((error as Error).name, clean(message), ...own.map(([key, value]) => `${key}=${clean(value)}`));
}

type Callback = (error: unknown, ...values: unknown[]) => void;

/** Prints what a function calls back with. */
function call(name: string, act: (callback: Callback) => void) {
  return new Promise<void>((resolve) => {
    act((...values) => {
      console.log(name, values.length);
      if (values[0]) describe(values[0]);
      else console.log(...values.map(clean));
      resolve();
    });
  });
}

async function attempt(name: string, promise: Promise<unknown>) {
  try {
    console.log(name, clean(await promise));
  } catch (error) {
    console.log(name);
    describe(error);
  }
}

async function callbacks() {
  await call('writeFile', (done) => fs.writeFile(at('a'), 'text', done));
  await call('appendFile', (done) => fs.appendFile(at('a'), ' and more', { encoding: 'utf8' }, done));
  await call('readFile', (done) => fs.readFile(at('a'), done));
  await call('readFile', (done) => fs.readFile(at('a'), 'utf8', done));
  await call('readFile', (done) => fs.readFile(at('b'), 'utf8', done));
  await call('readFile', (done) => fs.readFile(root, done));
  await call('mkdir', (done) => fs.mkdir(at('d'), done));
  await call('mkdir', (done) => fs.mkdir(at('d/e/f'), { recursive: true }, done));
  await call('mkdir', (done) => fs.mkdir(at('d'), done));
  await call('readdir', (done) => fs.readdir(root, done));
  await call('readdir', (done) => fs.readdir(root, { recursive: true }, done));
  await call('stat', (done) => fs.stat(at('a'), (error, stats) => done(error, stats.size)));
  await call('lstat', (done) => fs.lstat(at('zz'), done));
  await call('access', (done) => fs.access(at('a'), done));
  await call('access', (done) => fs.access(at('zz'), fs.constants.W_OK, done));
  await call('realpath', (done) => fs.realpath(at('d/../a'), done));
  await call('realpath', (done) => fs.realpath.native(at('zz'), done));
  await call('realpath', (done) => fs.realpath(at('zz/b'), done));
  await call('truncate', (done) => fs.truncate(at('a'), 4, done));
  await call('truncate', (done) => fs.truncate(at('zz'), 4, done));
  await call('symlink', (done) => fs.symlink('a', at('l'), done));
  await call('readlink', (done) => fs.readlink(at('l'), done));
  await call('rename', (done) => fs.rename(at('l'), at('m'), done));
  await call('copyFile', (done) => fs.copyFile(at('a'), at('c'), done));
  await call('copyFile', (done) => fs.copyFile(at('a'), at('c'), 1, done));
  await call('cp', (done) => fs.cp(at('a'), at('e/f'), done));
  await call('unlink', (done) => fs.unlink(at('m'), done));
  await call('rmdir', (done) => fs.rmdir(at('d'), done));
  await call('rm', (done) => fs.rm(at('d'), done));
  await call('rm', (done) => fs.rm(at('d'), { recursive: true }, done));
  await call('rm', (done) => fs.rm(at('d'), { force: true }, done));
  console.log(await new Promise((resolve) => fs.exists(at('a'), resolve)));
  for (const act of [
    () => fs.stat('x', undefined as never),
    () => fs.open('x', 'q', () => {}),
    () => fs.mkdir(5 as never, () => {}),
  ]) {
    try {
      act();
    } catch (error) {
      describe(error);
    }
  }
}

async function descriptors() {
  const fd = await promisify(fs.open)(at('fd'), 'w+');
  await call('write', (done) => fs.write(fd, 'some text', done));
  await call('write', (done) => fs.write(fd, Buffer.from('XY'), 0, 2, 1, done));
  await call('read', (done) => fs.read(fd, Buffer.alloc(6), 0, 6, 0, done));
  await call('read', (done) => fs.read(fd, { buffer: Buffer.alloc(3), position: 3 }, done));
  await call('writev', (done) => fs.writev(fd, [Buffer.from('1'), Buffer.from('23')], done));
  await call('readv', (done) => fs.readv(fd, [Buffer.alloc(3), Buffer.alloc(9)], 7, done));
  await call('fstat', (done) => fs.fstat(fd, (error, stats) => done(error, stats.size)));
  await call('ftruncate', (done) => fs.ftruncate(fd, 2, done));
  await call('fsync', (done) => fs.fsync(fd, done));
  console.log(await promisify(fs.read)(fd, Buffer.alloc(2), 0, 2, 1));
  console.log(await promisify(fs.write)(fd, 'z', 0));
  await call('close', (done) => fs.close(fd, done));
  await call('read', (done) => fs.read(fd, Buffer.alloc(1), 0, 1, 0, done));
  console.log(await promisify(fs.readFile)(at('fd'), 'utf8'), await promisify(fs.exists)(at('fd')));
}

async function withPromises() {
  console.log(fs.promises === promises, await readFile(at('a'), 'utf8'), await promises.readFile(at('a')));
  await promises.writeFile(at('p'), ['a', 'b', Buffer.from('c')]);
  await promises.appendFile(
    at('p'),
    (async function* () {
      yield 'd';
      yield 'e';
    })(),
  );
  console.log(await promises.readFile(at('p'), { encoding: 'utf8' }));
  await attempt('readFile', promises.readFile(at('nope')));
  await attempt('rm', promises.rm(at('nope')));
  await attempt('mkdir', promises.mkdir(at('a')));
  await attempt('lchmod', promises.lchmod(at('a'), 1));
  await attempt('stat', promises.stat(5 as never));
  await attempt('realpath', promises.realpath(at('nope/a')));
  await attempt('mkdir', promises.mkdir(at('t/u/v'), { recursive: true }));
  await attempt('mkdir', promises.mkdir(at('t/w')));
  await promises.writeFile(at('t/u/1'), '');
  await promises.writeFile(at('t/w/2'), '');
  await promises.symlink('w', at('t/link'));
  console.log(await promises.readdir(at('t'), { recursive: true }));
  for (const entry of await promises.readdir(at('t'), { recursive: true, withFileTypes: true })) {
    console.log(clean(entry.parentPath), entry.name, entry.isDirectory());
  }
  const { signal } = new AbortController();
  console.log(await promises.readFile(at('a'), { encoding: 'utf8', signal }));
  const aborted = AbortSignal.abort();
  await attempt('readFile', promises.readFile(at('a'), { signal: aborted }));
  await attempt('writeFile', promises.writeFile(at('a'), 'z', { signal: aborted }));
  await call('readFile', (done) => fs.readFile(at('a'), { signal: aborted }, done));
  const numbers = Array.from({ length: 50 }, async (_, i) => {
    await promises.writeFile(at(`n${i}`), String(i));
    return Number(await promises.readFile(at(`n${i}`), 'utf8'));
  });
  console.log((await Promise.all(numbers)).reduce((sum, n) => sum + n));
}

async function directories() {
  const names: string[] = [];
  for await (const entry of await promises.opendir(at('t'))) names.push(entry.name);
  console.log(names.sort());
  const directory = await promises.opendir(at('t'), { recursive: true });
  const paths: string[] = [];
  for (let entry = await directory.read(); entry; entry = await directory.read()) {
    paths.push(join(entry.parentPath, entry.name));
  }
  console.log(clean(directory.path), paths.map(clean).sort());
  await directory.close();
  await attempt('read', directory.read());
  await attempt('close', directory.close());
  await attempt('opendir', promises.opendir(at('nope')));
}

async function copies() {
  const filter = async (path: string) => !path.endsWith('1');
  await promises.cp(at('t'), at('t2'), { recursive: true, filter });
  console.log(fs.readdirSync(at('t2'), { recursive: true }));
  await attempt('same', promises.cp(at('a'), at('a')));
  await attempt('inside', promises.cp(at('t'), at('t/u/z'), { recursive: true }));
  await attempt('over a file', promises.cp(at('t'), at('a'), { recursive: true }));
  await attempt('over a directory', promises.cp(at('a'), at('t')));
  await attempt('not recursive', promises.cp(at('t'), at('q')));
  await attempt('existing', promises.cp(at('a'), at('p'), { force: false, errorOnExist: true }));
  await attempt('missing', promises.cp(at('nope'), at('q')));
  await promises.utimes(at('t/u/1'), 1, 2);
  await promises.cp(at('t'), at('t3'), { recursive: true, preserveTimestamps: true });
  console.log(fs.statSync(at('t3/u/1')).mtimeMs, clean(fs.readlinkSync(at('t3/link'))));
}

export async function main() {
  root = await promises.realpath(await promises.mkdtemp('/tmp/trioxide-fs-async-'));
  try {
    for (const part of [callbacks, descriptors, withPromises, directories, copies]) {
      console.log(`# ${part.name}`);
      await part();
    }
  } finally {
    await promises.rm(root, { recursive: true });
  }
}

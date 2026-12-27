// The corners of node:fs: arguments that are wrong, forms that are used less, and the class of
// open files.
import * as fs from 'node:fs';
import * as fsp from 'node:fs/promises';
import * as os from 'node:os';
import * as path from 'node:path';
import { promisify } from 'node:util';

const root = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'edges-'));
const at = (...names: string[]) => path.join(root, ...names);
const clean = (text: unknown) => String(text).replaceAll(root, '<root>').replace(/edges-\w{6}/g, 'edges-');

function failure(error: any): string {
  const { name, code, message, syscall, errno, path: own, dest } = error;
  return clean([name, code, message, syscall, errno, own, dest].map((it) => it ?? '-').join(' | '));
}

function attempt(name: string, act: () => unknown): void {
  try {
    const result = act();
    console.log(name, clean(typeof result === 'object' ? JSON.stringify(result) : result));
  } catch (error) {
    console.log(name, 'threw', failure(error));
  }
}

async function wait(name: string, act: () => unknown): Promise<void> {
  try {
    const result = await act();
    console.log(name, clean(typeof result === 'object' ? JSON.stringify(result) : result));
  } catch (error) {
    console.log(name, 'rejected', failure(error));
  }
}

const back = (act: (callback: (...results: any[]) => void) => void) =>
  new Promise<string>((resolve) => {
    act((...results) =>
      resolve(
        clean(
          results
            .map((it) => (it instanceof Error ? failure(it) : ArrayBuffer.isView(it) ? `view ${it.byteLength}` : JSON.stringify(it)))
            .join(' ; '),
        ),
      ),
    );
  });

function shape(own: any): string {
  return Object.entries(Object.getOwnPropertyDescriptors(own) as Record<string, PropertyDescriptor>)
    .map(([name, { value, get, writable, configurable, enumerable }]) => {
      const kind = get ? 'get' : typeof value === 'function' ? `${value.name}/${value.length}` : typeof value;
      return `${name}:${kind}${writable === false ? '-w' : ''}${configurable ? '' : '-c'}${enumerable ? '' : '-e'}`;
    })
    .join(' ');
}

function shapes(): void {
  const { ReadStream, WriteStream, FileReadStream, FileWriteStream, Stats, promises, ...rest } = fs.default as any;
  console.log(shape(rest));
  console.log(shape(fsp.default).replace('_watch', 'watch'));
  console.log(shape(fs.Dirent.prototype));
  console.log(Object.keys(fs.constants).length > 40, Object.isFrozen(fs.constants), Object.getPrototypeOf(fs.constants));
  console.log(fs.promises === fsp.default, fs.promises.constants === fs.constants);
}

function wrong(): void {
  const any = fs as any;
  for (const value of [undefined, null, 1.5, {}, [], '\0', new Uint8Array([0]), new URL('http://a/b'), true]) {
    attempt('path', () => any.readFileSync(value));
    attempt('stat', () => any.statSync(value));
  }
  attempt('exists', () => [any.existsSync(), any.existsSync(1), any.existsSync('\0'), any.existsSync(root)]);
  attempt('fd', () => any.fstatSync(-1));
  attempt('fd', () => any.closeSync('1'));
  attempt('fd', () => any.closeSync(2 ** 31));
  attempt('fd', () => any.fsyncSync(12345));
  attempt('mode', () => any.chmodSync(root, '9'));
  attempt('mode', () => any.chmodSync(root));
  attempt('mode', () => any.mkdirSync(at('m'), { mode: 'x' }));
  attempt('mode', () => any.mkdirSync(at('m'), 1.5));
  attempt('recursive', () => any.mkdirSync(at('m'), { recursive: 1 }));
  attempt('flags', () => any.openSync(at('m'), 'rx'));
  attempt('flags', () => any.openSync(at('m'), {}));
  attempt('encoding', () => any.readFileSync(at('m'), 'nope'));
  attempt('encoding', () => any.readFileSync(at('m'), 'buffer'));
  attempt('encoding', () => any.readdirSync(root, { encoding: 5 }));
  attempt('options', () => any.readFileSync(at('m'), 5));
  attempt('signal', () => any.readFileSync(at('m'), { signal: {} }));
  attempt('data', () => any.writeFileSync(at('m'), 5));
  attempt('data', () => any.writeFileSync(at('m'), { toString: () => 'a' }));
  attempt('flush', () => any.writeFileSync(at('m'), 'a', { flush: 1 }));
  attempt('access', () => any.accessSync(root, 8));
  attempt('access', () => any.accessSync(root, 'r'));
  attempt('copy', () => any.copyFileSync(root, at('m'), 9));
  attempt('copy', () => any.copyFileSync(root));
  attempt('link', () => any.linkSync(1, 2));
  attempt('symlink', () => any.symlinkSync('a', at('m'), 'x'));
  attempt('rename', () => any.renameSync('a'));
  attempt('time', () => any.utimesSync(root, 'x', 1));
  attempt('time', () => any.utimesSync(root, 1, {}));
  attempt('owner', () => any.chownSync(root, -2, 1));
  attempt('owner', () => any.chownSync(root, 1));
  attempt('rm', () => any.rmSync(root, { force: 1 }));
  attempt('rm', () => any.rmSync(root, { maxRetries: -1 }));
  attempt('rm', () => any.rmSync(root, 5));
  attempt('opendir', () => any.opendirSync(root, { bufferSize: 0 }));
  attempt('mkdtemp', () => any.mkdtempSync());
  attempt('Dir', () => new any.Dir());
  attempt('unix', () => [any._toUnixTimestamp(5), any._toUnixTimestamp('6.5'), any._toUnixTimestamp(new Date(7000))]);
  attempt('unix', () => any._toUnixTimestamp(Number.NaN));
  for (const name of ['readFile', 'stat', 'read', 'readv', 'exists', 'watchFile']) {
    attempt(name, () => any[name](0));
  }
}

function system(): void {
  const missing = at('missing', 'file');
  attempt('open', () => fs.openSync(missing, 'r'));
  attempt('readFile', () => fs.readFileSync(missing));
  attempt('readFile', () => fs.readFileSync(root));
  attempt('readdir', () => fs.readdirSync(missing));
  attempt('rename', () => fs.renameSync(missing, at('b')));
  attempt('copy', () => fs.copyFileSync(missing, at('b')));
  attempt('symlink', () => fs.symlinkSync('x', missing));
  attempt('readlink', () => fs.readlinkSync(root));
  attempt('mkdir', () => fs.mkdirSync(missing));
  attempt('mkdir', () => fs.mkdirSync(root));
  attempt('mkdtemp', () => fs.mkdtempSync(missing));
  attempt('rm', () => fs.rmSync(missing));
  attempt('rm', () => fs.rmSync(missing, { force: true }));
  attempt('rm', () => fs.rmSync(root));
  attempt('rmdir', () => fs.rmdirSync(missing));
  attempt('realpath', () => fs.realpathSync(missing));
  attempt('realpath', () => fs.realpathSync.native(missing));
  attempt('truncate', () => fs.truncateSync(missing));
  attempt('utimes', () => fs.utimesSync(missing, 1, 1));
  attempt('lutimes', () => fs.lutimesSync(missing, 1, 1));
  attempt('stat', () => fs.statSync(missing, { throwIfNoEntry: false }));
  attempt('lstat', () => fs.lstatSync(missing, { throwIfNoEntry: false }));
  attempt('statfs', () => fs.statfsSync(missing));
}

function places(): void {
  const file = at('places');
  fs.writeFileSync(file, 'abcdefghij');
  const fd = fs.openSync(file, 'r+');
  const any = fs as any;
  const view = new Uint8Array(8);
  const text = () => Buffer.from(view).toString('latin1').replaceAll('\0', '.');
  attempt('read', () => [any.readSync(fd, view), text()]);
  attempt('read', () => [any.readSync(fd, view, 2, 3, 1), text()]);
  attempt('read', () => [any.readSync(fd, view, { offset: 1, position: 4 }), text()]);
  attempt('read', () => [any.readSync(fd, view, { length: 2, position: 0n }), text()]);
  attempt('read', () => [any.readSync(fd, view, 0, 8, -1), text()]);
  attempt('read', () => any.readSync(fd, view, 0, 0));
  attempt('read', () => any.readSync(fd, view, 9));
  attempt('read', () => any.readSync(fd, view, 0, 9));
  attempt('read', () => any.readSync(fd, view, 0, -1));
  attempt('read', () => any.readSync(fd, view, 0, 1, 'x'));
  attempt('read', () => any.readSync(fd, view, 0, 1, -5));
  attempt('read', () => any.readSync(fd, view, 0, 1, -5n));
  attempt('read', () => any.readSync(fd, new Uint8Array(0), 0, 1));
  attempt('read', () => any.readSync(fd, 'text'));
  attempt('write', () => any.writeSync(fd, 'XY', 2));
  attempt('write', () => any.writeSync(fd, '5a5a', 5, 'hex'));
  attempt('write', () => any.writeSync(fd, '5a5', 5, 'hex'));
  attempt('write', () => any.writeSync(fd, Buffer.from('12345'), 1, 2, 7));
  attempt('write', () => any.writeSync(fd, Buffer.from('12345'), { offset: 4, position: 0 }));
  attempt('write', () => any.writeSync(fd, view, 9));
  attempt('write', () => any.writeSync(fd, view, 0, 9));
  attempt('write', () => any.writeSync(fd, view, 0, -1));
  attempt('write', () => any.writeSync(fd, 5));
  attempt('writev', () => any.writevSync(fd, [Buffer.from('p'), new Uint16Array([0x7271])], 3));
  attempt('writev', () => [any.writevSync(fd, []), any.readvSync(fd, [])]);
  attempt('writev', () => any.writevSync(fd, ['a']));
  attempt('readv', () => {
    const views = [Buffer.alloc(3), Buffer.alloc(20)];
    return [fs.readvSync(fd, views, 0), views.map(String).join('|').replaceAll('\0', '.')];
  });
  fs.ftruncateSync(fd, 3);
  attempt('truncated', () => fs.readFileSync(file, 'latin1'));
  fs.ftruncateSync(fd, -5);
  fs.closeSync(fd);
  attempt('closed', () => fs.closeSync(fd));
  attempt('closed', () => fs.readSync(fd, view));
  attempt('size', () => fs.statSync(file).size);
}

async function callbacks(): Promise<void> {
  const file = at('callbacks');
  console.log(await back((done) => fs.writeFile(file, 'text', done)));
  console.log(await back((done) => fs.appendFile(file, ' more', done)));
  console.log(await back((done) => fs.readFile(file, 'utf8', done)));
  console.log(await back((done) => fs.stat(at('none'), done)));
  console.log(await back((done) => fs.exists(file, done)), await back((done) => fs.exists(5 as any, done)));
  console.log(await back((done) => fs.cp(file, at('copied'), done)));
  console.log(await back((done) => fs.cp(at('none'), at('copied'), done)));
  console.log(await back((done) => fs.mkdir(at('x', 'y', 'z'), { recursive: true }, done)));
  const fd = fs.openSync(file, 'r+');
  console.log(await back((done) => fs.read(fd, done)));
  console.log(await back((done) => fs.read(fd, { length: 4, position: 0 }, done)));
  console.log(await back((done) => fs.read(fd, Buffer.alloc(3), done)));
  console.log(await back((done) => fs.read(fd, Buffer.alloc(3), 0, 0, 0, done)));
  console.log(await back((done) => fs.write(fd, 'ab', done)));
  console.log(await back((done) => fs.write(fd, Buffer.from('abc'), 1, done)));
  console.log(await back((done) => fs.writev(fd, [], done)));
  console.log(await back((done) => fs.readv(fd, [Buffer.alloc(2)], 1, done)));
  console.log(await promisify(fs.read)(fd, Buffer.alloc(2), 0, 2, 0));
  console.log(await promisify(fs.write)(fd, 'q'), await promisify(fs.writev)(fd, [Buffer.from('r')]));
  console.log(await promisify(fs.exists)(file), await promisify(fs.readFile)(file, 'latin1'));
  console.log(await back((done) => fs.close(fd, done)));
  console.log(await back((done) => fs.close(fd, done)), await back((done) => fs.read(fd, Buffer.alloc(1), done)));
  const order: string[] = [];
  await new Promise<void>((resolve) => {
    fs.stat(root, () => {
      order.push('stat');
      process.nextTick(() => order.push('tick'));
      Promise.resolve().then(() => order.push('job'));
      setImmediate(resolve);
    });
    order.push('first');
  });
  console.log(order);
  const signal = AbortSignal.abort(new Error('why'));
  console.log(await back((done) => fs.readFile(file, { signal }, done)));
  const controller = new AbortController();
  const read = back((done) => fs.readFile(file, { signal: controller.signal }, done));
  controller.abort();
  console.log(await read);
}

async function handles(): Promise<void> {
  const file = at('handle');
  const handle: any = await fsp.open(file, 'w+');
  console.log(handle.constructor.name, typeof handle.fd, Object.hasOwn(handle, 'close'), handle.close.name, handle.listenerCount('close'));
  handle.on('close', () => console.log('closes'));
  await wait('write', () => handle.write('hello world'));
  await wait('write', () => handle.write(Buffer.alloc(0)));
  await wait('write', () => handle.write(Buffer.from('HELLO'), 0, 1, 0));
  await wait('write', () => handle.write(5));
  await wait('writev', async () => (await handle.writev([Buffer.from('!'), Buffer.from('?')], 11)).bytesWritten);
  await wait('writev', async () => (await handle.writev([])).bytesWritten);
  await wait('read', async () => {
    const { bytesRead, buffer } = await handle.read(Buffer.alloc(5), 0, 5, 0);
    return [bytesRead, String(buffer)];
  });
  await wait('read', async () => {
    const result = await handle.read({ position: 6, length: 3 });
    return [result.bytesRead, result.buffer.length, String(result.buffer.subarray(0, 3)), Object.getPrototypeOf(result)];
  });
  await wait('read', () => handle.read(5));
  await wait('readv', async () => (await handle.readv([Buffer.alloc(4)], 0)).buffers.map(String));
  await wait('stat', async () => (await handle.stat()).size);
  await wait('stat', async () => typeof (await handle.stat({ bigint: true })).size);
  await wait('truncate', () => handle.truncate(4));
  await wait('chmod', () => handle.chmod(0o600));
  await wait('chmod', () => handle.chmod('z'));
  await wait('utimes', () => handle.utimes(1, 2));
  await wait('sync', () => handle.sync());
  await wait('datasync', () => handle.datasync());
  await wait('readFile', () => fsp.readFile(handle, 'utf8'));
  await handle.write('abcd', 0);
  async function* parts() {
    yield 'one ';
    yield Buffer.from('two ');
    yield new Uint8Array([51]);
  }
  await wait('writeFile', () => handle.writeFile(parts()));
  await wait('writeFile', () => handle.writeFile([1]));
  await wait('appendFile', () => handle.appendFile(['x', 'y']));
  const closing = [handle.close(), handle.close()];
  console.log(closing[0] instanceof Promise, handle.fd);
  await wait('close', () => Promise.all(closing));
  await wait('closed', () => handle.close());
  await wait('closed', () => handle.stat());
  await wait('closed', () => handle.readFile());
  await wait('content', () => fsp.readFile(file, 'utf8'));
  const busy: any = await fsp.open(file);
  const reads = [busy.read(Buffer.alloc(1)), busy.close(), busy.close()];
  console.log(busy.fd !== -1, reads[1] === reads[2]);
  await Promise.all(reads);
  console.log(busy.fd);
  const own: any = await fsp.open(file);
  await own[Symbol.asyncDispose]();
  console.log(own.fd);
}

async function promised(): Promise<void> {
  const file = at('promised');
  await wait('writeFile', () => fsp.writeFile(file, ['a', 'b', 'c']));
  await wait('writeFile', () => fsp.writeFile(file, new Set(['d']), { flag: 'a', flush: true }));
  await wait('writeFile', () => fsp.writeFile(file, ['a', 5] as any));
  await wait('writeFile', () => fsp.writeFile(file, 5 as any));
  await wait('appendFile', () => fsp.appendFile(file, 'end'));
  await wait('readFile', () => fsp.readFile(file, 'utf8'));
  await wait('readFile', () => fsp.readFile(at('none')));
  await wait('readFile', () => (fsp.readFile as any)());
  await wait('aborted', () => fsp.readFile(file, { signal: AbortSignal.abort() }));
  await wait('open', () => fsp.open(at('none', 'x')));
  await wait('open', () => (fsp.open as any)(file, 'zz'));
  await wait('lchmod', () => fsp.lchmod(file, 1));
  await wait('realpath', () => fsp.realpath(file));
  await wait('access', () => fsp.access(at('none')));
  await wait('truncate', () => fsp.truncate(file, 2));
  await wait('statfs', async () => typeof (await fsp.statfs(root)).bsize);
  await wait('rm', () => fsp.rm(at('x')));
  await wait('rm', () => fsp.rm(at('x'), { recursive: true }));
  await wait('mkdir', () => fsp.mkdir(at('deep', 'er'), { recursive: true }));
  await wait('readdir', async () => (await fsp.readdir(root)).sort());
  await wait('glob', async () => {
    const found = [];
    for await (const own of fsp.glob('*d', { cwd: root })) found.push(own);
    return found.sort();
  });
  await wait('glob', () => (fsp.glob as any)(5).next());
}

async function copies(): Promise<void> {
  const [from, to] = [at('from'), at('to')];
  fs.mkdirSync(path.join(from, 'in', 'ner'), { recursive: true });
  fs.writeFileSync(path.join(from, 'a'), 'a');
  fs.writeFileSync(path.join(from, 'in', 'b'), 'b');
  fs.symlinkSync('a', path.join(from, 'link'));
  const tree = (own: string) => fs.readdirSync(own, { recursive: true }).map(String).sort().join(' ');
  attempt('cp', () => fs.cpSync(from, to));
  attempt('cp', () => fs.cpSync(from, to, { recursive: true }));
  console.log(tree(to), clean(fs.readlinkSync(path.join(to, 'link'))));
  attempt('cp', () => fs.cpSync(from, path.join(from, 'sub'), { recursive: true }));
  attempt('cp', () => fs.cpSync(from, to, { recursive: true, filter: (async () => true) as any }));
  attempt('cp', () => fs.cpSync(from, from, { recursive: true }));
  attempt('cp', () => fs.cpSync(path.join(from, 'a'), to));
  attempt('cp', () => fs.cpSync(from, path.join(to, 'a'), { recursive: true }));
  attempt('cp', () => fs.cpSync(path.join(from, 'a'), path.join(to, 'a'), { force: false, errorOnExist: true }));
  attempt('cp', () => fs.cpSync(from, to, { dereference: true, verbatimSymlinks: true }));
  attempt('cp', () => fs.cpSync(from, to, { filter: 5 } as any));
  attempt('cp', () => fs.cpSync(from, to, { mode: 8 }));
  attempt('cp', () => fs.cpSync(from, to, 'x' as any));
  await wait('cp', () => fsp.cp(from, to));
  const seen: string[] = [];
  await wait('cp', () =>
    fsp.cp(from, at('filtered'), {
      recursive: true,
      verbatimSymlinks: true,
      async filter(source) {
        seen.push(clean(source));
        return !source.endsWith('b');
      },
    }),
  );
  console.log(seen.sort().join(' '), '/', tree(at('filtered')), fs.readlinkSync(at('filtered', 'link')));
  await wait('cp', () =>
    fsp.cp(from, at('thrown'), {
      recursive: true,
      filter() {
        throw new RangeError('no');
      },
    }),
  );
  await wait('cp', () => fsp.cp(from, path.join(from, 'sub'), { recursive: true }));
}

async function directories(): Promise<void> {
  const dir = fs.opendirSync(at('from'));
  console.log(clean(dir.path), dir[Symbol.asyncIterator] === (dir as any).entries);
  const pending = dir.read();
  attempt('readSync', () => dir.readSync());
  console.log((await pending)?.name.length! > 0);
  const names: string[] = [];
  for await (const entry of dir) names.push(entry.name);
  console.log(names.length, clean((dir as any).path));
  attempt('read', () => dir.readSync());
  await wait('close', () => dir.close());
  attempt('close', () => dir.closeSync());
  const deep = await fsp.opendir(at('from'), { recursive: true, bufferSize: 1 });
  const all: string[] = [];
  for await (const entry of deep) all.push(`${clean(entry.parentPath)}/${entry.name} ${entry.isDirectory()}`);
  console.log(all.sort());
  console.log(new (fs.Dirent as any)('n', 1, 'p').isFile());
}

export async function main(): Promise<void> {
  shapes();
  wrong();
  system();
  places();
  await callbacks();
  await handles();
  await promised();
  await copies();
  await directories();
  fs.rmSync(root, { recursive: true });
  console.log(fs.existsSync(root));
}

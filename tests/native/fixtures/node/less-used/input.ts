import assert from 'node:assert';
import crypto from 'node:crypto';
import { EventEmitter, once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import { SourceMap, findPackageJSON } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import stream, { Readable, Writable } from 'node:stream';
import util from 'node:util';

async function tryIt(label: string, run: () => unknown): Promise<void> {
  try {
    console.log(label, await run());
  } catch (error) {
    const { name, code, message } = error as NodeJS.ErrnoException;
    console.log(label, name, code, message);
  }
}

async function blobs(directory: string): Promise<void> {
  const file = path.join(directory, 'file.txt');
  fs.writeFileSync(file, 'hello blob');
  const blob = await fs.openAsBlob(file, { type: 'text/plain' });
  console.log(blob, await blob.text(), await blob.slice(1, 4).text());
  console.log(await new Blob(['<', blob, blob.slice(6), '>']).text());
  for await (const chunk of blob.stream()) console.log(chunk);
  await tryIt('clone', () => structuredClone(blob));
  await tryIt('missing', () => fs.openAsBlob(path.join(directory, 'none')));
  await tryIt('path', () => fs.openAsBlob(5 as unknown as string));
  await tryIt('type', () => fs.openAsBlob(file, { type: 5 as unknown as string }));
  await tryIt('options', () => fs.openAsBlob(file, 5 as unknown as object));
  fs.writeFileSync(file, 'other content');
  await tryIt('changed', () => blob.text());
  await tryIt('size', () => blob.size);
  fs.unlinkSync(file);
  await tryIt('gone', () => blob.arrayBuffer());
  await tryIt('gone', () => blob.stream().getReader().read());
}

async function streams(): Promise<void> {
  const loose = stream as unknown as Record<string, (...args: unknown[]) => unknown>;
  const readable = Readable.from(['a']);
  const writable = new Writable({ write: (_chunk, _encoding, callback) => callback() });
  console.log(loose.isDestroyed!(readable), loose.isWritable!(writable), loose.isWritable!(readable), loose.isWritable!({}));
  writable.on('error', (error) => console.log('error', error.name, error.message));
  loose.destroy!(writable);
  console.log(loose.isDestroyed!(writable), loose.isWritable!(writable), loose.isDestroyed!({}));
  await once(writable, 'close').catch(() => {});
  console.log(loose._isUint8Array!(Buffer.alloc(1)), loose._isUint8Array!([]), loose._uint8ArrayToBuffer!(Uint8Array.of(1)));

  const old = Object.assign(new EventEmitter(), { pause() {}, resume() {} });
  const wrapped = (Readable as unknown as { wrap(source: unknown): Readable }).wrap(old);
  setImmediate(() => {
    old.emit('data', { a: 1 });
    old.emit('data', 'b');
    old.emit('end');
  });
  for await (const chunk of wrapped) console.log('wrapped', chunk);

  const kept: string[] = [];
  const sink = new Writable({
    write(chunk, _encoding, callback) {
      kept.push(String(chunk));
      callback();
    },
    destroy(error, callback) {
      console.log('destroy', error?.name);
      callback(error);
    },
  });
  sink.on('error', (error) => console.log('sink', error.name));
  sink.write('x');
  await sink[Symbol.asyncDispose]();
  console.log(kept, sink.destroyed);
  const server = http.createServer().listen(0);
  await once(server, 'listening');
  await server[Symbol.asyncDispose]();
  console.log(server.listening);
}

async function events(): Promise<void> {
  const own = EventEmitter as unknown as { captureRejections: boolean; init: unknown; usingDomains: boolean };
  console.log(own.captureRejections, typeof own.init, own.usingDomains);
  await tryIt('captureRejections', () => (own.captureRejections = 1 as unknown as boolean));
  await tryIt('option', () => new EventEmitter({ captureRejections: 1 as unknown as boolean }));
  own.captureRejections = true;
  const emitter = new EventEmitter();
  own.captureRejections = false;
  emitter.on('work', async () => {
    throw new Error('from a listener');
  });
  emitter.on('error', (error) => console.log('captured', error.message));
  emitter.emit('work');
  await new Promise((resolve) => setImmediate(resolve));
}

async function calls(): Promise<void> {
  const tracker = new assert.CallTracker();
  const twice = tracker.calls(function add(a: number, b: number) {
    return a + b;
  }, 2);
  const once = tracker.calls();
  console.log(twice(1, 2), tracker.getCalls(twice));
  once();
  await tryIt('verify', () => tracker.verify());
  console.log(tracker.report().map(({ stack, ...rest }) => [rest, stack instanceof Error]));
  twice(3, 4);
  await tryIt('verify', () => tracker.verify());
  tracker.reset(once);
  tracker.reset();
  try {
    tracker.verify();
  } catch (error) {
    const { message, ...rest } = error as Error & Record<string, unknown>;
    console.log(message, Object.keys(rest), rest['message 1']);
  }
  await tryIt('getCalls', () => tracker.getCalls(() => {}));
  await tryIt('expected', () => tracker.calls(() => {}, 0));
}

async function modules(directory: string): Promise<void> {
  const map = new SourceMap(
    {
      version: 3,
      file: 'out.js',
      names: ['x', 'y'],
      sources: ['a.ts', 'b.ts'],
      sourcesContent: [],
      sourceRoot: '',
      mappings: 'AAAA,IAAMA,CAAC;;ECCD,A,GADAC;gB',
    } as ConstructorParameters<typeof SourceMap>[0],
    { lineLengths: [10, 0, 20] } as never,
  );
  console.log(map.payload.sources, (map as unknown as { lineLengths: number[] }).lineLengths);
  for (const [line, column] of [[0, 0], [0, 4], [0, 9], [1, 0], [2, 1], [2, 2], [2, 3], [2, 50], [3, 0], [9, 9]] as const) {
    console.log(line, column, map.findEntry(line, column), map.findOrigin(line + 1, column + 1));
  }
  await tryIt('payload', () => new SourceMap(5 as never));

  const base = path.join(directory, 'app', 'src', 'main.js');
  const inner = path.join(directory, 'app', 'node_modules', '@some', 'pack');
  fs.mkdirSync(path.dirname(base), { recursive: true });
  fs.mkdirSync(inner, { recursive: true });
  for (const file of [path.join(directory, 'app', 'package.json'), path.join(inner, 'package.json')]) {
    fs.writeFileSync(file, '{}');
  }
  fs.writeFileSync(base, '');
  const find = (...args: unknown[]) => {
    const found = Reflect.apply(findPackageJSON, undefined, args) as string | undefined;
    return found && path.relative(directory, found);
  };
  console.log(find('./main.js', base), find('..', base), find('@some/pack', base), find('@some/pack/deep/file.js', base));
  await tryIt('missing', () => {
    try {
      return find('nothing', base);
    } catch (error) {
      (error as Error).message = (error as Error).message.replaceAll(directory, '');
      throw error;
    }
  });
  await tryIt('no base', () => find('./x.js'));
  await tryIt('no arguments', () => find());
}

export async function main(): Promise<void> {
  const directory = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'less-used-')));
  try {
    await blobs(directory);
    await modules(directory);
  } finally {
    fs.rmSync(directory, { recursive: true });
  }
  await streams();
  await events();
  await calls();
  console.log(crypto.secureHeapUsed(), crypto.getFips(), crypto.setFips(false));
  await tryIt('engine', () => crypto.setEngine('some'));
  await tryIt('engine', () => crypto.setEngine(5 as unknown as string));
  const { setTraceSigInt } = util as unknown as { setTraceSigInt(enable: unknown): void };
  console.log(setTraceSigInt(false));
}

import { Readable, Writable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { promisify } from 'node:util';
import zlib, { constants } from 'node:zlib';

/** What Node made of the text below. */
const fromNode = Buffer.from(
  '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',
  'base64',
);
const text = Array.from({ length: 400 }, (_, i) => `line ${(i * i) % 97} of ${i}\n`).join('');

function attempt(name: string, run: () => unknown): void {
  try {
    console.log(name, run());
  } catch (error) {
    const { name: kind, message, code, errno } = error as NodeJS.ErrnoException;
    console.log(name, kind, message, code, errno);
  }
}

const hex = (bytes: Uint8Array) => Buffer.from(bytes).toString('hex');
const joined = (...parts: Uint8Array[]) => Buffer.concat(parts);
const collect = async (stream: AsyncIterable<Uint8Array>) => {
  const parts: Uint8Array[] = [];
  for await (const part of stream) parts.push(part);
  return { sizes: parts.map((part) => part.length), text: Buffer.concat(parts).toString() };
};

function together(): void {
  attempt('node', () => zlib.gunzipSync(fromNode).toString() === text);
  const forms = [
    [zlib.deflateSync, zlib.inflateSync],
    [zlib.gzipSync, zlib.gunzipSync],
    [zlib.deflateRawSync, zlib.inflateRawSync],
    [zlib.gzipSync, zlib.unzipSync],
    [zlib.deflateSync, zlib.unzipSync],
  ] as const;
  const every = [
    {},
    { level: 0 },
    { level: 1 },
    { level: 9, memLevel: 9 },
    { windowBits: 9 },
    { strategy: constants.Z_HUFFMAN_ONLY },
    { strategy: constants.Z_RLE },
    { strategy: constants.Z_FIXED },
    { strategy: constants.Z_FILTERED, level: 4 },
    { chunkSize: 64 },
  ];
  for (const [compress, decompress] of forms) {
    const same = every.map(
      (options) => decompress(compress(text, options), { chunkSize: 100 }).toString() === text,
    );
    console.log(same.join(), hex(compress('hello')), hex(compress('')), hex(compress(new Uint16Array([1, 2]))));
  }
  console.log([-1, 0, 1, 5, 6, 9].map((level) => hex(zlib.deflateSync('a', { level }))).join());

  const dictionary = Buffer.from('hello world this is a dictionary');
  const known = zlib.deflateSync('hello world', { dictionary });
  attempt('dictionary', () => zlib.inflateSync(known, { dictionary }).toString());
  attempt('no dictionary', () => zlib.inflateSync(known));
  attempt('bad dictionary', () => zlib.inflateSync(known, { dictionary: Buffer.from('x') }));
  const raw = zlib.deflateRawSync('hello world', { dictionary });
  attempt('raw dictionary', () => zlib.inflateRawSync(raw, { dictionary }).toString());
  attempt('no raw dictionary', () => zlib.inflateRawSync(raw));

  const member = zlib.gzipSync('hello');
  attempt('members', () => zlib.gunzipSync(joined(member, member)).toString());
  attempt('zeros after', () => zlib.gunzipSync(joined(member, Buffer.from([0, 1, 2]))).toString());
  attempt('junk after', () => zlib.gunzipSync(joined(member, Buffer.from([1, 2, 3]))).toString());
  attempt('junk after zlib', () =>
    zlib.inflateSync(joined(zlib.deflateSync('a'), Buffer.from('b'))).toString(),
  );
  const inputs = { empty: '', text: 'hello', gzip: Buffer.from([0x1f]), other: Buffer.from([0x1f, 2, 3]) };
  for (const [name, input] of Object.entries(inputs)) {
    attempt(`gunzip ${name}`, () => zlib.gunzipSync(input));
    attempt(`inflate ${name}`, () => zlib.inflateSync(input));
    attempt(`inflateRaw ${name}`, () => zlib.inflateRawSync(input));
    attempt(`unzip ${name}`, () => zlib.unzipSync(input));
  }
  const changed = (at: number) => {
    const copy = Buffer.from(member);
    copy[copy.length - at] ^= 1;
    return copy;
  };
  attempt('sum', () => zlib.gunzipSync(changed(5)));
  attempt('length', () => zlib.gunzipSync(changed(1)));
  attempt('cut', () => zlib.gunzipSync(member.subarray(0, -2)));
  attempt('cut with a flush', () =>
    zlib.gunzipSync(member.subarray(0, -10), { finishFlush: constants.Z_SYNC_FLUSH }).toString(),
  );
  attempt('sync flush', () => hex(zlib.deflateSync('hello', { finishFlush: constants.Z_SYNC_FLUSH })));
  attempt('window', () => zlib.inflateSync(zlib.deflateSync(text), { windowBits: 9 }));
  attempt('most', () => zlib.gunzipSync(fromNode, { maxOutputLength: 100 }));
  attempt('info', () => {
    const { buffer, engine } = zlib.gzipSync('a', { info: true } as never) as never as {
      buffer: Buffer;
      engine: zlib.Gzip;
    };
    return [buffer.length, engine instanceof zlib.Gzip, engine.bytesWritten];
  });

  attempt('level', () => zlib.gzipSync('a', { level: 10 }));
  attempt('level type', () => zlib.gzipSync('a', { level: 'x' } as never));
  attempt('level infinite', () => zlib.gzipSync('a', { level: Infinity }));
  attempt('level nan', () => zlib.gzipSync('a', { level: NaN }).length);
  attempt('window bits', () => zlib.gzipSync('a', { windowBits: 8 }));
  attempt('raw window bits', () => zlib.inflateRawSync(zlib.deflateRawSync('a', { windowBits: 8 })).toString());
  attempt('chunk size', () => zlib.gzipSync('a', { chunkSize: 1 }));
  attempt('flush', () => zlib.gzipSync('a', { flush: 9 }));
  attempt('dictionary type', () => zlib.gzipSync('a', { dictionary: 'x' } as never));
  attempt('input', () => zlib.gzipSync(1 as never));
  attempt('crc32', () => [zlib.crc32('hello'), zlib.crc32(Buffer.from('lo'), zlib.crc32('hel')), zlib.crc32('')]);
  attempt('crc32 type', () => zlib.crc32(1 as never));
  attempt('crc32 value', () => zlib.crc32('a', -1));
}

async function streams(): Promise<void> {
  const sent = Readable.from([text]).pipe(zlib.createGzip());
  console.log(await collect(sent.pipe(zlib.createGunzip({ chunkSize: 1000 }))));
  const parts: Buffer[] = [];
  const sink = new Writable({
    write(part, _encoding, done) {
      parts.push(part);
      setImmediate(done);
    },
  });
  const inflate = zlib.createInflate({ chunkSize: 64, highWaterMark: 100 } as never);
  await pipeline(Readable.from([text, text]), zlib.createDeflate({ level: 9 }), inflate, sink);
  console.log(Buffer.concat(parts).toString() === text + text, inflate.bytesWritten > 0);

  const events: string[] = [];
  const gzip = zlib.createGzip();
  for (const name of ['finish', 'end', 'close', 'prefinish']) gzip.on(name, () => events.push(name));
  gzip.write('one');
  await new Promise<void>((resolve) => gzip.flush(() => resolve()));
  const flushed = gzip.read() as Buffer;
  console.log(zlib.gunzipSync(flushed, { finishFlush: constants.Z_SYNC_FLUSH }).toString());
  await new Promise<void>((resolve) => gzip.params(9, constants.Z_DEFAULT_STRATEGY, () => resolve()));
  gzip.end('two');
  const rest: Buffer[] = [];
  for await (const part of gzip) rest.push(part);
  await new Promise((resolve) => setImmediate(resolve));
  console.log(zlib.gunzipSync(joined(flushed, ...rest)).toString(), events, gzip.bytesWritten);

  const reset = zlib.createDeflate();
  reset.reset();
  reset.close(() => console.log('closed', reset.destroyed));
  await new Promise((resolve) => setImmediate(resolve));

  const report = (error: NodeJS.ErrnoException) => console.log('error', error.message, error.code);
  const bad = zlib.createGunzip();
  bad.on('error', report);
  bad.end('not gzip at all');
  await new Promise((resolve) => bad.on('close', resolve));
  const junk = zlib.createInflate({ rejectGarbageAfterEnd: true } as never);
  junk.on('error', report);
  junk.end(joined(zlib.deflateSync('a'), Buffer.from('junk')));
  junk.resume();
  await new Promise((resolve) => junk.on('close', resolve));

  const gunzip = promisify(zlib.gunzip);
  console.log((await gunzip(fromNode)).toString() === text);
  await gunzip('hello').catch(report);
  await gunzip(fromNode, { maxOutputLength: 10 }).catch(report);
  await new Promise<void>((resolve) => {
    zlib.deflate('callback', { level: 1 }, (error, bytes) => {
      console.log(error, zlib.inflateSync(bytes).toString());
      resolve();
    });
  });
  attempt('callback', () => zlib.gzip('a', undefined as never));
}

export async function main(): Promise<void> {
  together();
  await streams();
  console.log(zlib.codes, constants, Object.keys(zlib));
  const Old = zlib as never as { Gzip(options?: object): object; Z_FINISH: number };
  console.log(Old.Gzip() instanceof zlib.Gzip, Old.Z_FINISH, zlib.Deflate.name, new zlib.Unzip() instanceof zlib.Unzip);
}

// Streams made of others: `Duplex.from`, `stream.compose`, and web streams with Node's.

import { Duplex, PassThrough, Readable, Transform, Writable, compose, finished, pipeline, promises } from 'node:stream';

type Failure = NodeJS.ErrnoException | null | undefined;
/** An error without what a stream looks like, whose own fields are Node's business. */
const told = (error: Failure) =>
  error ? `${error.name} ${error.code} ${error.message.replace(/ Received (?:Read|Writ)able \{.*/s, '')}` : 'no error';

const upper = () =>
  new Transform({
    transform(chunk, _encoding, callback) {
      callback(null, String(chunk).toUpperCase());
    },
  });

async function text(stream: AsyncIterable<unknown>): Promise<string> {
  let all = '';
  for await (const chunk of stream) all += typeof chunk === 'string' ? chunk : Buffer.from(chunk as Uint8Array).toString();
  return all;
}

async function tryIt(label: string, run: () => unknown): Promise<void> {
  try {
    console.log(label, await run());
  } catch (error) {
    console.log(label, told(error as Failure));
  }
}

async function toWeb(): Promise<void> {
  const web = Readable.toWeb(Readable.from([Buffer.from('ab'), Buffer.from('cd')], { objectMode: false }));
  const reader = web.getReader();
  console.log(web instanceof ReadableStream, await reader.read(), await reader.read(), await reader.read());
  const objects = Readable.toWeb(Readable.from([{ a: 1 }, { a: 2 }]));
  for await (const value of objects) console.log(value);
  await tryIt('failing', async () => {
    const source = new Readable({ read() { this.destroy(new Error('broken')); } });
    return Readable.toWeb(source).getReader().read();
  });
  await tryIt('cancelled', async () => {
    const source = new Readable({ read() {} });
    const closed = new Promise((resolve) => source.on('error', resolve).on('close', () => resolve('closed')));
    await Readable.toWeb(source).cancel(new Error('enough'));
    return told((await closed) as Failure);
  });
  const written: string[] = [];
  const target = new Writable({
    highWaterMark: 2,
    write(chunk, _encoding, callback) {
      written.push(String(chunk));
      setImmediate(callback);
    },
  });
  const writer = Writable.toWeb(target).getWriter();
  for (const chunk of ['one', 'two', 'three']) await writer.write(chunk);
  await writer.close();
  console.log(written, target.writableFinished);
  const { readable, writable } = Duplex.toWeb(upper());
  const own = writable.getWriter();
  void own.write('both').then(() => own.close());
  console.log(await text(readable as unknown as AsyncIterable<Uint8Array>));
  await tryIt('not a stream', () => Readable.toWeb({} as Readable));
}

async function fromWeb(): Promise<void> {
  const source = new ReadableStream({
    start(controller) {
      for (const part of ['x', 'y', 'z']) controller.enqueue(new TextEncoder().encode(part));
      controller.close();
    },
  });
  const readable = Readable.fromWeb(source as Parameters<typeof Readable.fromWeb>[0], { encoding: 'utf8' });
  console.log(readable instanceof Readable, await readable.toArray());
  await tryIt('failing', () => {
    const failing = new ReadableStream({ pull: (controller) => controller.error(new Error('no more')) });
    return text(Readable.fromWeb(failing as Parameters<typeof Readable.fromWeb>[0]));
  });
  const parts: unknown[] = [];
  const sink = new WritableStream({ write: (chunk) => void parts.push(chunk), close: () => void parts.push('end') });
  const writable = Writable.fromWeb(sink as Parameters<typeof Writable.fromWeb>[0]);
  writable.write('text');
  writable.write(Buffer.from('bytes'));
  await new Promise<void>((resolve) => writable.end(resolve));
  console.log(parts);
  const both = Duplex.fromWeb(new TransformStream() as Parameters<typeof Duplex.fromWeb>[0], { encoding: 'utf8', objectMode: true });
  both.write('through');
  both.end();
  console.log(await both.toArray());
  await tryIt('not a stream', () => Readable.fromWeb({} as Parameters<typeof Readable.fromWeb>[0]));
}

async function together(): Promise<void> {
  const parts: unknown[] = [];
  const sink = new WritableStream({ write: (chunk) => void parts.push(String(chunk)) });
  await promises.pipeline(Readable.from(['a', 'b']), upper(), sink as unknown as NodeJS.WritableStream);
  console.log(parts);
  const double = new TransformStream({ transform: (chunk, controller) => controller.enqueue(`${chunk}${chunk}`) });
  const all = await promises.pipeline(
    ['c', 'd'],
    double as unknown as NodeJS.ReadWriteStream,
    (source: AsyncIterable<unknown>) => text(source),
  );
  console.log(all);
  const done = new ReadableStream({ start: (controller) => controller.close() });
  await tryIt('finished', () => promises.finished(done as unknown as NodeJS.ReadableStream));
  const broken = new WritableStream({ start: (controller) => controller.error(new Error('broken')) });
  await tryIt('finished', () => promises.finished(broken as unknown as NodeJS.WritableStream));
}

async function from(): Promise<void> {
  console.log(await text(Duplex.from(['a', 'b'])));
  console.log(await text(Duplex.from(Promise.resolve('later'))));
  console.log(await text(Duplex.from(new Blob(['blob']))));
  const generator = Duplex.from(async function* (source: AsyncIterable<unknown>) {
    for await (const chunk of source) yield `<${chunk}>`;
  });
  generator.write('1');
  generator.end('2');
  console.log(await generator.toArray());
  const seen: string[] = [];
  const consumer = Duplex.from(async (source: AsyncIterable<unknown>) => {
    for await (const chunk of source) seen.push(String(chunk));
  });
  consumer.write('in');
  consumer.end();
  await promises.finished(consumer);
  console.log(seen, consumer.readable, consumer.writable);
  const pass = new PassThrough();
  const joined = Duplex.from({ readable: pass.pipe(upper()), writable: pass });
  joined.end('joined');
  console.log(await text(joined));
  const same = new PassThrough();
  console.log(Duplex.from(same) === same);
  await tryIt('rejected', () => text(Duplex.from(Promise.reject(new Error('later')))));
  await tryIt('not a stream', () => Duplex.from(5 as unknown as string));
  await tryIt('a number', () => Duplex.from((() => 5) as unknown as string));
}

async function composed(): Promise<void> {
  const spaces = async function* (source: AsyncIterable<unknown>) {
    for await (const chunk of source) yield String(chunk).replaceAll(' ', '_');
  };
  const stream = compose(spaces, upper());
  stream.end('hello big world');
  console.log(await text(stream));
  console.log(await Readable.from(['a b', 'c']).compose(spaces).toArray());
  const web = compose(new TransformStream() as unknown as NodeJS.ReadWriteStream, upper());
  web.end('web');
  console.log(await text(web));
  const failing = compose(upper(), async function* (source: AsyncIterable<unknown>) {
    for await (const _ of source) throw new Error('in the middle');
    yield 1;
  });
  failing.end('x');
  await tryIt('failing', () => text(failing));
  const destroyed = compose(upper(), new PassThrough());
  await new Promise<void>((resolve) => {
    destroyed.on('error', (error) => console.log(told(error))).on('close', resolve).destroy();
  });
  await tryIt('nothing', () => (compose as () => unknown)());
  await tryIt('not readable', () => compose(new Writable({ write() {} }), upper()));
  await tryIt('not writable', () => compose(upper(), Readable.from([])));
  await new Promise<void>((resolve) => {
    const last = compose(upper(), new Writable({ write: (_chunk, _encoding, callback) => callback() }));
    finished(last, (error) => {
      console.log(told(error), last.readable);
      resolve();
    });
    last.end('sink');
  });
  await new Promise<void>((resolve) => {
    pipeline(Readable.from(['p']), compose(upper(), new PassThrough()), new Writable({
      write(chunk, _encoding, callback) {
        console.log(String(chunk));
        callback();
      },
    }), (error) => resolve(console.log(told(error))));
  });
}

export async function main(): Promise<void> {
  await toWeb();
  await fromWeb();
  await together();
  await from();
  await composed();
}

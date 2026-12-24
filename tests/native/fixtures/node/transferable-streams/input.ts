// Streams that are transferred: to a copy in the same thread, and in messages.
import { MessageChannel } from 'node:worker_threads';

function attempt(name: string, action: () => unknown) {
  try {
    console.log(name, action());
  } catch (error: any) {
    console.log(name, error.name, error.code, error.message);
  }
}

const move = <T extends object>(stream: T): T => structuredClone(stream, { transfer: [stream as any] });

async function read(stream: ReadableStream) {
  const all: unknown[] = [];
  for await (const chunk of stream) all.push(chunk);
  return all;
}

const count = (to: number) => {
  let next = 0;
  return new ReadableStream({
    pull(controller) {
      controller.enqueue({ next: next++ });
      if (next === to) controller.close();
    },
  });
};

async function readable() {
  const stream = count(3);
  const copy = move(stream);
  console.log(stream.locked, copy.locked, copy instanceof ReadableStream, copy === stream);
  console.log(await read(copy), copy.locked);
  attempt('again', () => move(stream));
  attempt('not listed', () => structuredClone(count(1)));
  attempt('twice', () => {
    const own = count(1);
    return structuredClone(own, { transfer: [own, own] as any });
  });

  // Through two hops.
  console.log(await read(move(move(count(2)))));

  const failing = move(new ReadableStream({ pull: (controller) => controller.error(new RangeError('source')) }));
  await failing.getReader().read().catch((error) => console.log(error.name, error.message, error instanceof RangeError));

  const canceled = Promise.withResolvers<unknown>();
  const other = move(new ReadableStream({ cancel: canceled.resolve }));
  await other.cancel('enough');
  console.log(await canceled.promise);

  // What can't be cloned ends both.
  const ended = Promise.withResolvers<any>();
  const bad = move(new ReadableStream({ pull: (controller) => controller.enqueue(() => {}), cancel: ended.resolve }));
  // Node's message here is about its own copy of the error.
  await bad.getReader().read().catch((error) => console.log(error.name, error.code));
  console.log((await ended.promise).name);

  const bytes = move(new Blob(['some ', 'text']).stream());
  attempt('byob', () => bytes.getReader({ mode: 'byob' }));
  console.log(Buffer.concat(await read(bytes) as Uint8Array[]).toString());
}

function collector(log: unknown[]) {
  return new WritableStream({
    write: (chunk) => void log.push(chunk),
    close: () => void log.push('closed'),
    abort: (reason) => void log.push(['aborted', reason]),
  });
}

const settle = () => new Promise((done) => setTimeout(done, 20));

async function writable() {
  const log: unknown[] = [];
  const stream = collector(log);
  const copy = move(stream);
  console.log(stream.locked, copy.locked, copy instanceof WritableStream);
  const writer = copy.getWriter();
  await writer.write({ a: 1 });
  await writer.write(new Map([[1, 2]]));
  await writer.close();
  await settle();
  console.log(log);
  attempt('locked', () => move(copy));

  const second: unknown[] = [];
  await move(collector(second)).abort('stop');
  await settle();
  console.log(second);

  const failing = move(new WritableStream({ write: () => Promise.reject(new TypeError('sink')) })).getWriter();
  failing.write(1).catch(() => {});
  await failing.closed.catch((error) => console.log(error.name, error.message));

  const third: unknown[] = [];
  const bad = move(collector(third)).getWriter();
  bad.closed.catch(() => {});
  await bad.write(Symbol('s')).catch((error) => console.log(error.name, error.message));
  await settle();
  console.log((third as any)[0][0], (third as any)[0][1].name);
}

async function transform() {
  const upper = new TransformStream({ transform: (chunk, controller) => controller.enqueue(chunk.toUpperCase()) });
  const copy = move(upper);
  console.log(copy instanceof TransformStream, upper.readable.locked, upper.writable.locked, copy.readable.locked);
  const all = read(copy.readable);
  const writer = copy.writable.getWriter();
  await writer.write('a');
  await writer.write('b');
  await writer.close();
  console.log(await all);
  const locked = new TransformStream();
  locked.writable.getWriter();
  attempt('locked', () => move(locked));
}

async function messages() {
  const { port1, port2 } = new MessageChannel();
  const received = Promise.withResolvers<{ streams: ReadableStream[] }>();
  port2.on('message', received.resolve);
  const streams = [count(2), count(1)];
  attempt('one missing', () => port1.postMessage({ streams }, [streams[0]] as any));
  console.log(streams.map((stream) => stream.locked));
  port1.postMessage({ streams }, streams as any);
  const { streams: copies } = await received.promise;
  console.log(await Promise.all(copies.map(read)));
  port1.close();
  await new Promise((done) => port2.once('close', done as any));
}

export async function main() {
  // Streams that no one reads don't keep the program running.
  const timer = setInterval(() => {}, 1000);
  await readable();
  await writable();
  await transform();
  await messages();
  clearInterval(timer);
  move(new ReadableStream());
}

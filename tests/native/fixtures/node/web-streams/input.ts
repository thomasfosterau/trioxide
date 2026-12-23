import { setTimeout as sleep } from 'node:timers/promises';
import * as web from 'node:stream/web';

type Failure = NodeJS.ErrnoException;

function describe(error: unknown): string {
  if (!(error instanceof Error)) return `value ${String(error)}`;
  const { name, code, message } = error as Failure;
  return `${name} ${code} ${message}`;
}

/** Shows what a promise or a call gives. */
async function attempt(label: string, action: () => unknown): Promise<void> {
  try {
    console.log(label, await action());
  } catch (error) {
    console.log(label, 'failed:', describe(error));
  }
}

/** Shows everything a stream gives. */
async function drain(stream: ReadableStream): Promise<unknown[]> {
  const chunks: unknown[] = [];
  for await (const chunk of stream) chunks.push(chunk);
  return chunks;
}

function numbers(count: number, log?: string[]): ReadableStream<number> {
  let next = 0;
  return new ReadableStream<number>({
    pull(controller) {
      log?.push(`pull ${next}`);
      if (next === count) controller.close();
      else controller.enqueue(next++);
    },
    cancel(reason) {
      log?.push(`cancel ${reason}`);
    },
  });
}

async function reading(): Promise<void> {
  const log: string[] = [];
  const stream = new ReadableStream<string>({
    start(controller) {
      log.push(`start ${controller.desiredSize}`);
      controller.enqueue('a');
      log.push(`after a ${controller.desiredSize}`);
      controller.enqueue('b');
      controller.close();
      log.push(`closed ${controller.desiredSize}`);
      try {
        controller.enqueue('c');
      } catch (error) {
        log.push(describe(error));
      }
    },
  }, { highWaterMark: 3 });
  const reader = stream.getReader();
  console.log(stream.locked, await reader.read(), await reader.read(), await reader.read());
  await reader.closed;
  reader.releaseLock();
  console.log(stream.locked, log);
  await attempt('released', () => reader.read());
  await attempt('released closed', () => reader.closed);
  await attempt('released cancel', () => reader.cancel());

  const pulls: string[] = [];
  console.log(await drain(numbers(4, pulls)), pulls);
  const partial: string[] = [];
  for await (const value of numbers(9, partial)) if (value === 2) break;
  console.log(partial);
  const kept = numbers(5);
  for await (const value of kept.values({ preventCancel: true })) if (value === 1) break;
  console.log(await drain(kept));

  const failing = new ReadableStream({
    pull() {
      throw new RangeError('no more');
    },
  });
  await attempt('pull fails', () => drain(failing));
  await attempt('again', () => failing.getReader().closed);
  const broken = new ReadableStream({ start: () => Promise.reject(new Error('start')) });
  await attempt('start fails', () => broken.getReader().read());
  await attempt('start throws', () => new ReadableStream({
    start() {
      throw new Error('at once');
    },
  }));
}

async function locking(): Promise<void> {
  const stream = numbers(3);
  const reader = stream.getReader();
  await attempt('second reader', () => stream.getReader());
  await attempt('cancel locked', () => stream.cancel());
  await attempt('tee locked', () => stream.tee());
  await attempt('pipe locked', () => stream.pipeTo(new WritableStream()));
  await attempt('through locked', () => stream.pipeThrough(new TransformStream()));
  await attempt('mode', () => numbers(1).getReader({ mode: 'other' as 'byob' }));
  await attempt('byob', () => numbers(1).getReader({ mode: 'byob' }));
  const read = Promise.all([reader.read(), reader.read()]);
  console.log(await read);
  await reader.cancel('enough');
  await attempt('no stream', () => new ReadableStreamDefaultReader({} as ReadableStream));
  await attempt('controller', () => new (ReadableStreamDefaultController as unknown as new () => unknown)());
  await attempt('type', () => new ReadableStream({ type: 'x' as 'bytes' }));
  await attempt('mark', () => new ReadableStream({}, { highWaterMark: -1 }));
  await attempt('size', () => new ReadableStream({}, { size: 1 as unknown as () => number }));
  await attempt('chunk size', () => new ReadableStream({
    start: (controller) => controller.enqueue(1),
  }, { size: () => Number.NaN }));
  const waiting = new ReadableStream().getReader();
  const pending = attempt('read', () => waiting.read());
  waiting.releaseLock();
  await pending;
}

async function writing(): Promise<void> {
  const log: string[] = [];
  const stream = new WritableStream<string>({
    start: () => void log.push('start'),
    async write(chunk) {
      log.push(`begin ${chunk}`);
      await sleep(1);
      log.push(`end ${chunk}`);
    },
    close: () => void log.push('close'),
    abort: (reason) => void log.push(`abort ${reason}`),
  }, new CountQueuingStrategy({ highWaterMark: 2 }));
  const writer = stream.getWriter();
  console.log(stream.locked, writer.desiredSize);
  const first = writer.write('a');
  const second = writer.write('b');
  console.log(writer.desiredSize);
  void writer.ready.then(() => log.push('ready'));
  await Promise.all([first, second]);
  await writer.close();
  console.log(log, writer.desiredSize, await writer.closed);
  await attempt('write closed', () => writer.write('c'));
  await attempt('close twice', () => writer.close());
  writer.releaseLock();
  await attempt('released', () => writer.write('d'));
  await attempt('released size', () => writer.desiredSize);
  await attempt('released closed', () => writer.closed);

  const failing = new WritableStream({
    write() {
      throw new Error('disk full');
    },
  });
  const failed = failing.getWriter();
  await attempt('write fails', () => failed.write(1));
  await attempt('then', () => failed.write(2));
  await attempt('closed', () => failed.closed);
  console.log(failed.desiredSize);

  let signal: AbortSignal | undefined;
  const aborted = new WritableStream({
    start: (controller) => void (signal = controller.signal),
    write: () => new Promise((resolve) => signal!.addEventListener('abort', () => resolve(), { once: true })),
    abort: (reason) => void log.push(`aborted ${reason}`),
  });
  const slow = aborted.getWriter();
  const write = attempt('in flight', () => slow.write(1));
  const queued = attempt('queued', () => slow.write(2));
  await sleep(1);
  await slow.abort('stop');
  await write;
  await queued;
  await attempt('closed', () => slow.closed);
  console.log(signal!.aborted, signal!.reason, log.at(-1));
  await attempt('sink type', () => new WritableStream({ type: 'x' as unknown as undefined }));
  await attempt('locked', () => aborted.close());
}

async function transforming(): Promise<void> {
  const upper = new TransformStream<string, string>({
    start: (controller) => controller.enqueue('['),
    transform: (chunk, controller) => controller.enqueue(chunk.toUpperCase()),
    flush: (controller) => controller.enqueue(']'),
  });
  console.log(await drain(ReadableStream.from(['a', 'b', 'c']).pipeThrough(upper)));
  console.log(await drain(numbers(3).pipeThrough(new TransformStream())));
  const taken = new TransformStream<number, number>({
    transform(chunk, controller) {
      controller.enqueue(chunk);
      if (chunk === 2) controller.terminate();
    },
  });
  const log: string[] = [];
  console.log(await drain(numbers(9, log).pipeThrough(taken)));
  await sleep(1);
  console.log(log);
  const failing = new TransformStream({
    transform() {
      throw new Error('bad chunk');
    },
  });
  await attempt('transform fails', () => drain(numbers(3).pipeThrough(failing)));
  const cancelled = new TransformStream({ cancel: (reason) => void log.push(`cancel ${reason}`) });
  await cancelled.readable.cancel('why');
  await attempt('writable', () => cancelled.writable.getWriter().closed);
  console.log(log.at(-1));
  await attempt('readableType', () => new TransformStream({ readableType: 'x' as unknown as undefined }));

  const text = ReadableStream.from(['h\ud83d', '\ude00é', '\ud83d']).pipeThrough(new TextEncoderStream());
  const [bytes, again] = text.tee();
  console.log(await drain(bytes));
  const decoded = again.pipeThrough(new TextDecoderStream() as unknown as TransformStream<Uint8Array, string>);
  console.log(await drain(decoded));
  const pieces = ReadableStream.from([new Uint8Array([0xf0, 0x9f]), new Uint8Array([0x98, 0x80, 0x41])]);
  console.log(await drain(pieces.pipeThrough(new TextDecoderStream() as unknown as TransformStream)));
  const fatal = new TextDecoderStream('utf-8', { fatal: true });
  console.log(fatal.encoding, fatal.fatal, fatal.ignoreBOM);
  const invalid = ReadableStream.from([new Uint8Array([0xff])]);
  await attempt('invalid', () => drain(invalid.pipeThrough(fatal as unknown as TransformStream)));
}

async function piping(): Promise<void> {
  const log: string[] = [];
  const sink = (): WritableStream => new WritableStream({
    write: (chunk) => void log.push(`write ${chunk}`),
    close: () => void log.push('close'),
    abort: (reason) => void log.push(`abort ${describe(reason)}`),
  });
  await numbers(3, log).pipeTo(sink());
  console.log(log.splice(0));
  const open = sink();
  await numbers(1).pipeTo(open, { preventClose: true });
  await open.getWriter().close();
  console.log(log.splice(0));
  const failing = new ReadableStream({
    start(controller) {
      controller.enqueue(1);
      controller.error(new Error('source'));
    },
  });
  await attempt('source fails', () => failing.pipeTo(sink()));
  await attempt('sink fails', () => numbers(3, log).pipeTo(new WritableStream({
    write() {
      throw new Error('sink');
    },
  })));
  console.log(log.splice(0));
  const controller = new AbortController();
  const endless = new ReadableStream({
    async pull(own) {
      await sleep(1);
      own.enqueue('x');
    },
    cancel: (reason) => void log.push(`cancel ${reason}`),
  });
  const pipe = attempt('aborted', () => endless.pipeTo(sink(), { signal: controller.signal }));
  await sleep(2);
  controller.abort('late');
  await pipe;
  console.log(log.filter((line) => !line.startsWith('write')));
  await attempt('no sink', () => numbers(1).pipeTo({} as WritableStream));
  await attempt('no transform', () => numbers(1).pipeThrough({} as TransformStream));
  await attempt('signal', () => numbers(1).pipeTo(sink(), { signal: 1 as unknown as AbortSignal }));
}

async function branches(): Promise<void> {
  const log: string[] = [];
  const [first, second] = numbers(4, log).tee();
  console.log(await drain(first), await drain(second));
  const [third, fourth] = numbers(4, log.splice(0) && log).tee();
  const cancel = third.cancel('one');
  console.log(await drain(fourth), await Promise.race([cancel, 'pending']));
  const [fifth, sixth] = numbers(4, log).tee();
  await Promise.all([fifth.cancel('one'), sixth.cancel('two')]);
  console.log(log.at(-1));
}

async function bytes(): Promise<void> {
  const log: string[] = [];
  let next = 1;
  const stream = new ReadableStream({
    type: 'bytes',
    pull(controller) {
      const { byobRequest } = controller;
      log.push(`pull ${byobRequest?.view?.byteLength} ${controller.desiredSize}`);
      if (next > 6) {
        controller.close();
        byobRequest?.respond(0);
        return;
      }
      if (byobRequest?.view) {
        const view = byobRequest.view as Uint8Array;
        view[0] = next++;
        view[1] = next++;
        byobRequest.respond(2);
      } else {
        controller.enqueue(new Uint8Array([next++, next++, next++]));
      }
    },
  });
  const reader = stream.getReader({ mode: 'byob' });
  console.log(await reader.read(new Uint8Array(4)));
  console.log(await reader.read(new Uint16Array(2), { min: 2 }));
  console.log(await reader.read(new Uint8Array(new ArrayBuffer(8), 2, 3)));
  console.log(log);
  await attempt('empty', () => reader.read(new Uint8Array(0)));
  await attempt('min', () => reader.read(new Uint8Array(1), { min: 2 }));
  await attempt('no view', () => reader.read([] as unknown as Uint8Array));

  const pushed = new ReadableStream({
    type: 'bytes',
    start(controller) {
      controller.enqueue(new Uint8Array([1, 2, 3, 4, 5]));
      controller.enqueue(new Uint8Array([6, 7]));
      console.log(controller.desiredSize, controller.byobRequest);
      controller.close();
    },
  });
  const own = pushed.getReader({ mode: 'byob' });
  console.log(await own.read(new Uint8Array(3)), await own.read(new DataView(new ArrayBuffer(8))));
  own.releaseLock();
  console.log(await drain(pushed));
  const automatic = new ReadableStream({
    type: 'bytes',
    autoAllocateChunkSize: 4,
    pull(controller) {
      const request = controller.byobRequest!;
      (request.view as Uint8Array).fill(7);
      request.respond(3);
      if (next++ > 7) controller.close();
    },
  });
  console.log(await drain(automatic));
  const source = new ReadableStream({
    type: 'bytes',
    start(controller) {
      controller.enqueue(new Uint8Array([1, 2]));
      controller.enqueue(new Uint8Array([3]));
      controller.close();
    },
  });
  const [left, right] = source.tee();
  console.log(await drain(left), await drain(right));
  await attempt('size', () => new ReadableStream({ type: 'bytes' }, { size: () => 1 } as object));
  await attempt('chunk', () => new ReadableStream({
    type: 'bytes',
    start: (controller) => controller.enqueue('x' as unknown as Uint8Array),
  }));
}

async function iterables(): Promise<void> {
  async function* generate(): AsyncGenerator<number> {
    try {
      yield 1;
      yield 2;
      yield 3;
    } finally {
      console.log('finally');
    }
  }
  console.log(await drain(ReadableStream.from(generate())), await drain(ReadableStream.from(new Set([1, 2]))));
  for await (const value of ReadableStream.from(generate())) if (value === 1) break;
  await attempt('not iterable', () => ReadableStream.from(1 as unknown as number[]));
  const iterator = numbers(2).values();
  console.log(await Promise.all([iterator.next(), iterator.next(), iterator.next(), iterator.return!(5)]));
}

function shapes(): void {
  console.log(new ReadableStream(), new WritableStream(), new CountQueuingStrategy({ highWaterMark: 1 }));
  console.log(new TransformStream());
  console.log({ deep: { er: { stream: new ReadableStream() } } });
  console.log(Object.prototype.toString.call(new ReadableStream()), Object.keys(ReadableStream.prototype));
  console.log(Object.keys(web).filter((name) => !name.includes('ompression')).sort().join());
  console.log(web.ReadableStream === ReadableStream, typeof TextDecoderStream);
  const strategy = new ByteLengthQueuingStrategy({ highWaterMark: 5 });
  console.log(strategy.size(new Uint8Array(3)), strategy.size === new ByteLengthQueuingStrategy({ highWaterMark: 1 }).size);
}

/** The order of what streams do and other promise jobs. */
async function order(): Promise<void> {
  const log: string[] = [];
  let isDone = false;
  const ticks = (async () => {
    for (let tick = 0; !isDone && tick < 200; tick++) {
      log.push(`${tick}`);
      await undefined;
    }
  })();
  for await (const value of numbers(2)) log.push(`value ${value}`);
  await numbers(2).pipeThrough(new TransformStream({
    transform: (chunk, controller) => {
      log.push(`transform ${chunk}`);
      controller.enqueue(chunk);
    },
  })).pipeTo(new WritableStream({ write: (chunk) => void log.push(`write ${chunk}`) }));
  isDone = true;
  await ticks;
  console.log(log.join(' '));
}

export async function main(): Promise<void> {
  await reading();
  await locking();
  await writing();
  await transforming();
  await piping();
  await branches();
  await bytes();
  await iterables();
  shapes();
  await order();
}

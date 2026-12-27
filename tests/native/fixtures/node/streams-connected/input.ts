import {
  addAbortSignal, destroy, finished, isDestroyed, isWritable, PassThrough, pipeline, promises,
  Readable, Transform, Writable,
} from 'node:stream';

// `pipe`, `pipeline`, `finished`, async iteration and the operators, where they end early or fail.
const later = async (rounds = 1): Promise<void> => {
  for (let i = 0; i < rounds; i++) await new Promise((resolve) => setImmediate(resolve));
};
const shown = (value: unknown): string => {
  if (!(value instanceof Error)) return JSON.stringify(value) ?? 'undefined';
  const { name, code, message, cause } = value as NodeJS.ErrnoException;
  return `${name} ${code} ${message} ${(cause as Error | undefined)?.message ?? ''}`;
};
const attempt = async (name: string, run: () => unknown): Promise<void> => {
  try {
    console.log(name, shown(await run()));
  } catch (error) {
    console.log(name, 'threw', shown(error));
  }
};
const numbers = (count = 5) => Readable.from(Array.from({ length: count }, (_, i) => i));
const wrong = (value: unknown) => value as never;

async function operators(): Promise<void> {
  const slow = async (x: number) => {
    await later(5 - x);
    return x * 2;
  };
  await attempt('map', () => numbers().map(slow, { concurrency: 3 }).toArray());
  await attempt('filter', () => numbers().filter((x) => x % 2 === 1).toArray());
  await attempt('flatMap', () => numbers(3).flatMap((x) => [x, x]).toArray());
  await attempt('drop and take', () => numbers().drop(2).take(2).toArray());
  await attempt('some', () => numbers().some((x) => x > 3));
  await attempt('every', () => numbers().every((x) => x < 3));
  await attempt('find', () => numbers().find((x) => x > 1));
  await attempt('reduce', () => numbers().reduce((a: number, b: number) => a + b));
  await attempt('reduce', () => numbers().reduce((a: number, b: number) => a + b, 10));
  await attempt('reduce nothing', () => numbers(0).reduce((a: number, b: number) => a + b));
  await attempt('forEach', () => numbers(2).forEach((x) => console.log('each', x)));
  const failing = (x: number) => {
    if (x === 2) throw new Error('two');
    return x;
  };
  await attempt('failing', () => numbers().map(failing).toArray());
  await attempt('no function', () => numbers().map(wrong(1)));
  await attempt('no function', () => numbers().some(wrong(1)));
  await attempt('count', () => numbers().take(-1));
  await attempt('concurrency', () => numbers().map((x) => x, { concurrency: 0 }));
  await attempt('options', () => numbers().toArray(wrong(1)));
  const controller = new AbortController();
  const waiting = async (x: number) => {
    await later(3);
    return x;
  };
  const { signal } = controller;
  const aborted = attempt('aborted', () => numbers().map(waiting, { signal }).toArray());
  controller.abort(new Error('why'));
  await aborted;
}

async function iterated(): Promise<void> {
  const left = numbers();
  for await (const x of left) if (x === 1) break;
  console.log(left.destroyed);
  const kept = numbers();
  for await (const x of kept.iterator({ destroyOnReturn: false })) if (x === 1) break;
  console.log(kept.destroyed, kept.listenerCount('readable'), kept.listenerCount('end'));
  const bad = new Readable({
    read() {
      this.destroy(new Error('bad'));
    },
  });
  await attempt('bad', () => bad.toArray());
  for (const value of [null, 5, {}]) await attempt('from', () => Readable.from(wrong(value)));
  await attempt('null', () => Readable.from([1, null, 2]).toArray());
  let i = 0;
  const endless: AsyncIterableIterator<number> = {
    next: async () => ({ value: i++, done: false }),
    async return() {
      console.log('returned');
      return { value: undefined, done: true };
    },
    [Symbol.asyncIterator]() {
      return this;
    },
  };
  for await (const x of Readable.from(endless)) if (x > 2) break;
  await later(3);
}

async function piped(): Promise<void> {
  const source = new PassThrough();
  const small = new PassThrough({ highWaterMark: 2 });
  const other = new PassThrough();
  console.log(source.pipe(small) === small);
  source.pipe(other);
  source.write('abc');
  source.write('def');
  await later(2);
  console.log(source.isPaused(), String(other.read()));
  small.resume();
  await later(3);
  source.unpipe(other);
  source.write('x');
  await later();
  console.log(other.readableLength, small.listenerCount('drain'), other.listenerCount('close'));
  source.unpipe();
  console.log(source.readableFlowing);
  source.pipe(other);
  source.end('z');
  await later(3);
  console.log(other.writableEnded);
  const from = new PassThrough();
  const failing = new Writable({ write: (_, __, callback) => callback(new Error('write')) });
  from.pipe(failing);
  failing.on('error', (error) => console.log(shown(error)));
  from.write('a');
  await later(3);
}

async function connected(): Promise<void> {
  await new Promise<void>((resolve) => {
    pipeline(
      numbers(3),
      async function* (source: AsyncIterable<number>) {
        for await (const x of source) yield `${x};`;
      },
      new PassThrough(),
      async (source: AsyncIterable<Buffer>) => {
        let text = '';
        for await (const chunk of source) text += chunk;
        return text;
      },
      (error, value) => {
        console.log(shown(error), value);
        resolve();
      },
    );
  });
  const failing = new Transform({
    objectMode: true,
    transform: (_, __, callback) => callback(new Error('middle')),
  });
  const sink = () => new Writable({ write: (_, __, callback) => callback() });
  await attempt('failing', () => promises.pipeline(numbers(3), failing, sink()));
  await attempt('iterable', () => promises.pipeline(['a', 'b'], new PassThrough(), sink()));
  const controller = new AbortController();
  const { signal } = controller;
  const endless = new Readable({ read() {} });
  const aborted = attempt('aborted', () => promises.pipeline(endless, new PassThrough(), { signal }));
  await later();
  controller.abort();
  await aborted;
  const open = new PassThrough();
  await attempt('open', () => promises.pipeline(['a'], open, { end: false }));
  console.log(open.writableEnded);
  await attempt('one', () => promises.pipeline(wrong(numbers()), wrong(undefined)));
  await attempt('no callback', () => pipeline(numbers(), wrong(new PassThrough())));
  await attempt('wrong part', () => promises.pipeline(numbers(), wrong(5), new PassThrough()));
}

async function over(): Promise<void> {
  await attempt('no stream', () => promises.finished(wrong(5)));
  await attempt('no callback', () => finished(numbers(), wrong(5)));
  const cleaned = numbers();
  cleaned.resume();
  await attempt('cleanup', () => promises.finished(cleaned, { cleanup: true }));
  console.log(cleaned.listenerCount('end'), cleaned.listenerCount('error'));
  const closed = new Readable({ read() {} });
  const early = attempt('early', () => promises.finished(closed));
  closed.destroy();
  await early;
  const controller = new AbortController();
  const stream = new Readable({ read() {} });
  addAbortSignal(controller.signal, stream);
  stream.on('error', (error) => console.log(shown(error)));
  controller.abort();
  await later(2);
  console.log(isDestroyed(stream), isWritable(wrong(stream)), isDestroyed(wrong({})));
  const unfinished = new PassThrough();
  unfinished.on('error', (error) => console.log(shown(error)));
  destroy(unfinished);
  await later(2);
  const written = new Writable({ write: (_, __, callback) => callback() });
  finished(written, function (this: unknown, ...rest: unknown[]) {
    console.log(this === written, rest.length);
  });
  const forget = finished(written, () => console.log('never'));
  forget();
  written.end();
  await later(3);
  finished(written, (error) => console.log('late', shown(error)));
  await later();
}

export async function main(): Promise<void> {
  await operators();
  await iterated();
  await piped();
  await connected();
  await over();
}

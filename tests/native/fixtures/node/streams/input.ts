import { Duplex, PassThrough, Readable, Transform, Writable, finished, pipeline } from 'node:stream';
import { pipeline as pipelined } from 'node:stream/promises';

class Collector extends Writable {
  readonly chunks: string[] = [];
  override _write(chunk: Buffer, _encoding: BufferEncoding, done: (error?: Error | null) => void): void {
    this.chunks.push(chunk.toString());
    setImmediate(done);
  }
  override _final(done: () => void): void {
    this.chunks.push('final');
    done();
  }
}

const upper = () =>
  new Transform({
    transform(chunk, _encoding, done) {
      done(null, chunk.toString().toUpperCase());
    },
    flush(done) {
      this.push('!');
      done();
    },
  });

async function reading(): Promise<void> {
  const parts: unknown[] = [];
  for await (const chunk of Readable.from(['a', 'b', { c: 1 }])) parts.push(chunk);
  console.log(parts);

  const readable = new Readable({ read() {} });
  readable.on('end', () => console.log('end', readable.readableEnded));
  readable.on('close', () => console.log('close', readable.destroyed));
  readable.push('hello ');
  readable.push(Buffer.from('world'));
  readable.push(null);
  readable.setEncoding('utf8');
  console.log(readable.readableLength, readable.readableFlowing);
  await new Promise<void>((resolve) => {
    readable.once('readable', () => {
      console.log(readable.read(3), readable.read(), readable.read());
      readable.once('close', resolve);
    });
  });
}

async function flowing(): Promise<void> {
  let next = 0;
  const readable = new Readable({
    highWaterMark: 4,
    read() {
      this.push(next < 5 ? `<${next++}>` : null);
    },
  });
  const seen: string[] = [];
  readable.on('data', (chunk) => {
    seen.push(String(chunk));
    if (seen.length === 2) {
      readable.pause();
      seen.push('paused');
      setTimeout(() => readable.resume(), 1);
    }
  });
  await new Promise((resolve) => readable.on('end', resolve));
  console.log(seen, readable.isPaused());
}

async function writing(): Promise<void> {
  const collector = new Collector({ highWaterMark: 5 });
  const events: string[] = [];
  for (const name of ['drain', 'finish', 'close', 'prefinish'] as const) {
    collector.on(name, () => events.push(name));
  }
  console.log(collector.write('abc'), collector.write('def'), collector.writableLength, collector.writableNeedDrain);
  collector.once('drain', () => {
    collector.cork();
    collector.write('g', () => events.push('written'));
    collector.uncork();
    collector.end('last', () => events.push('ended'));
  });
  await new Promise((resolve) => collector.once('close', resolve));
  console.log(collector.chunks, events, collector.writableFinished);
  collector.on('error', (error: NodeJS.ErrnoException) => console.log(error.code, error.message));
  collector.write('late', (error) => console.log('callback', (error as NodeJS.ErrnoException).code));
  await new Promise((resolve) => setImmediate(resolve));
}

async function piping(): Promise<void> {
  const collector = new Collector();
  await pipelined(Readable.from(['one ', 'two']), upper(), collector);
  console.log(collector.chunks.join('|'));

  const failing = new Transform({
    transform(_chunk, _encoding, done) {
      done(new Error('no thanks'));
    },
  });
  const target = new PassThrough();
  await new Promise<void>((resolve) => {
    pipeline(Readable.from(['x']), failing, target, (error) => {
      console.log(error?.message, failing.destroyed, target.destroyed);
      resolve();
    });
  });

  const source = new PassThrough();
  const sink = new Collector();
  source.pipe(sink).on('unpipe', () => console.log('unpiped'));
  source.write('p');
  source.end('q');
  await new Promise((resolve) => finished(sink, resolve));
  console.log(sink.chunks);

  const generated: string[] = [];
  await pipelined(
    async function* () {
      yield 'g1';
      yield 'g2';
    },
    async function* (chunks: AsyncIterable<Buffer>) {
      for await (const chunk of chunks) yield `[${chunk}]`;
    },
    async (chunks: AsyncIterable<string>) => {
      for await (const chunk of chunks) generated.push(String(chunk));
    },
  );
  console.log(generated);
}

async function failing(): Promise<void> {
  const readable = new Readable({ read() {} });
  readable.on('error', (error) => console.log('error', error.message));
  readable.on('close', () => console.log('closed', readable.errored?.message));
  readable.destroy(new Error('gone'));
  await new Promise<void>((resolve) => finished(readable, (error) => resolve(console.log('finished', error?.message))));
  const cut = new PassThrough();
  setImmediate(() => cut.destroy());
  await new Promise<void>((resolve) => {
    finished(cut, (error) => resolve(console.log((error as NodeJS.ErrnoException).code, error?.message)));
  });
  try {
    for await (const chunk of new Readable({ read() { this.destroy(new Error('mid')); } })) console.log(chunk);
  } catch (error) {
    console.log((error as Error).message);
  }
  try {
    new Writable().write(5 as never);
  } catch (error) {
    console.log((error as NodeJS.ErrnoException).code, (error as Error).message);
  }
}

async function duplex(): Promise<void> {
  const echo = new Duplex({
    objectMode: true,
    read() {},
    write(chunk, _encoding, done) {
      this.push({ got: chunk });
      done();
    },
    final(done) {
      this.push(null);
      done();
    },
  });
  echo.write(1);
  echo.end({ two: 2 });
  console.log(await echo.toArray());
}

async function operators(): Promise<void> {
  const numbers = () => Readable.from([1, 2, 3, 4]);
  const slow = async (n: number) => {
    await new Promise((resolve) => setTimeout(resolve, 5 - n));
    return n * 10;
  };
  console.log(await numbers().filter((n) => n % 2 === 0).map((n) => n * 10).toArray());
  console.log(await numbers().map(slow, { concurrency: 4 }).toArray(), await numbers().drop(1).take(2).toArray());
  console.log(await numbers().flatMap((n) => [n, n]).toArray(), await numbers().reduce((a, b) => a + b));
  console.log(await numbers().some((n) => n > 3), await numbers().every((n) => n > 3), await numbers().find((n) => n > 2));
  await numbers().forEach((n) => console.log('each', n));
  for (const wrong of [() => numbers().take(-1), () => numbers().map(5 as never), () => numbers().map(slow, { concurrency: 0 })]) {
    try {
      wrong();
    } catch (error) {
      console.log((error as Error).message);
    }
  }
  await Readable.from([]).reduce((a: number, b: number) => a + b).catch((error) => console.log(error.message));
  await numbers().map(() => { throw new Error('in map'); }).toArray().catch((error) => console.log(error.message));
}

export async function main(): Promise<void> {
  await reading();
  await flowing();
  await writing();
  await piping();
  await failing();
  await duplex();
  await operators();
}

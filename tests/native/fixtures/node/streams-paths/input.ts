import { Duplex, PassThrough, Readable, Transform, Writable } from 'node:stream';

// The paths through streams that are in Rust: buffering, corking, errors, encodings, and states
// that a program looks at and changes.
type State = Record<string, any>;
const stateOf = (stream: object): { r: State; w: State } => {
  const own = stream as unknown as { _readableState: State; _writableState: State };
  return { r: own._readableState, w: own._writableState };
};
const later = () => new Promise((resolve) => setImmediate(resolve));

async function reading(): Promise<void> {
  const stream = new Readable({ read() {}, highWaterMark: 4 });
  stream.push('ab');
  stream.push('cde');
  const { r } = stateOf(stream);
  console.log(r.length, r.buffer.length, r.flowing, r.pipes.length, r.awaitDrainWriters);
  console.log(String(stream.read(3)), r.length, String(stream.read(9)), String(stream.read()));
  r.errored = 'mine';
  console.log(r.errored);
  r.errored = null;
  stream.setEncoding('utf8');
  stream.push(Buffer.from([0xe2, 0x82]));
  stream.push(Buffer.from([0xac]));
  console.log(stream.read());
  stream.push(null);
  stream.on('end', () => console.log('end'));
  stream.resume();
  await later();
  console.log(stream.readableEnded, stream.destroyed);
}

async function writing(): Promise<void> {
  const order: string[] = [];
  const stream = new Writable({
    highWaterMark: 3,
    write(chunk, _encoding, callback) {
      order.push(`one ${chunk}`);
      setImmediate(callback);
    },
    writev(chunks, callback) {
      const { allBuffers } = chunks as unknown as { allBuffers: boolean };
      order.push(`many ${chunks.map((it) => it.chunk)} ${allBuffers}`);
      callback();
    },
  });
  console.log(stream.write('ab', () => order.push('1')), stream.write('cd', () => order.push('2')));
  const { w } = stateOf(stream);
  console.log(stream.writableLength, w.pendingcb, stream.writableNeedDrain);
  for (const name of ['drain', 'finish', 'close']) stream.on(name, () => order.push(name));
  stream.end('ef', () => order.push('ended'));
  for (let i = 0; i < 3; i++) await later();
  console.log(order.join());
  stream.on('error', (error: NodeJS.ErrnoException) => console.log('error', error.code));
  stream.write('x', (error) => console.log((error as NodeJS.ErrnoException).code));
  await later();
}

async function failing(): Promise<void> {
  const twice = new Writable({
    write(_chunk, _encoding, callback) {
      callback();
      callback();
    },
  });
  twice.on('error', (error: NodeJS.ErrnoException) => console.log(error.code));
  twice.write('x');
  await later();
  const bad = new Writable({ write: (_chunk, _encoding, callback) => callback(new Error('bad')) });
  bad.on('error', (error) => console.log(error.message)).on('close', () => console.log('closed'));
  bad.write('a', (error) => console.log('a', error?.message));
  bad.write('b', (error) => console.log('b', error?.message));
  bad.end((error?: Error) => console.log('end', error?.message));
  await later();
  const wrong = [
    () => new Readable({ highWaterMark: -1 }),
    () => new Duplex({ readableHighWaterMark: 1.5 }),
    () => new Writable().write(null),
    () => new Writable().write(5),
    () => new PassThrough().write('a', 'zz' as BufferEncoding),
  ];
  for (const make of wrong) {
    try {
      make();
    } catch (error) {
      console.log((error as NodeJS.ErrnoException).code, (error as Error).message);
    }
  }
}

async function transforming(): Promise<void> {
  const stream = new Transform({
    readableHighWaterMark: 1,
    transform: (chunk, _encoding, callback) => callback(null, String(chunk).toUpperCase()),
    flush: (callback) => callback(null, '!'),
  });
  for (const chunk of 'abc') stream.write(chunk);
  stream.end();
  const all: string[] = [];
  for await (const chunk of stream) all.push(String(chunk));
  console.log(all.join(' '));
}

/** Its own methods are the ones that streams call. */
class Patched extends Writable {
  override emit(name: string | symbol, ...rest: unknown[]): boolean {
    console.log('emit', String(name));
    return super.emit(name as string, ...rest);
  }
  override _write(_chunk: unknown, _encoding: string, callback: () => void): void {
    process.nextTick(callback);
  }
}

export async function main(): Promise<void> {
  await reading();
  await writing();
  await failing();
  await transforming();
  const patched = new Patched();
  patched.end('q');
  await later();
  await later();
}

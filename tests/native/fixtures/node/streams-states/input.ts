import { EventEmitter } from 'node:events';
import { Duplex, finished, getDefaultHighWaterMark, PassThrough, Readable, setDefaultHighWaterMark, Writable } from 'node:stream';

// What `node:stream` keeps of a stream is an instance of classes of its own, which programs get to
// see as objects, and which have the names of these.
class ReadableState {
  constructor(public length: string) {}
}
class WritableState {
  ended = 'not really';
}

const states = (stream: object) =>
  stream as unknown as { _readableState: Record<string, unknown>; _writableState: Record<string, unknown> };

function names(): void {
  const [readable, writable] = [new ReadableState('long'), new WritableState()];
  console.log(readable.length, writable.ended, readable, writable);
}

async function seen(): Promise<void> {
  const stream = new PassThrough({ highWaterMark: 4 });
  const { _readableState: r, _writableState: w } = states(stream);
  console.log(r === states(stream)._readableState, typeof r, r === (w as unknown));
  console.log(r.highWaterMark, r.length, r.flowing, r.ended, w.highWaterMark, w.length, w.ending, w.corked);
  stream.cork();
  stream.cork();
  console.log(stream.write('abc'), stream.write('de'), w.length, w.corked, w.needDrain, r.length);
  stream.uncork();
  stream.uncork();
  await new Promise((resolve) => setImmediate(resolve));
  console.log(w.length, w.corked, r.length, stream.readableLength, stream.writableLength);
  for (const name of ['objectMode', 'destroyed', 'errored', 'endEmitted']) console.log(name, r[name]);
  stream.end();
  console.log(String(stream.read()), w.ended, r.length);
}

async function changed(): Promise<void> {
  const stream = new Readable({ read() {} });
  const state = states(stream)._readableState;
  // Some packages do this to have more in the buffer.
  state.highWaterMark = 2;
  console.log(stream.push('a'), stream.push('b'), stream.push('c'), stream.readableHighWaterMark);
  state.mine = 'extra';
  console.log(state.mine, 'mine' in state);
  stream.on('data', (chunk) => console.log('data', String(chunk)));
  await new Promise((resolve) => setImmediate(resolve));
  console.log(stream.readableFlowing, state.flowing);
  stream.destroy(new Error('enough'));
  stream.on('error', (error) => console.log(error.message, state.errored === error, state.destroyed));
  await new Promise((resolve) => stream.on('close', resolve));
  console.log(state.closed, stream.closed, stream.errored === state.errored);
}

function waiting(): Promise<void> {
  return new Promise((resolve) => {
    const order: string[] = [];
    const sink = new Writable({
      write(_chunk, _encoding, callback) {
        setImmediate(callback);
      },
    });
    finished(sink, (error) => {
      console.log(order, error);
      resolve();
    });
    sink.write('1', () => order.push('written'));
    sink.end('2', () => order.push('ended'));
    sink.end(() => order.push('ended again'));
  });
}

function halves(): void {
  const half = new Duplex({ readable: false, write: (_chunk, _encoding, callback) => callback() });
  console.log(half.readable, half.writable, half.readableEnded, half.destroyed);
  half.writable = false;
  console.log(half.writable);
}

/** A stream of another library, whose state is an ordinary object. */
class Foreign extends EventEmitter {
  _writableState = { errorEmitted: false, destroyed: false, autoDestroy: false, errored: null };
  write(): boolean {
    this.emit('error', new Error('foreign'));
    return true;
  }
  end(): void {}
}

function foreign(): void {
  const target = new Foreign();
  try {
    const source = new Readable({ read() {} });
    source.pipe(target as unknown as Writable);
    source.on('pause', () => console.log('paused'));
    source.emit('data', 'x');
  } catch (error) {
    console.log((error as Error).message);
  }
  console.log(target._writableState.errorEmitted, (target._writableState.errored as Error | null)?.message);
}

function marks(): void {
  for (const value of ['1', 1.5, -1] as number[]) {
    try {
      setDefaultHighWaterMark(false, value);
    } catch (error) {
      console.log((error as Error).message);
    }
  }
  const before = getDefaultHighWaterMark(true);
  setDefaultHighWaterMark(true, 3);
  console.log(new Readable({ objectMode: true }).readableHighWaterMark);
  setDefaultHighWaterMark(true, before);
}

export async function main(): Promise<void> {
  names();
  await seen();
  await changed();
  await waiting();
  halves();
  foreign();
  marks();
}

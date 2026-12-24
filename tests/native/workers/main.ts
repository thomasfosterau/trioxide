// Starts workers in the ways that a program can name their module, and talks to them.
import { once } from 'node:events';
import { createSecretKey, generateKeyPairSync } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createHistogram } from 'node:perf_hooks';
import {
  BroadcastChannel, MessageChannel, SHARE_ENV, Worker, getEnvironmentData, isMainThread, isMarkedAsUntransferable,
  markAsUncloneable, markAsUntransferable, moveMessagePortToContext, parentPort, postMessageToThread,
  receiveMessageOnPort, resourceLimits, setEnvironmentData, threadId, threadName, workerData,
} from 'node:worker_threads';
import type { WorkerOptions } from 'node:worker_threads';
import { add } from './shared.js';

const file = new URL('./worker.js', import.meta.url);

/** The code that a worker ends with. (`once` would reject for its errors.) */
const ended = (worker: Worker) => new Promise<number>((done) => worker.once('exit', done));

/** Runs a worker for one scenario to its end, and prints what it hears of it. */
async function run(kind: string, data: object = {}, options: WorkerOptions = {}, use?: (worker: Worker) => void) {
  const worker = new Worker(file, { ...options, workerData: { kind, ...data } });
  worker.on('message', (value) => console.log(kind, 'message', value));
  worker.on('messageerror', (value) => console.log(kind, 'messageerror', value.name));
  worker.on('error', (error) => {
    console.log(kind, 'error', error?.name, error?.message, error?.code, error instanceof RangeError, error?.cause?.message);
    if (error?.extra) console.log(Object.keys(error), error.extra);
  });
  const exit = ended(worker);
  use?.(worker);
  console.log(kind, 'exit', await exit);
  return worker;
}

function attempt(name: string, action: () => unknown) {
  try {
    console.log(name, action());
  } catch (error: any) {
    console.log(name, error.name, error.code, error.message);
  }
}

async function values() {
  const port = await run('values', { list: [1, , 3], since: new Date(5) }, { name: ' first ', argv: ['a', 5], env: { A: 1 } as any });
  console.log(port.threadId, port.threadName, port.resourceLimits, await port.terminate(), port.postMessage(1));
  const self: any = { map: new Map<unknown, unknown>([[1, new Set(['a', 2n])]]), error: new TypeError('no', { cause: 1 }) };
  self.self = self;
  self.views = [new Uint8Array([1, 2, 3]).subarray(1), new DataView(new ArrayBuffer(3), 1), new Float64Array([0.5])];
  self.boxes = [new String('é漢'), new Number(1), new Boolean(false), Object(3n)];
  self.rest = [/a+/gi, null, undefined, NaN, -0, 'x'.repeat(40), new DOMException('gone', 'AbortError'), [, 1]];
  await run('echo', {}, {}, (worker) => {
    worker.postMessage(self);
    const bytes = new ArrayBuffer(8, { maxByteLength: 16 });
    worker.postMessage(bytes, [bytes]);
    console.log(bytes.byteLength, bytes.detached);
    attempt('symbol', () => worker.postMessage(Symbol('s')));
    worker.postMessage('end');
  });
}

async function memory() {
  const numbers = new Int32Array(new SharedArrayBuffer(16));
  const add = [1, 2, 3, 4].map(() => new Worker(file, { workerData: { kind: 'add', numbers } }));
  await Promise.all(add.map(ended));
  console.log('sum', numbers[0]);

  const wake = ended(new Worker(file, { workerData: { kind: 'wake', numbers } }));
  console.log(Atomics.wait(numbers, 1, 0), Atomics.wait(numbers, 1, 0, 5), Atomics.wait(numbers, 1, 1));
  const later = Atomics.waitAsync(numbers, 2, 0);
  Atomics.store(numbers, 3, 1);
  console.log(later.async, await later.value, numbers[2]);
  await wake;

  const growable = new SharedArrayBuffer(4, { maxByteLength: 8 });
  await run('grow', { growable });
  console.log(growable.byteLength, new Uint8Array(growable));
  console.log(new Uint8Array(structuredClone(growable)), structuredClone(growable) === growable);
}

async function ports() {
  const first = new MessageChannel();
  first.port1.postMessage('early');
  const closed = once(first.port1, 'close');
  // Which thread is first to say something isn't fixed.
  const heard: unknown[] = [];
  first.port1.on('message', (value) => {
    heard.push(`main got ${value}`);
    first.port1.postMessage('bye');
  });
  const other = new Worker(file, { workerData: { kind: 'port', port: first.port2 }, transferList: [first.port2] });
  other.on('message', (value) => heard.push(value));
  await Promise.all([ended(other), closed]);
  console.log(heard.sort());

  // Two workers with a channel of their own.
  const second = new MessageChannel();
  const log: string[] = [];
  const hear = (worker: Worker) => worker.on('message', (value) => log.push(value));
  await Promise.all([
    ended(hear(new Worker(file, { workerData: { kind: 'peer', port: second.port1, isFirst: true }, transferList: [second.port1] }))),
    ended(hear(new Worker(file, { workerData: { kind: 'peer', port: second.port2 }, transferList: [second.port2] }))),
  ]);
  console.log(log.sort());

  // A port that goes to a worker and comes back, both with messages waiting.
  const third = new MessageChannel();
  third.port2.postMessage('waited');
  const worker = new Worker(file, { workerData: { kind: 'return' } });
  const exit = ended(worker);
  worker.postMessage({ port: third.port1 }, [third.port1]);
  const [{ port }] = await once(worker, 'message');
  console.log(receiveMessageOnPort(port), receiveMessageOnPort(port));
  port.on('message', (value: string) => {
    console.log('returned', value);
    third.port2.close();
  });
  const end = once(port, 'close');
  third.port2.postMessage('round');
  await Promise.all([end, exit]);

  // One whose thread ends.
  const fourth = new MessageChannel();
  const lost = once(fourth.port1, 'close');
  await run('nothing', { port: fourth.port2 }, { transferList: [fourth.port2] });
  await lost;
}

async function read(stream: ReadableStream) {
  const all: unknown[] = [];
  for await (const chunk of stream) all.push(chunk);
  return all;
}

async function streams() {
  const start = (kind: string, data: object, transferList: any[]) =>
    new Worker(file, { workerData: { kind, ...data }, transferList });
  // One goes to the worker, which writes all of it to the other.
  const numbers = ReadableStream.from([1, 2, { three: 3 }]);
  const pipe = new TransformStream();
  const piping = ended(start('pipe', { from: numbers, to: pipe.writable }, [numbers, pipe.writable]));
  console.log(numbers.locked, pipe.writable.locked, await read(pipe.readable), await piping);

  const upper = start('transform', {}, []);
  const [transform] = await once(upper, 'message');
  const result = read(transform.readable);
  const writer = transform.writable.getWriter();
  await writer.write('some');
  await writer.write('text');
  await writer.close();
  console.log(transform instanceof TransformStream, await result);
  upper.postMessage('end');
  await ended(upper);

  // Streams that ended before they left.
  const { port1, port2 } = new MessageChannel();
  const closed = new ReadableStream({ start: (controller) => controller.close() });
  const failed = new ReadableStream({ start: (controller) => controller.error(new RangeError('early')) });
  port1.postMessage([closed, failed], [closed, failed] as any);
  await new Promise((done) => setTimeout(done, 20));
  await run('ended', { port: port2 }, { transferList: [port2] });
}

async function objects() {
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  const secret = createSecretKey(Buffer.from('secret'));
  const algorithm = { name: 'HMAC', hash: 'SHA-256' };
  const cryptoKey = await crypto.subtle.importKey('raw', Buffer.from('key'), algorithm, true, ['sign', 'verify']);
  const histogram = createHistogram();
  histogram.record(5);
  const blob = new Blob(['some ', new Uint8Array([98, 108, 111, 98])], { type: 'text/plain' });
  const parts = { blob, file: new File([blob], 'name'), slice: blob.slice(2, 6) };
  await run('objects', { ...parts, histogram, privateKey, publicKey, secret, cryptoKey });
  console.log(await blob.text(), histogram.count, histogram.max, secret.export().toString());
}

async function broadcast() {
  const channel = new BroadcastChannel('chat');
  const seen: unknown[] = [];
  const workers = [0, 1].map((index) => ended(new Worker(file, { workerData: { kind: 'broadcast', index } })));
  await new Promise<void>((done) => {
    channel.onmessage = ({ data }: any) => {
      seen.push(data);
      if (seen.length === 2) channel.postMessage('all');
      if (seen.length === 4) done();
    };
  });
  console.log(seen.sort());
  channel.close();
  await Promise.all(workers);
}

async function endings() {
  await run('nested');
  await run('exit');
  await run('exitCode');
  await run('throw');
  await run('throwClass');
  await run('throwValue');
  await run('reject');
  await run('rejectValue');
  const missing = new Worker('./nothing.js');
  missing.on('error', (error: any) => console.log(error.name, error.code));
  console.log('missing', await ended(missing));

  const waiting = new Worker(file, { workerData: { kind: 'wait' } });
  await once(waiting, 'online');
  console.log(waiting.performance.eventLoopUtilization().active >= 0);
  waiting.postMessage('hey');
  console.log(await once(waiting, 'message'));
  await new Promise((done) => setTimeout(done, 50));
  const load = waiting.performance.eventLoopUtilization();
  console.log(load.idle > 20, load.active > 0, load.utilization < 1);
  await new Promise((done) => setTimeout(done, 20));
  const since = waiting.performance.eventLoopUtilization(load);
  console.log(since.idle > 10, waiting.performance.eventLoopUtilization(load, load));
  console.log(await waiting.terminate(), waiting.threadId, waiting.performance.eventLoopUtilization());
  // Blocked for good, unless something ends it.
  const blocked = new Worker(file, { workerData: { kind: 'block' } });
  await once(blocked, 'message');
  console.log(await blocked.terminate());

  const printing = new Worker(file, { workerData: { kind: 'print' }, stdout: true });
  let text = '';
  printing.stdout.setEncoding('utf8').on('data', (part) => (text += part));
  await ended(printing);
  console.log({ text });
  await run('print');
}

async function rest() {
  console.log(isMainThread, threadId, threadName, workerData, parentPort, resourceLimits, SHARE_ENV);
  attempt('name', () => new Worker('worker.js'));
  attempt('number', () => new Worker(5 as any));
  attempt('env', () => new Worker(file, { env: 5 as any }));
  attempt('argv', () => new Worker(file, { argv: 5 as any }));
  attempt('execArgv', () => new Worker(file, { execArgv: 5 as any }));
  attempt('name option', () => new Worker(file, { name: 5 as any }));
  attempt('scheme', () => new Worker(new URL('http://a/b')));
  attempt('class', () => (Worker as any)('./worker.js'));
  attempt('clone', () => new Worker(file, { workerData: Symbol('s') }));
  attempt('receive', () => receiveMessageOnPort({} as any));
  attempt('move', () => moveMessagePortToContext({} as any, {}));
  attempt('move', () => moveMessagePortToContext(new MessageChannel().port1, {}));
  const buffer = new ArrayBuffer(4);
  markAsUntransferable(buffer);
  attempt('transfer', () => structuredClone(buffer, { transfer: [buffer] }));
  attempt('marked', () => isMarkedAsUntransferable(buffer));
  const object = { a: 1 };
  attempt('mark', () => markAsUncloneable(object));
  attempt('clone', () => structuredClone({ object }));
  for (const thread of [0, 500]) {
    await postMessageToThread(thread, 1).catch((error) => console.log(error.name, error.code, error.message));
  }
  setEnvironmentData('key', { value: 1 });
  await run('environment');
  setEnvironmentData('key', undefined);
  console.log(getEnvironmentData('key'));
}

/** Prints by how many megabytes the program grows when many workers come and go. */
async function many() {
  const size = () => Number(/VmRSS:\s+(\d+)/.exec(readFileSync('/proc/self/status', 'utf8'))![1]) / 1024;
  const start = async () => {
    for (let i = 0; i < 100; i++) await ended(new Worker(file, { workerData: { kind: 'nothing' } }));
  };
  await start();
  const before = size();
  await start();
  console.log(Math.round(size() - before));
}

if (process.argv[2] === 'many') {
  await many();
} else if (isMainThread) {
  console.log(add(1, 2));
  for (const part of [values, memory, ports, streams, objects, broadcast, endings, rest]) await part();
  // One that nothing waits for doesn't keep the program running.
  new Worker(file, { workerData: { kind: 'wait' } }).unref();
  // A module can run itself.
  new Worker(new URL(import.meta.url), { workerData: 'self' });
} else {
  console.log('itself', workerData, import.meta.url === new URL(process.argv[1]!, 'file://').href);
}

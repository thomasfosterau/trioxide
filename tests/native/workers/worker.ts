// What a worker of main.ts does, by the `kind` in its data.
import {
  BroadcastChannel, Worker, getEnvironmentData, isMainThread, parentPort, receiveMessageOnPort, threadId, threadName,
  workerData,
} from 'node:worker_threads';
import { sign, verify } from 'node:crypto';
import { add } from './shared.js';

class OwnError extends RangeError {
  extra = { list: [1] };
  action() {}
}

const port = parentPort!;
const { numbers } = workerData;

const kinds: Record<string, () => unknown> = {
  values() {
    console.log(isMainThread, threadId > 0, threadName, process.argv.length, process.argv.slice(2), process.env.A);
    console.log(workerData, add(1, 1), port.hasRef());
  },
  echo() {
    port.on('message', (value) => {
      if (value === 'end') port.close();
      else if (value instanceof ArrayBuffer) port.postMessage([value.byteLength, value.maxByteLength]);
      else port.postMessage([value, value.self === value, value.error instanceof TypeError, value.error.cause]);
    });
  },
  add() {
    for (let i = 0; i < 20_000; i++) Atomics.add(numbers, 0, 1);
  },
  wake() {
    // The main thread may not wait yet.
    while (Atomics.notify(numbers, 1) === 0);
    while (Atomics.load(numbers, 3) === 0) Atomics.wait(numbers, 3, 0, 10);
    Atomics.store(numbers, 2, 7);
    Atomics.notify(numbers, 2);
  },
  grow() {
    workerData.growable.grow(8);
    new Uint8Array(workerData.growable)[6] = 9;
  },
  port() {
    const own = workerData.port;
    port.postMessage(`waiting ${receiveMessageOnPort(own)!.message}`);
    own.on('message', (value: string) => {
      port.postMessage(`worker got ${value}`);
      own.close();
    });
    own.postMessage('hello');
  },
  peer() {
    const own = workerData.port;
    own.on('message', (value: number) => {
      port.postMessage(`${workerData.isFirst ? 'first' : 'second'} ${value}`);
      if (value < 4) own.postMessage(value + 1);
      else own.close();
    });
    if (workerData.isFirst) own.postMessage(1);
  },
  return() {
    port.once('message', (value) => port.postMessage(value, [value.port]));
  },
  async pipe() {
    await workerData.from.pipeTo(workerData.to);
  },
  transform() {
    const stream = new TransformStream({ transform: (chunk, controller) => controller.enqueue(chunk.toUpperCase()) });
    port.postMessage(stream, [stream] as any);
    // The stream alone doesn't keep the thread running.
    port.once('message', () => {});
  },
  async ended() {
    const [closed, failed] = receiveMessageOnPort(workerData.port)!.message;
    console.log(await closed.getReader().read());
    await failed.getReader().read().catch((error: Error) => console.log(error.name, error.message));
  },
  async objects() {
    const { blob, file, slice, histogram, privateKey, publicKey, secret, cryptoKey } = workerData;
    console.log(blob, await blob.text(), file instanceof File, await file.text(), await slice.text());
    console.log(histogram.count, histogram.max);
    histogram.record(100);
    console.log(verify(null, Buffer.from('a'), publicKey, sign(null, Buffer.from('a'), privateKey)));
    console.log(privateKey.type, privateKey.asymmetricKeyType, secret.export().toString(), secret.equals(secret));
    console.log(cryptoKey, Buffer.from(await crypto.subtle.sign('HMAC', cryptoKey, Buffer.from('a'))).toString('hex'));
  },
  nothing() {},
  broadcast() {
    const channel = new BroadcastChannel('chat');
    channel.onmessage = ({ data }: any) => {
      if (data !== 'all') return;
      channel.postMessage(`got ${workerData.index}`);
      channel.close();
    };
    channel.postMessage(`hi ${workerData.index}`);
  },
  nested() {
    const worker = new Worker(new URL(import.meta.url), { workerData: { kind: 'child' } });
    worker.on('message', (value) => port.postMessage(value + 1));
  },
  child: () => port.postMessage(1),
  exit() {
    port.postMessage('before');
    setImmediate(() => process.exit(9));
    setTimeout(() => port.postMessage('never'), 60_000);
  },
  exitCode() {
    process.exitCode = 4;
  },
  throw() {
    throw new RangeError('thrown', { cause: new Error('why') });
  },
  throwClass() {
    throw new OwnError('own');
  },
  throwValue() {
    throw { name: 'object' };
  },
  reject: () => void Promise.reject(new SyntaxError('no')),
  rejectValue: () => void Promise.reject(5),
  wait: () => port.on('message', (value) => port.postMessage([value])),
  block() {
    port.postMessage('blocking');
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0);
  },
  print() {
    console.log('one');
    process.stdout.write('two\n');
  },
  environment: () => console.log(getEnvironmentData('key')),
};
kinds[workerData.kind]!();

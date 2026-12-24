// MessageChannel, MessagePort, BroadcastChannel and navigator.

const show = (...values: unknown[]): void => console.log(...values);
const pause = (time = 20): Promise<void> => new Promise((resolve) => setTimeout(resolve, time));

function attempt(name: string, run: () => unknown): void {
  try {
    show(name, run());
  } catch (error: any) {
    show(name, 'threw', error.name, error.code, error.message);
  }
}

const call = (value: unknown): any => value as any;

async function order(): Promise<void> {
  const { port1, port2 }: any = new MessageChannel();
  port2.on('message', function (this: unknown, value: unknown) {
    show('on', value, this === port2);
    queueMicrotask(() => show('microtask', value));
  });
  port2.addEventListener('message', (event: MessageEvent) => {
    show(event.constructor.name, event.type, event.data, event.ports, event.origin, event.lastEventId, event.source);
    show(event.target === port2, event.currentTarget === port2, event.bubbles, event.cancelable, event.isTrusted);
  });
  port2.onmessage = (event: MessageEvent) => show('handler', event.data);
  show(port1.eventNames(), port2.eventNames(), port2.listenerCount('message'), port1.hasRef(), port2.hasRef());
  show(port1.postMessage(undefined), port1.postMessage({ list: [1, new Date(0)] }));
  setImmediate(() => show('immediate'));
  process.nextTick(() => show('tick'));
  await pause();

  port1.on('close', (event: Event) => show('port1 closed', event.constructor.name));
  port2.addEventListener('close', (event: Event) => show('port2 closed', event.type, event.isTrusted));
  show(port1.close(() => show('callback')), port1.hasRef(), port1.postMessage(1), port2.postMessage(1));
  setImmediate(() => show('immediate after close'));
  await pause();
  show(port2.hasRef(), port2.postMessage(1), port2.close(), port2.start());
}

async function emitters(): Promise<void> {
  const { port1, port2 }: any = new MessageChannel();
  show(port1.on('own', (value: unknown) => show('own', value)) === port1, port1.emit('none', 1), port1.emit('own', 2));
  port1.addEventListener('own', (event: CustomEvent) => show(event.constructor.name, event.detail));
  port1.emit('own', 3);
  port1.once('once', (value: unknown) => show(value instanceof Event));
  show(port1.dispatchEvent(new Event('once')), port1.listenerCount('once'));
  attempt('type', () => port1.emit(5));
  attempt('most', () => port1.setMaxListeners(-1));
  show(port1.setMaxListeners(3), port1.getMaxListeners(), port2.getMaxListeners());
  const twice = (value: unknown): void => show('twice', value);
  port1.on('again', twice).addListener('again', twice);
  show(port1.emit('again', 1), port1.off('again', twice) === port1, port1.emit('again', 2));
  show(port1.removeAllListeners('own') === port1, port1.listenerCount('own'), port1.removeAllListeners().eventNames());
  port1.emit('message', 'nobody listens');
  port1.once('message', (value: unknown) => show('once', value));
  port1.onmessage = null;
  port1.close();
  await pause();
}

/** What waits in a closed or stopped port. */
async function queues(): Promise<void> {
  const { port1, port2 }: any = new MessageChannel();
  port1.postMessage('first');
  port1.postMessage('second');
  port1.close();
  await pause();
  port2.on('close', () => show('closed after its messages'));
  port2.on('message', (value: unknown) => show('late', value));
  await pause();

  const other: any = new MessageChannel();
  for (const value of [1, 2, 3]) other.port1.postMessage(value);
  other.port2.once('message', (value: unknown) => show('stops after', value));
  await pause();
  other.port2.on('message', (value: unknown) => {
    show('then', value);
    if (value === 2) other.port2.close();
  });
  await pause();

  // Two ports that always answer each other leave time for the rest.
  const busy: any = new MessageChannel();
  let count = 0;
  busy.port1.onmessage = () => busy.port1.postMessage(1);
  busy.port2.onmessage = () => {
    count++;
    busy.port2.postMessage(1);
  };
  busy.port1.postMessage(1);
  await new Promise((resolve) => setImmediate(resolve));
  show(count < 10);
  busy.port1.close();
  await pause();
}

async function transfer(): Promise<void> {
  const outer: any = new MessageChannel();
  const inner: any = new MessageChannel();
  inner.port1.postMessage('before');
  inner.port2.on('close', () => show('the old port closed'));
  outer.port1.postMessage({ port: inner.port2 }, [inner.port2]);
  inner.port1.postMessage('after');
  outer.port2.onmessage = ({ data, ports }: MessageEvent) => {
    show(data.port === ports[0], ports.length, data.port === inner.port2);
    data.port.onmessage = (event: MessageEvent) => {
      show('through', event.data);
      data.port.postMessage('answer');
    };
  };
  inner.port1.on('message', (value: unknown) => {
    show(value);
    inner.port1.close();
    outer.port1.close();
  });
  await pause();
  show(inner.port2.hasRef(), inner.port2.postMessage(1));

  const { port1, port2 }: any = new MessageChannel();
  const bytes = new Uint8Array([1, 2, 3]);
  port2.once('message', (value: unknown) => show(value));
  port1.postMessage(bytes, { transfer: [bytes.buffer] });
  show(bytes.length);
  await pause();

  const cloned: any = structuredClone({ port: port2 }, { transfer: [port2] });
  cloned.port.once('message', (value: unknown) => show('to the clone', value));
  port1.postMessage('hello');
  await pause();
  attempt('detached', () => port1.postMessage(1, [port2]));
  attempt('itself', () => port1.postMessage(1, [port1]));
  attempt('twice', () => port1.postMessage(1, [cloned.port, cloned.port]));
  attempt('not listed', () => port1.postMessage(cloned.port));
  attempt('not listed', () => structuredClone(cloned));
  const event = new MessageEvent('message', { ports: [port1], source: port1 });
  show(event.ports[0] === port1, event.source === port1);
  port1.close();
}

function errors(): void {
  const { port1 }: any = new MessageChannel();
  attempt('nothing', () => port1.postMessage());
  attempt('null', () => port1.postMessage(1, null));
  attempt('number', () => port1.postMessage(1, 5));
  attempt('string', () => port1.postMessage(1, 'ab'));
  attempt('transfer', () => port1.postMessage(1, { transfer: 5 }));
  attempt('null transfer', () => port1.postMessage(1, { transfer: null }));
  attempt('no transfer', () => port1.postMessage(1, { transfer: undefined }));
  attempt('objects', () => port1.postMessage(1, [{}]));
  attempt('numbers', () => port1.postMessage(1, [1]));
  attempt('symbol', () => port1.postMessage(Symbol('own')));
  attempt('channel', () => call(MessageChannel)());
  attempt('new port', () => new MessagePort());
  attempt('port', () => call(MessagePort)());
  const prototype: any = MessagePort.prototype;
  for (const name of ['postMessage', 'start', 'close', 'ref', 'unref', 'hasRef']) {
    attempt(name, () => prototype[name].call({}, 1));
  }
  attempt('onmessage', () => prototype.onmessage);
}

function shapes(): void {
  const describe = (object: object): void => {
    for (const [name, own] of Object.entries(Object.getOwnPropertyDescriptors(object)).sort()) {
      show(name, typeof own.value, own.get?.name, own.set?.name, own.writable, own.enumerable, own.configurable);
    }
  };
  describe(MessagePort.prototype);
  describe(Object.getPrototypeOf(MessagePort.prototype));
  describe(BroadcastChannel.prototype);
  describe(Navigator.prototype);
  const { port1 } = new MessageChannel();
  show(Object.keys(new MessageChannel()), String(port1), String(new MessageChannel()));
  show(MessagePort.length, MessagePort.name, MessageChannel.length, MessageChannel.name, BroadcastChannel.length);
  show(port1 instanceof MessagePort, port1 instanceof EventTarget, port1.constructor === MessagePort);
  show(Object.getPrototypeOf(MessagePort).name, Object.getPrototypeOf(Object.getPrototypeOf(MessagePort)) === EventTarget);
}

async function broadcast(): Promise<void> {
  const first: any = new BroadcastChannel('news');
  const second: any = new BroadcastChannel('news');
  const third = new BroadcastChannel('news');
  const other = new BroadcastChannel('other');
  show(first, first.name, first.onmessage, String(first));
  first.onmessage = other.onmessage = () => show('never');
  let received: unknown;
  second.onmessage = (event: MessageEvent) => {
    show(event.constructor.name, event.data, event.ports, event.target === second);
    received = event.data;
  };
  third.addEventListener('message', (event) => show('third', event.data, event.data !== received));
  const message = { a: [1] };
  show(first.postMessage(message));
  message.a.push(2);
  await pause();
  attempt('message', () => first.postMessage());
  attempt('name', () => new (call(BroadcastChannel))());
  attempt('port', () => first.postMessage(new MessageChannel().port1));
  attempt('new', () => call(BroadcastChannel)('a'));
  attempt('symbol', () => new BroadcastChannel(call(Symbol('a'))));
  attempt('this', () => BroadcastChannel.prototype.name);
  attempt('this', () => BroadcastChannel.prototype.onmessage);
  attempt('close', () => BroadcastChannel.prototype.close.call(call({})));
  first.postMessage('to a closed one');
  second.close();
  show(first.close(), first.close(), first);
  attempt('closed', () => first.postMessage(1));
  show(first.ref() === first, [[[third]]], [[[[third]]]]);
  third.close();
  other.close();
  const unreferenced: any = new BroadcastChannel(call(5));
  show(unreferenced.unref() === unreferenced, unreferenced.name);
  await pause();
}

function navigation(): void {
  show(navigator, String(navigator), navigator.platform, navigator.language, navigator.languages);
  show(navigator.userAgent, navigator.hardwareConcurrency > 0, Object.isFrozen(navigator.languages));
  show(navigator.languages === navigator.languages, navigator instanceof Navigator, Navigator.length);
  attempt('new', () => new Navigator());
}

export async function main(): Promise<void> {
  await order();
  await emitters();
  await queues();
  await transfer();
  errors();
  shapes();
  await broadcast();
  navigation();
  // These don't keep the program running, so this message never arrives.
  const { port1, port2 }: any = new MessageChannel();
  port2.on('message', () => show('never'));
  port2.unref();
  port1.postMessage(1);
}

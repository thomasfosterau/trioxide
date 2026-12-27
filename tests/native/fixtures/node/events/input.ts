import EventEmitter, { errorMonitor, getEventListeners, on, once } from 'node:events';

class Counter extends EventEmitter {
  #count = 0;
  add(by: number): boolean {
    this.#count += by;
    return this.emit('change', this.#count, by);
  }
}

function listeners(): void {
  const counter = new Counter();
  const seen: string[] = [];
  const first = (count: number) => seen.push(`first ${count}`);
  console.log(counter.add(1));
  counter.on('change', first);
  counter.once('change', (count, by) => seen.push(`once ${count} ${by}`));
  counter.prependListener('change', function (this: Counter) {
    seen.push(`prepended ${this === counter}`);
  });
  console.log(counter.add(2), counter.add(3));
  console.log(counter.listenerCount('change'), counter.eventNames(), counter.rawListeners('change').length);
  counter.off('change', first);
  counter.add(4);
  counter.removeAllListeners();
  console.log(counter.add(5), seen);
}

/** Removes each of up to three listeners, also ones that are added with `once`. */
function removals(): void {
  const all = ['a', 'b', 'c'].map((name) => Object.assign((...args: unknown[]) => console.log(name, ...args), { tag: name }));
  for (let count = 1; count <= 3; count++) {
    for (let removed = 0; removed < 3; removed++) {
      for (const method of ['on', 'once', 'prependListener', 'prependOnceListener'] as const) {
        const emitter = new EventEmitter();
        for (const listener of all.slice(0, count)) emitter[method]('x', listener);
        console.log(emitter.off('x', all[removed]) === emitter, emitter.listenerCount('x'), emitter.eventNames());
        console.log(emitter.emit('x', removed, count), emitter.listenerCount('x'), emitter.emit('x'));
      }
    }
  }
  const twice = new EventEmitter();
  twice.on('x', all[0]).once('x', all[0]).on(1 as never, all[1]);
  twice.off('x', all[0]);
  console.log(twice.rawListeners('x').map((it) => it === all[0]), twice.emit(1 as never), twice.emit('1'));
  const wrapped = new EventEmitter().once('x', all[2]).rawListeners('x')[0];
  console.log(Object.getOwnPropertyNames(wrapped), wrapped.length, (wrapped as { listener?: unknown }).listener === all[2]);
  try {
    twice.once('x', 1 as never);
  } catch (error) {
    console.log((error as Error).message);
  }
}

function removalWhileEmitting(): void {
  const emitter = new EventEmitter();
  const second = () => console.log('second');
  emitter.on('x', () => {
    console.log('first');
    emitter.off('x', second);
  });
  emitter.on('x', second);
  emitter.emit('x');
  emitter.emit('x');
}

function meta(): void {
  const emitter = new EventEmitter();
  emitter.on('newListener', (name) => console.log('new', String(name)));
  emitter.on('removeListener', (name) => console.log('removed', String(name)));
  const listener = () => {};
  emitter.on(Symbol('s'), listener);
  emitter.once('a', listener);
  console.log(emitter.listeners('a')[0] === listener, getEventListeners(emitter, 'a').length);
  emitter.emit('a');
  console.log(emitter.eventNames());
}

function errors(): void {
  const emitter = new EventEmitter();
  for (const problem of [new RangeError('mine'), 'text', undefined, { a: 1 }]) {
    try {
      emitter.emit('error', problem);
    } catch (error) {
      const { name, message, code } = error as NodeJS.ErrnoException;
      console.log(name, code, message);
    }
  }
  emitter.on(errorMonitor, (error) => console.log('monitor', error.message));
  emitter.on('error', (error) => console.log('handled', error.message));
  emitter.emit('error', new Error('again'));
  for (const bad of [null, 5, 'f']) {
    try {
      emitter.on('x', bad as never);
    } catch (error) {
      console.log((error as Error).message);
    }
  }
}

async function promises(): Promise<void> {
  const emitter = new EventEmitter();
  setTimeout(() => emitter.emit('ready', 1, 2), 1);
  console.log(await once(emitter, 'ready'));
  setTimeout(() => emitter.emit('error', new Error('broken')), 1);
  await once(emitter, 'ready').catch((error) => console.log(error.message));
  setTimeout(() => {
    for (let i = 0; i < 3; i++) emitter.emit('item', i);
  }, 1);
  for await (const [item] of on(emitter, 'item')) {
    console.log(item);
    if (item === 2) break;
  }
  console.log(emitter.listenerCount('item'));
}

/** As code written before classes extends it. */
function inheritance(): void {
  function Old(this: EventEmitter) {
    EventEmitter.call(this);
  }
  Object.setPrototypeOf(Old.prototype, EventEmitter.prototype);
  const old = new (Old as never as { new (): EventEmitter })();
  old.on('x', (value) => console.log('old', value));
  old.emit('x', 1);
  console.log(old instanceof EventEmitter, EventEmitter.EventEmitter === EventEmitter);
  console.log(EventEmitter.defaultMaxListeners, old.getMaxListeners(), old.setMaxListeners(3).getMaxListeners());
}

/** One listener, two and none, and what is told of each. */
function counts(): void {
  const emitter = new EventEmitter();
  const names = (...args: unknown[]) => console.log('called', ...args);
  const [a, b] = [names.bind(null, 'a'), names.bind(null, 'b')];
  emitter.on('x', a).prependListener('x', b).on('y', a);
  console.log(emitter.emit('x', 1, 2, 3), emitter.emit('none'), emitter.eventNames());
  emitter.off('x', () => {}).off('none', a).off('x', a).off('x', b);
  console.log(emitter.eventNames(), emitter.listenerCount('x'));
  emitter.once('x', a).off('x', a).off('y', a);
  console.log(emitter.eventNames(), emitter.emit('x'));
  emitter.once('again', () => console.log('again', emitter.emit('again')));
  emitter.emit('again');
  emitter.on('1', a).emit(1 as never, 'number');
  try {
    emitter.on('throws', () => { throw new RangeError('thrown'); }).emit('throws');
  } catch (error) {
    console.log((error as Error).message);
  }
  console.log(EventEmitter.prototype.emit.name, EventEmitter.prototype.emit.length, emitter.on.name, emitter.on.length);
  console.log(emitter.off.name, emitter.off.length, emitter.prependListener.length);
}

/** The listeners of an `EventTarget`. */
function targets(): void {
  const target = new EventTarget();
  const listener = (): void => {};
  const object = { handleEvent() {} };
  target.addEventListener('a', listener);
  target.addEventListener('a', object);
  target.addEventListener('a', listener, { capture: true, once: true });
  const found = getEventListeners(target, 'a');
  console.log(found.length, found[0] === listener, (found[1] as unknown) === object, getEventListeners(target, 'b'));
  const { signal } = new AbortController();
  signal.onabort = listener;
  const [handler] = getEventListeners(signal, 'abort') as (Function & { handler: unknown })[];
  console.log(handler.name, handler.handler === listener);
  try {
    getEventListeners({} as EventTarget, 'a');
  } catch (error) {
    console.log((error as NodeJS.ErrnoException).code, (error as Error).message);
  }
}

export async function main(): Promise<void> {
  listeners();
  targets();
  removals();
  removalWhileEmitting();
  meta();
  errors();
  await promises();
  inheritance();
  counts();
}

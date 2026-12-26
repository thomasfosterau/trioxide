// node:async_hooks: which store each kind of later call sees.
import { AsyncLocalStorage, AsyncResource } from 'node:async_hooks';
import { EventEmitter } from 'node:events';
import { readFile } from 'node:fs';
import { connect, createServer } from 'node:net';

const storage = new AsyncLocalStorage<string>();
const other = new AsyncLocalStorage<number>();

const later = (run: (done: () => void) => void) => new Promise<void>((resolve) => run(resolve));

async function promises() {
  await storage.run('promise', async () => {
    console.log('sync', storage.getStore());
    await null;
    console.log('after await', storage.getStore());
    await Promise.resolve().then(() => console.log('then', storage.getStore()));
    await Promise.reject(new Error('x')).catch(() => console.log('catch', storage.getStore()));
    await { then: (done: (value: number) => void) => (console.log('thenable', storage.getStore()), done(1)) };
    for await (const value of (async function* () {
      yield storage.getStore();
      await null;
      yield storage.getStore();
    })()) console.log('generator', value);
  });
  console.log('outside', storage.getStore());
}

async function callbacks() {
  let release = () => {};
  const open = new Promise<void>((resolve) => (release = resolve));
  // It was given outside, so it runs outside.
  const outside = open.then(() => console.log('then from outside', storage.getStore()));
  await storage.run('callback', async () => {
    release();
    await outside;
    await later((done) => process.nextTick(() => (console.log('tick', storage.getStore()), done())));
    await later((done) => queueMicrotask(() => (console.log('microtask', storage.getStore()), done())));
    await later((done) => setImmediate(() => (console.log('immediate', storage.getStore()), done())));
    await later((done) => setTimeout((text) => (console.log(text, storage.getStore()), done()), 1, 'timeout'));
    await later((done) => {
      let count = 0;
      const timer = setInterval(() => {
        console.log('interval', storage.getStore());
        if (++count < 2) return;
        clearInterval(timer);
        done();
      }, 1);
    });
    await later((done) => readFile('/', () => (console.log('file', storage.getStore()), done())));
  });
}

async function sockets() {
  const server = createServer((socket) => {
    console.log('server', storage.getStore());
    socket.end('hello');
  });
  await later((done) => server.listen(0, '127.0.0.1', done));
  const { port } = server.address() as { port: number };
  await storage.run('client', () =>
    later((done) => {
      const socket = connect(port, '127.0.0.1', () => console.log('connected', storage.getStore()));
      socket.on('data', (data) => console.log(`${data}`, storage.getStore()));
      socket.on('close', () => (console.log('closed', storage.getStore()), done()));
    }),
  );
  await later((done) => server.close(() => done()));
}

function nesting() {
  storage.run('outer', () => {
    other.run(1, () => {
      storage.run('inner', () => console.log(storage.getStore(), other.getStore()));
      console.log(storage.getStore(), other.getStore());
      storage.exit(() => console.log(storage.getStore(), other.getStore()));
      const snapshot = AsyncLocalStorage.snapshot();
      storage.run('late', () => {
        console.log(snapshot(() => storage.getStore()), storage.getStore());
      });
    });
    try {
      storage.run('thrown', () => {
        throw new Error(storage.getStore());
      });
    } catch (error) {
      console.log((error as Error).message, storage.getStore());
    }
    try {
      storage.run('not called', 5 as never);
    } catch (error) {
      console.log((error as Error).name, storage.getStore());
    }
    const { value, ...attributes } = Object.getOwnPropertyDescriptor(AsyncLocalStorage.prototype, 'run')!;
    console.log(value.name, value.length, attributes);
    console.log(storage.run('result', (a, b) => a + b, 1, 2), other.getStore());
  });
}

// Several contexts that wait for one promise.
async function sharing() {
  let settle!: (value: string) => void;
  const shared = new Promise<string>((resolve) => { settle = resolve; });
  const note = (value: unknown) => console.log(value, storage.getStore());
  const waiting = ['a', 'b'].flatMap((name) =>
    storage.run(name, () => [
      shared.then((value) => {
        note(value);
        storage.enterWith('left behind');
        throw new Error(name);
      }).catch((error) => note(error.message)),
      (async () => note(await shared))(),
      (async () => note(await name))(),
    ]),
  );
  waiting.push(shared.then(note));
  settle('settled');
  await Promise.all(waiting);
  note('after');
}

async function resources() {
  const { resource, bound } = storage.run('resource', () => ({
    resource: new AsyncResource('Thing'),
    bound: AsyncResource.bind(function (this: unknown, a: number, b: number) {
      return [storage.getStore(), a + b];
    }),
  }));
  console.log(resource.runInAsyncScope((x) => [storage.getStore(), x], null, 5), bound(1, 2), bound.length);
  console.log(typeof resource.asyncId(), resource.asyncId() !== resource.triggerAsyncId(), resource.emitDestroy() === resource);
  // Emitters call their listeners at once, so those see what the caller does.
  const emitter = new EventEmitter();
  storage.run('listening', () => emitter.on('event', () => console.log('event', storage.getStore())));
  storage.run('emitting', () => emitter.emit('event'));
  await new Promise<void>((resolve) =>
    setImmediate(() => {
      storage.enterWith('entered');
      setImmediate(() => (console.log('later', storage.getStore()), resolve()));
      storage.disable();
      console.log('disabled', storage.getStore());
    }),
  );
  await new Promise<void>((resolve) => setImmediate(() => (console.log('next', storage.getStore()), resolve())));
}

export async function main() {
  nesting();
  await promises();
  await callbacks();
  await sockets();
  await resources();
  await sharing();
}

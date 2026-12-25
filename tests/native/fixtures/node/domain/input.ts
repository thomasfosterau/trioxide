import domain, { create, createDomain, Domain } from 'node:domain';
import { EventEmitter } from 'node:events';
import { readFile } from 'node:fs';
import process from 'node:process';

type Marked = Error & { domain?: Domain; domainThrown?: boolean; domainEmitter?: unknown; domainBound?: unknown };

const names = new Map<unknown, string>([[undefined, 'none'], [null, 'none']]);
const now = () => names.get((process as { domain?: unknown }).domain) ?? 'unknown';
const pause = () => new Promise<void>((resolve) => setTimeout(resolve, 5));

function named(name: string): Domain {
  const own = createDomain();
  names.set(own, name);
  own.on('error', (error: Marked) => {
    console.log(name, 'caught', error.message, error.domainThrown, names.get(error.domain), 'in', now());
  });
  return own;
}

function shape(): void {
  const own = create();
  console.log(own instanceof Domain, own instanceof EventEmitter, own.members, domain.Domain === Domain);
  console.log(now(), Object.keys(own).includes('members'));
}

function synchronous(): void {
  const [outer, inner] = [named('outer'), named('inner')];
  console.log(outer.run((a: number, b: number) => a + b, 1, 2), now());
  outer.run(() => {
    console.log(now());
    inner.run(() => console.log(now()));
    console.log(now());
  });
  outer.enter();
  inner.enter();
  inner.enter();
  console.log(now());
  inner.exit();
  console.log(now());
  outer.exit();
  console.log(now());

  const bound = outer.bind((value: string) => `${value} in ${now()}`);
  console.log(bound('bound'), now());
  const intercepted = inner.intercept((value: string) => console.log('got', value, now()));
  intercepted(null as never, 'value');
  intercepted(new Error('intercepted') as never, 'value');
  try {
    outer.run(() => {
      throw new Error('synchronous');
    });
  } catch (error) {
    console.log((error as Error).message, now());
    outer.exit();
  }
}

function emitters(): void {
  const own = named('emitters');
  const free = new EventEmitter();
  own.add(free);
  console.log(own.members.length, names.get((free as { domain?: unknown }).domain));
  free.on('event', () => console.log('event', now()));
  free.emit('event');
  free.emit('error', new Error('emitted'));
  own.remove(free);
  console.log(own.members.length, (free as { domain?: unknown }).domain);
  try {
    free.emit('error', new Error('free'));
  } catch (error) {
    console.log('thrown', (error as Error).message);
  }

  const made = own.run(() => new EventEmitter());
  made.emit('error', new Error('of its own'));
  made.on('error', (error) => console.log('handled', error.message, now()));
  made.emit('error', new Error('handled'));
}

async function asynchronous(): Promise<void> {
  const own = named('asynchronous');
  own.run(() => {
    setTimeout(() => {
      console.log('timer', now());
      throw new Error('timer');
    });
  });
  await pause();
  own.run(() => {
    process.nextTick(() => {
      throw new Error('tick');
    });
  });
  await pause();
  own.run(() => {
    readFile('/nowhere', (error) => {
      console.log(error?.code, now());
      setImmediate(() => {
        throw new Error('immediate');
      });
    });
  });
  await pause();
  await pause();
  own.run(() => {
    void Promise.resolve().then(() => console.log('reaction', now()));
    queueMicrotask(() => console.log('microtask', now()));
  });
  await pause();
  own.run(() => {
    void Promise.reject(new Error('rejected'));
  });
  await pause();
  console.log(now());
}

async function nested(): Promise<void> {
  const [outer, inner] = [named('outer'), createDomain()];
  names.set(inner, 'inner');
  inner.on('error', (error: Error) => {
    console.log('inner caught', error.message, now());
    throw new Error('from the handler');
  });
  setImmediate(() => {
    outer.enter();
    inner.enter();
    throw new Error('first');
  });
  await pause();
  console.log(now());

  const silent = createDomain();
  names.set(silent, 'silent');
  process.once('uncaughtException', (error) => console.log('process caught', error.message, now()));
  silent.run(() => setImmediate(() => {
    throw new Error('nobody');
  }));
  await pause();
}

function exclusive(): void {
  try {
    process.setUncaughtExceptionCaptureCallback(() => {});
  } catch (error) {
    const { code, message } = error as Error & { code: string };
    console.log(code, message);
  }
}

export async function main(): Promise<void> {
  shape();
  synchronous();
  emitters();
  await asynchronous();
  await nested();
  exclusive();
}

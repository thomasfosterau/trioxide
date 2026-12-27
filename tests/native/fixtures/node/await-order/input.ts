// The order in which jobs run, however an `await` that has nothing to wait for goes on.
import { AsyncLocalStorage } from 'node:async_hooks';

let log: string[] = [];
let seed = 7;
let budget = 0;

function random(below: number): number {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
}

const storage = new AsyncLocalStorage<string>();
const seen = (what: string) => log.push(`${what}${storage.getStore() ?? ''}`);

const thenable = (name: string) => ({
  // biome-ignore lint/suspicious/noThenProperty: it is what this tests
  then(resolve: (value: string) => void) {
    seen(`then ${name}`);
    resolve(name);
  },
});

async function nothing(): Promise<void> {}

async function text(name: string): Promise<string> {
  seen(`text ${name}`);
  return name;
}

async function object(name: string): Promise<{ name: string }> {
  await nothing();
  return { name };
}

async function passed(name: string): Promise<string> {
  return text(name);
}

async function fails(name: string): Promise<never> {
  await null;
  throw new Error(name);
}

async function* counted(name: string) {
  for (let at = 0; at < 2; at++) {
    seen(`yields ${name}${at}`);
    yield at;
  }
}

function between(name: string, depth: number): void {
  seen(`between ${name}`);
  void act(`${name}'`, depth + 1);
  seen(`after ${name}`);
}

const later: Record<string, (name: string, depth: number) => Promise<unknown>> = {
  act: (name, depth) => act(name, depth),
  value: async (name) => name,
  plain: (name) => Promise.resolve(name),
};

async function act(name: string, depth: number): Promise<number> {
  let count = 0;
  const steps = 1 + random(4);
  for (let step = 0; step < steps; step++) {
    if (--budget < 0) break;
    const own = `${name}.${step}`;
    seen(own);
    switch (random(depth > 5 ? 11 : 18)) {
      case 0:
        await null;
        break;
      case 1:
        await Promise.resolve(own);
        break;
      case 2:
        await nothing();
        break;
      case 3:
        seen(await text(own));
        break;
      case 4:
        seen((await object(own)).name);
        break;
      case 5:
        seen(await passed(own));
        break;
      case 6:
        await fails(own).catch((error: Error) => seen(`caught ${error.message}`));
        break;
      case 7:
        try {
          await fails(own);
        } catch (error) {
          seen(`thrown ${(error as Error).message}`);
        } finally {
          await nothing();
        }
        break;
      case 8:
        seen(await (thenable(own) as unknown as Promise<string>));
        break;
      case 9:
        queueMicrotask(() => seen(`job ${own}`));
        process.nextTick(() => seen(`tick ${own}`));
        break;
      case 10:
        for await (const it of counted(own)) seen(`got ${it}`);
        break;
      case 11:
        between(own, depth);
        break;
      case 12:
        count += await act(own, depth + 1);
        break;
      case 13:
        for (const it of await Promise.all([act(`${own}a`, depth + 1), act(`${own}b`, depth + 1)])) count += it;
        break;
      case 14:
        void Promise.resolve().then(() => act(own, depth + 1));
        break;
      case 15:
        await storage.run(`<${own}>`, () => act(own, depth + 1));
        break;
      case 16:
        await later[['act', 'value', 'plain'][random(3)] as string]?.(own, depth + 1);
        break;
      default:
        count += (await Promise.race([act(own, depth + 1), nothing()])) ?? 0;
    }
    seen(`${own} goes on`);
    count++;
  }
  return count;
}

const settled = () => new Promise((resolve) => setImmediate(resolve));

function summary(): string {
  let hash = 0;
  for (const line of log.join('\n')) hash = (hash * 31 + (line.codePointAt(0) as number)) | 0;
  return `${log.length} ${hash}`;
}

async function round(entered: boolean): Promise<void> {
  log = [];
  budget = 60;
  setImmediate(async () => {
    // The first `await` leaves what called this; from then on a job runs it.
    await null;
    if (entered) storage.enterWith('entered');
    seen(`ends ${await act('it', 0)}`);
  });
  await settled();
  await settled();
}

/** A callee that enters a context after an `await` doesn't change its caller's. */
async function enters(): Promise<string> {
  await null;
  storage.enterWith('callee');
  await null;
  return storage.getStore() ?? 'none';
}
const callees: (() => Promise<unknown>)[] = [enters, async () => ({ in: await enters() }), async () => 'nothing'];

async function rounds(entered: boolean): Promise<void> {
  for (let at = 0; at < 300; at++) {
    await round(entered);
    if (at < 3) console.log(log.join('\n'));
    console.log(at, summary());
  }
}

export async function main(): Promise<void> {
  await rounds(false);
  setImmediate(async () => {
    await null;
    // The first time that anything enters one, the `await`s before it are over.
    console.log(await callees[0]?.(), storage.getStore() ?? 'none');
    console.log(await callees[1]?.(), storage.getStore() ?? 'none');
    console.log(await enters(), storage.getStore() ?? 'none');
  });
  await settled();
  await rounds(true);
  // Long chains use no more of the stack than when each job starts anew.
  let total = 0;
  for (let at = 0; at < 200_000; at++) total += (await text('')).length + 1;
  console.log(total);
}

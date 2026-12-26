// Async functions that await calls of others, whose bodies run as part of theirs: in which order
// they go on next to other jobs, what they return and throw, and many that wait at once.
/* eslint-disable */
import { AsyncLocalStorage } from 'node:async_hooks';

const log: string[] = [];
const store = new AsyncLocalStorage<string>();
const waiting: (() => void)[] = [];
const pause = () => new Promise<void>((resolve) => waiting.push(resolve));

/** Notes when the jobs before each of its own have run. */
async function count(name: string, turns: number) {
  for (let i = 0; i < turns; i++) {
    await null;
    log.push(`${name} ${i}`);
  }
}

async function innermost(kind: string): Promise<any> {
  log.push(`innermost ${kind} in ${store.getStore()}`);
  if (kind === 'throws') throw new Error('at once');
  if (kind === 'waits') await pause();
  if (kind === 'throws later') {
    await null;
    throw new Error('later');
  }
  if (kind === 'promise') return Promise.resolve('a promise');
  if (kind === 'rejected') return Promise.reject(new Error('rejected'));
  if (kind === 'thenable') return { then: (resolve: (it: string) => void) => (log.push('then'), resolve('a thenable')) };
  if (kind === 'object') return { kind };
  return kind;
}
async function inner(kind: string): Promise<any> {
  const result = await innermost(kind);
  log.push(`inner ${JSON.stringify(result)}`);
  return result;
}
async function middle(kind: string): Promise<any> {
  try {
    return await inner(kind);
  } catch (error: any) {
    log.push(`middle caught ${error.message}`);
    if (kind === 'throws later') throw error;
    return 'caught';
  } finally {
    log.push(`middle ends ${await innermost('last')}`);
  }
}
async function outer(kind: string): Promise<string> {
  const length = (await middle(kind)) as any;
  const again = await inner('again');
  return `${JSON.stringify(length)} ${again}`;
}

async function deep8(x: number): Promise<number> { await pause(); return x; }
async function deep7(x: number): Promise<number> { const it = await deep8(x); return it + 1; }
async function deep6(x: number): Promise<number> { const it = await deep7(x); return it + 1; }
async function deep5(x: number): Promise<number> { const it = await deep6(x); return it + 1; }
async function deep4(x: number): Promise<number> { const it = await deep5(x); return it + 1; }
async function deep3(x: number): Promise<number> { const it = await deep4(x); return it + 1; }
async function deep2(x: number): Promise<number> { const it = await deep3(x); return it + 1; }
async function deep1(x: number): Promise<number> { const it = await deep2(x); return it + 1; }

export async function main() {
  for (const kind of ['value', 'object', 'promise', 'thenable', 'rejected', 'throws', 'throws later']) {
    const others = count(kind, 14);
    const run = store.run(`store of ${kind}`, () => outer(kind));
    log.push('started');
    await run.then((it) => log.push(it), (error) => log.push(`failed: ${error.message}`));
    await others;
  }

  const held = [outer('waits'), outer('waits')];
  const deep = Array.from({ length: 5000 }, (_, i) => deep1(i));
  await null;
  log.push(`${waiting.length} wait`);
  for (const wake of waiting) wake();
  log.push(...(await Promise.all(held)));
  log.push(`${(await Promise.all(deep)).reduce((a, b) => a + b, 0)}`);
  return log.join('\n');
}

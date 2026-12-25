// Async functions that are called directly, with and without a promise.

import { AsyncLocalStorage } from 'node:async_hooks';

interface User {
  id: number;
  name: string;
  tags: string[];
}

class Repo {
  private users = new Map<number, User>();
  private reads = 0;

  async save(user: User): Promise<void> {
    this.users.set(user.id, user);
  }

  async find(id: number): Promise<User | undefined> {
    this.reads++;
    return this.users.get(id);
  }

  async name(id: number): Promise<string> {
    const user = await this.find(id);
    if (!user) throw new RangeError(`no user ${id}`);
    return user.name;
  }

  async all(): Promise<User[]> {
    return [...this.users.values()];
  }

  async count(): Promise<number> {
    const all = await this.all();
    return all.length + this.reads / 100;
  }
}

async function users(): Promise<string> {
  const repo = new Repo();
  await Promise.all(
    [1, 2, 3].map(id => repo.save({ id, name: `user ${id}`, tags: id % 2 ? ['odd'] : [] })),
  );
  const names: string[] = [];
  for (let id = 0; id < 5; id++) {
    try {
      names.push(await repo.name(id));
    } catch (error) {
      names.push(String(error));
    }
  }
  const user = await repo.find(3);
  const tags = (await repo.all()).map(it => it.tags.length);
  return `${names.join(', ')} ${user?.tags[0]} ${tags.join('')} ${await repo.count()}`;
}

const log: string[] = [];

async function step(name: string, turns: number): Promise<number> {
  log.push(`${name} starts`);
  for (let turn = 0; turn < turns; turn++) {
    await null;
    log.push(`${name} ${turn}`);
  }
  return turns;
}

async function fails(turns: number): Promise<number> {
  await step('failing', turns);
  throw new Error(`after ${turns}`);
}

async function run(name: string): Promise<void> {
  const a = await step(`${name}a`, 0);
  log.push(`${name} got ${a}`);
  const b = await step(`${name}b`, 2);
  log.push(`${name} got ${b}`);
  try {
    await fails(1);
  } catch (error) {
    log.push(`${name} caught ${(error as Error).message}`);
  } finally {
    log.push(`${name} ${await 5} ${await 'text'}`);
  }
}

// What others do in between shows how many turns each takes.
async function ticks(count: number): Promise<void> {
  for (let tick = 0; tick < count; tick++) {
    log.push(`tick ${tick}`);
    await undefined;
  }
}

async function order(): Promise<string> {
  await Promise.all([run('x'), ticks(16), run('y')]);
  return log.splice(0).join('\n');
}

// What these return can be a promise, or something like one.
async function later(value: unknown): Promise<unknown> {
  return value;
}

async function adopting(): Promise<string> {
  const other = ticks(12);
  const then = (resolve: (value: string) => void) => resolve('from then');
  for (const value of [1, 'a', { b: 2 }, Promise.resolve(3), { then }, later(4), null]) {
    log.push(JSON.stringify(await later(value)) ?? 'undefined');
  }
  try {
    await later(Promise.reject(new Error('rejected')));
  } catch (error) {
    log.push(String(error));
  }
  await other;
  return log.splice(0).join('\n');
}

async function depth(count: number): Promise<number> {
  if (count === 0) return 0;
  return (await depth(count - 1)) + 1;
}

async function isEven(value: number): Promise<boolean> {
  return value === 0 ? true : await isOdd(value - 1);
}

async function isOdd(value: number): Promise<boolean> {
  return value === 0 ? false : await isEven(value - 1);
}

async function endless(count: number): Promise<number> {
  return (await endless(count + 1)) + 1;
}

async function recursive(): Promise<string> {
  let error = '';
  try {
    await endless(0);
  } catch (it) {
    error = (it as Error).name;
  }
  return `${await depth(100)} ${await isEven(7)} ${error}`;
}

abstract class Source {
  abstract read(size: number): Promise<string>;
  async twice(size: number): Promise<string> {
    return (await this.read(size)) + (await this.read(size + 1));
  }
}

class Dots extends Source {
  async read(size: number): Promise<string> {
    return '.'.repeat(size);
  }
}

class Slow extends Source {
  constructor(private readonly text: string) {
    super();
  }
  async read(size: number): Promise<string> {
    await null;
    return this.text.slice(0, size);
  }
}

async function sources(): Promise<string> {
  const all: Source[] = [new Dots(), new Slow('abcdef')];
  const parts: string[] = [];
  for (const source of all) parts.push(await source.twice(2), await source.read(1));
  const pending = all.map(it => it.read(3));
  return `${parts.join(' ')} ${(await Promise.all(pending)).join(' ')}`;
}

const storage = new AsyncLocalStorage<string>();

async function where(turns: number): Promise<string> {
  for (let turn = 0; turn < turns; turn++) await null;
  return storage.getStore() ?? 'nowhere';
}

async function inner(): Promise<string> {
  await null;
  storage.enterWith('inner');
  return where(1);
}

async function contexts(): Promise<string> {
  const outside = await where(1);
  const inside = await storage.run('here', async () => {
    const before = await where(2);
    const within = await inner();
    return `${before} ${within} ${await where(0)}`;
  });
  return `${outside} ${inside} ${await where(0)}`;
}

// Its object is used too.
async function used(value: number, scale = 2): Promise<number> {
  await null;
  return value * scale;
}

async function objects(): Promise<unknown[]> {
  const f: Function = used;
  return [f.name, f.length, await f(3), await used(4), await used(5, 3), used(1) instanceof Promise];
}

async function described(options: { size: number }, later?: () => void): Promise<string> {
  await null;
  later?.();
  return `size ${options.size}`;
}

// An awaited call within the arguments of another one.
async function nested(): Promise<unknown[]> {
  const inner = await described({ size: await used(6) });
  const twice = await used(await used(await used(1)), await used(1, 5));
  const later = await described({ size: 1 }, () => void used(2));
  return [inner, twice, later, `${await described({ size: await step('nested', 2) })}!`];
}

async function* numbers(count: number): AsyncGenerator<number> {
  for (let i = 0; i < count; i++) yield (await used(i)) + (await step('generator', 1));
}

async function throws(name: string, turns: number): Promise<number> {
  await step(name, turns);
  throw new Error(name);
}

// `Promise.all` in as many turns, and with the errors, that it has without anything typed.
async function together(): Promise<string> {
  const other = ticks(9);
  const none: Promise<number>[] = [];
  log.push(`${(await Promise.all(none)).length}`);
  log.push((await Promise.all([step('slow', 3), 7, step('quick', 1), null, 'text'])).join());
  try {
    await Promise.all([step('goes on', 4), throws('second', 2), throws('first', 1)]);
  } catch (error) {
    log.push(String(error));
  }
  const then = (resolve: (value: string) => void) => resolve('from then');
  log.push((await Promise.all([{ then }, step('last', 0)])).join());
  const shared = step('shared', 1);
  log.push((await Promise.all([shared, shared, Promise.all([shared])])).join('|'));
  await other;
  return log.splice(0).join('\n');
}

export async function main(): Promise<void> {
  console.log(await users());
  console.log(await order());
  console.log(await adopting());
  console.log(await recursive());
  console.log(await sources());
  console.log(await contexts());
  console.log(await objects());
  console.log(await nested());
  console.log(await together());
  for await (const value of numbers(3)) console.log(value);
}

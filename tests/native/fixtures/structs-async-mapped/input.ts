// `await Promise.all(list.map((it) => f(it)))`, whose promises need no objects.

class User {
  constructor(
    readonly name: string,
    public score: number,
  ) {}
}
const log: string[] = [];
async function load(name: string): Promise<User> {
  log.push(`start ${name}`);
  await null;
  if (name === 'bad') throw new Error('no such user');
  log.push(`end ${name}`);
  return new User(name, name.length);
}
async function twice(value: number, index: number): Promise<number> {
  if (value > 2) await null;
  return value * 2 + index;
}
async function nothing(name: string): Promise<void> {
  log.push(name);
}
async function maybe(name: string): Promise<User | null> {
  return name === '' ? null : new User(name, 1);
}
class Store {
  users: User[] = [];
  async load(name: string): Promise<User> {
    const user = await load(name);
    this.users.push(user);
    return user;
  }
  async all(names: string[]): Promise<User[]> {
    return await Promise.all(names.map((name) => this.load(name)));
  }
}
async function anything(name: string): Promise<any> {
  return name === 'n' ? 1 : [name];
}
class Tree {
  constructor(
    readonly value: number,
    readonly children: Tree[],
  ) {}
}
async function sum(tree: Tree): Promise<number> {
  const sums = await Promise.all(tree.children.map((child) => sum(child)));
  return sums.reduce((a, b) => a + b, tree.value);
}
async function early(name: string): Promise<string> {
  if (name.startsWith('bad')) throw new Error(`early ${name}`);
  return name;
}
function check(name: string): string {
  if (name === 'x') throw new Error('not x');
  return name;
}
async function checked(names: string[]) {
  return await Promise.all(names.map((name) => early(check(name))));
}
async function mapped(names: string[]) {
  const [first, ...others] = await Promise.all(names.map((name, index, all) => early(name + (all.length > 9 ? index : ''))));
  return [others, first];
}
async function nested(rows: string[][]) {
  return await Promise.all(rows.map((row) => Promise.all(row.map((name) => early(name)))));
}

export async function main() {
  const names = ['ada', 'bob', 'carol'];
  const users = await Promise.all(names.map((name) => load(name)));
  let total = 0;
  for (const user of users) total += user.score;
  console.log(total, users.length, users[1].name);
  console.log((await Promise.all([1, 2, 3].map((it, index) => twice(it, index)))).join());
  const none: number[] = [];
  Promise.resolve().then(() => log.push('turn 1')).then(() => log.push('turn 2')).then(() => log.push('turn 3'));
  const empty = await Promise.all(none.map((it) => twice(it, 1)));
  log.push('empty');
  console.log(empty.length);
  await Promise.all(names.map((name) => nothing(name)));
  const some = await Promise.all(['', 'x'].map((name) => maybe(name)));
  console.log(some[0] === null, some[1]?.name);
  const store = new Store();
  console.log((await store.all(names)).map((it) => it.name).join(), store.users.length);
  try {
    await Promise.all(['ada', 'bad', 'eve'].map((name) => load(name)));
  } catch (error) {
    console.log((error as Error).message);
  }
  await null;
  const values = await Promise.all(['n', 'm'].map((name) => anything(name)));
  console.log(JSON.stringify(values));
  const holes: number[] = [1, 2, 3, 4];
  holes.length = 2;
  holes[4] = 9;
  const held = await Promise.all(holes.map((it) => twice(it, 0)));
  console.log(held.length, held[3], 3 in held, held[4]);
  console.log(await sum(new Tree(1, [new Tree(2, []), new Tree(3, [new Tree(4, [])])])));
  const both = [await Promise.all([Promise.all(names.map((name) => load(name))), twice(1, 1)])];
  console.log(both[0][0].length, both[0][1]);
  // What is thrown while the list is gone through, and the first of several that fail.
  for (const [what, run] of [
    ['check', () => checked(['a', 'x'])],
    ['early', () => mapped(['b', 'bad 1', 'a', 'bad 2'])],
    ['nested', () => nested([['a', 'b'], ['c']])],
  ] as [string, () => Promise<unknown>][]) {
    try {
      console.log(what, JSON.stringify(await run()));
    } catch (error) {
      console.log(what, (error as Error).message);
    }
  }
  console.log(log.join('\n'));
}

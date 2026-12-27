// `await Promise.all(list.map(async (it) => …))`, whose promises need no objects. The functions go on
// later, so they keep what they capture.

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
  log.push(`end ${name}`);
  return new User(name, name.length);
}
async function captured(prefix: string, names: string[]) {
  let count = 0;
  const users = await Promise.all(
    names.map(async (name, index) => {
      const user = await load(prefix + name);
      user.score += index;
      count++;
      return user;
    }),
  );
  let sum = 0;
  for (const user of users) sum += user.score;
  return [sum, count, users.length].join();
}
class Store {
  users: User[] = [];
  constructor(readonly prefix: string) {}
  async all(names: string[]): Promise<number> {
    const found = await Promise.all(
      names.map(async (name) => {
        const user = await load(this.prefix + name);
        this.users.push(user);
        return user;
      }),
    );
    return found.reduce((sum, it) => sum + it.score, 0);
  }
}
async function update(users: User[], by: number) {
  await Promise.all(
    users.map(async (user) => {
      await null;
      user.score += by;
    }),
  );
}
async function whole(values: number[]) {
  return await Promise.all(
    values.map(async (value, index, all) => {
      var before = all[index - 1];
      if (index > 0) await null;
      all[index] = value * 2;
      return before === undefined ? -1 : before + value;
    }),
  );
}
async function ready(users: User[]) {
  const names = await Promise.all(users.map(async (user) => user.name));
  return names.join('+');
}
async function fails(names: string[]) {
  try {
    await Promise.all(
      names.map(async (name) => {
        await null;
        try {
          if (name === 'bad') throw new Error('no ' + name);
          log.push('fine ' + name);
          return name;
        } finally {
          log.push('finally ' + name);
        }
      }),
    );
  } catch (error) {
    return (error as Error).message;
  }
}
async function anything(names: string[]) {
  return await Promise.all(names.map(async (name): Promise<any> => (name === 'n' ? 1 : Promise.resolve([name]))));
}
async function passes(names: string[]) {
  const users = await Promise.all(names.map(async (name) => load(name)));
  return users.map((it) => it.name).join('/');
}
async function nested(rows: number[][]) {
  const sums = await Promise.all(
    rows.map(async (row, y) => {
      const cells = await Promise.all(
        row.map(async (cell, x) => {
          if ((x + y) % 2) await null;
          return cell * x + y;
        }),
      );
      return cells.reduce((a, b) => a + b, 0);
    }),
  );
  return sums.join();
}
class Tree {
  constructor(
    readonly value: number,
    readonly children: Tree[],
  ) {}
}
async function sum(tree: Tree): Promise<number> {
  const sums = await Promise.all(tree.children.map(async (child) => (await sum(child)) + 1));
  return sums.reduce((a, b) => a + b, tree.value);
}
async function loops(names: string[]) {
  const results: string[] = [];
  for (let round = 0; round < 2; round++) {
    const found = await Promise.all(
      names.map(async (name) => {
        let text = '';
        for (const letter of name) {
          if (letter === 'b') continue;
          await null;
          text += letter + round;
        }
        return text;
      }),
    );
    results.push(...found);
  }
  return results.join();
}
async function maybe(names: string[]) {
  const found = await Promise.all(names.map(async (name) => (name === '' ? null : new User(name, 1))));
  return found.map((it) => it?.name).join('|');
}
/** Nothing is known of these lists, so the functions make promises. */
async function unknown(names: any) {
  let count = 0;
  const found = await Promise.all(
    names.map(async (name: string) => {
      const user = await load(name);
      count += user.score;
      return user;
    }),
  );
  return [(found as User[]).map((it) => it.name).join(), count].join();
}
/** Awaiting what it returns gives something else. */
async function thenable(names: string[]) {
  const found: unknown[] = await Promise.all(
    names.map(async (name): Promise<any> => ({ then: (done: (value: string) => void) => done(name + '!') })),
  );
  return found.join();
}

export async function main() {
  const names = ['ada', 'bob', 'carol'];
  Promise.resolve().then(() => log.push('turn 1')).then(() => log.push('turn 2')).then(() => log.push('turn 3')).then(() => log.push('turn 4'));
  console.log(await captured('x-', names));
  const store = new Store('s-');
  console.log(await store.all(names), store.users.length);
  await update(store.users, 10);
  console.log(store.users.map((it) => it.score).join(), await ready(store.users));
  const values = [1, 2, 3];
  console.log((await whole(values)).join(), values.join());
  console.log(await fails(['a', 'bad', 'b']));
  await null;
  console.log(JSON.stringify(await anything(['n', 'm'])));
  console.log(await passes(names), await nested([[1, 2], [3], []]), await loops(names));
  console.log(await sum(new Tree(1, [new Tree(2, []), new Tree(3, [new Tree(4, [])])])));
  console.log(await maybe(['', 'x']), (await captured('', [])));
  console.log(await unknown(names), await unknown({ map: (f: (name: string) => unknown) => [f('one')] }));
  console.log(await thenable(names));
  console.log(log.join('\n'));
}

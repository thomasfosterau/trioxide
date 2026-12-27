// `const p = f(x); … await p`, whose promise needs no object if only `await`s use it.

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
  if (name === 'bad') throw new Error('no ' + name);
  log.push(`end ${name}`);
  return new User(name, name.length);
}
async function ready(value: number): Promise<number> {
  return value * 2;
}
async function nothing(): Promise<void> {
  log.push('nothing');
}
async function anything(name: string): Promise<any> {
  return name === 'n' ? 1 : [name];
}
async function both() {
  const a = load('a');
  const b = load('bc');
  log.push('both started');
  const first = await a;
  const second = await b;
  return first.score + second.score;
}
async function joined(other: Promise<number>) {
  const a = load('d');
  const b: Promise<number> = ready(4);
  const [user, number, more] = await Promise.all([a, b, other]);
  const again = await a;
  return [again === user, user.score + number + more, await b].join();
}
async function turns() {
  const a = ready(1);
  const b = ready(2);
  Promise.resolve().then(() => log.push('turn 1')).then(() => log.push('turn 2')).then(() => log.push('turn 3')).then(() => log.push('turn 4'));
  const x = await a;
  log.push('a');
  const y = await b;
  log.push('b');
  const c = load('e');
  const z = await c;
  log.push('c');
  return x + y + z.score;
}
async function fails() {
  const a = load('bad');
  try {
    log.push('trying');
    await a;
  } catch (error) {
    log.push((error as Error).message);
  }
  try {
    const again = await a;
    log.push(again.name);
  } catch (error) {
    log.push('again ' + (error as Error).message);
  } finally {
    log.push('finally');
  }
}
async function loops(names: string[]) {
  let sum = 0;
  let before = 0;
  for (const name of names) {
    const user = load(name);
    const step = ready(before);
    before = (await user).score;
    if (before > 1) sum += await step;
  }
  return sum;
}
async function escapes() {
  const kept = load('k');
  const all = [kept];
  const read = ready(5);
  const later = async () => (await read) + 1;
  const plain = ready(6);
  plain.then((value) => log.push(`then ${value}`));
  return [(await all[0]).name, await later(), await kept.then((it) => it.score), kept instanceof Promise].join();
}
async function values() {
  const a = anything('n');
  const b = anything('m');
  const c = nothing();
  const [x] = await Promise.all([a, b]);
  return JSON.stringify([x, await b, (await c) === undefined]);
}
async function cases(kind: number) {
  switch (kind) {
    case 1:
      const a = ready(kind);
      return await a;
    default: {
      const b = ready(kind);
      await null;
      return (await b) + 1;
    }
  }
}
async function* steps() {
  const a = load('g');
  yield 1;
  const user = await a;
  yield user.score;
}
export async function main() {
  console.log(await both());
  console.log(await joined(ready(10)));
  console.log(await turns());
  await fails();
  console.log(await loops(['x', 'yy', 'zzz']));
  console.log(await escapes());
  console.log(await values());
  console.log(await cases(1), await cases(2));
  for await (const step of steps()) console.log(step);
  console.log(log.join('\n'));
}

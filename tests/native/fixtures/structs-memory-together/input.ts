// Functions that wait for `Promise.all` for ever are freed with what their variables refer to. Node
// collects whenever it likes, so what this prints is in expected.txt.

const never = () => new Promise<unknown>(() => {});

async function holds(promise: Promise<unknown>, held: object) {
  await promise;
  return held;
}

async function counts(promise: Promise<unknown>): Promise<number> {
  await promise;
  return 1;
}

async function literal(held: object) {
  const promise = never();
  const [first, second] = await Promise.all([holds(promise, held), counts(promise), promise, 1]);
  return [first, second, held];
}

async function list(held: object) {
  const promise = never();
  const promises = [holds(promise, held), counts(promise), promise];
  const all = await Promise.all(promises);
  return [all, held];
}

async function mapped(held: object) {
  const promise = never();
  const all = await Promise.all([1, 2].map(() => holds(promise, held)));
  return [all, held];
}

async function one(held: object) {
  const promise = never();
  const [first] = await Promise.all([holds(promise, held), counts(Promise.resolve())]);
  return [first, held];
}

class Held {
  constructor(readonly held: object) {}
}

/** Nothing but the function refers to what it waits for. */
async function waits(held: object): Promise<Held> {
  await new Promise(() => {});
  return new Held(held);
}

async function typed(held: object) {
  const [first] = await Promise.all([waits(held)]);
  return [first.held, held];
}

async function typedList(held: object) {
  const all = await Promise.all([1, 2].map(() => waits(held)));
  return [all[0].held, held];
}

async function arrows(held: object) {
  const all = await Promise.all(
    [1, 2].map(async () => {
      await new Promise(() => {});
      return new Held(held);
    }),
  );
  return [all[0].held, held];
}

async function variable(held: object) {
  const first = waits(held);
  const second = waits(held);
  return [await first, await second, held];
}

/** What goes on later must still have all of its variables. */
async function goesOn(index: number) {
  let go = (_: unknown) => {};
  const promise = new Promise<unknown>((done) => {
    go = done;
  });
  const own = { index, promise };
  setTimeout(() => go(own), 1);
  const [held, count, same] = await Promise.all([holds(promise, own), counts(promise), promise]);
  return held === own && same === own && count === 1 && own.index === index;
}

function garbage() {
  for (let i = 0; i < 30_000; i++) {
    const first: { next?: object } = {};
    first.next = { next: first };
  }
}

export async function main() {
  const waiting = Array.from({ length: 100 }, (_, index) => goesOn(index));
  const starts: [string, (held: object) => unknown][] = [
    ['literal', literal],
    ['list', list],
    ['mapped', mapped],
    ['one', one],
    ['typed', typed],
    ['typed list', typedList],
    ['arrows', arrows],
    ['variable', variable],
  ];
  for (const [name, start] of starts) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) {
      const held = {};
      refs.push(new WeakRef(held));
      start(held);
    }
    await null;
    await null;
    garbage();
    console.log(name, refs.filter((ref) => ref.deref()).length);
  }
  console.log((await Promise.all(waiting)).every(Boolean));
}

// Loops that wait for the object of an async generator for ever are freed, with what the generator's
// variables refer to. Node collects whenever it likes, so what this prints is in expected.txt.

async function* late(held: object) {
  yield {};
  await new Promise(() => {});
  yield held;
}

async function* passing(held: object) {
  const all = [held];
  yield* late(held);
  yield* all;
}

async function* listing(held: object) {
  const all = [held];
  yield* all;
}

/** The generator waits. */
async function loop(all: AsyncGenerator<object>) {
  let last: object | undefined;
  for await (const item of all) last = item;
  return last;
}

/** The loop waits. */
async function loopBody(all: AsyncGenerator<object>) {
  for await (const _ of all) await new Promise(() => {});
}

/** A generator waits that the one of the loop delegates to. */
async function delegated(held: object) {
  let count = 0;
  for await (const _ of passing(held)) count++;
  return count;
}

/** The loop waits, while its generator is in a list. */
async function listed(held: object) {
  for await (const _ of listing(held)) await new Promise(() => {});
}

function garbage() {
  for (let i = 0; i < 30_000; i++) {
    const first: { next?: object } = {};
    first.next = { next: first };
  }
}

export async function main() {
  const starts: [string, (held: object) => Promise<unknown>][] = [
    ['loop', (held) => loop(late(held))],
    ['loopBody', (held) => loopBody(late(held))],
    ['passing', (held) => loop(passing(held))],
    ['delegated', delegated],
    ['listed', listed],
  ];
  for (const [name, start] of starts) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) {
      const held: { run?: unknown } = {};
      refs.push(new WeakRef(held));
      held.run = start(held);
    }
    for (let i = 0; i < 10; i++) await null;
    garbage();
    console.log(name, refs.filter((ref) => ref.deref()).length);
  }
}

// Loops that wait for the object of an async generator for ever are freed, with what the generator's
// variables refer to. Node collects whenever it likes, so what this prints is in expected.txt.

async function* late(held: object) {
  yield {};
  await new Promise(() => {});
  yield held;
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

function garbage() {
  for (let i = 0; i < 30_000; i++) {
    const first: { next?: object } = {};
    first.next = { next: first };
  }
}

export async function main() {
  for (const start of [loop, loopBody]) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) {
      const held = {};
      refs.push(new WeakRef(held));
      start(late(held));
    }
    for (let i = 0; i < 10; i++) await null;
    garbage();
    console.log(start.name, refs.filter((ref) => ref.deref()).length);
  }
}

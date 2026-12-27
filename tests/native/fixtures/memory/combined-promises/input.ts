// Promises that never settle, and what they wait for, are freed with the objects that their callbacks
// refer to. Node collects whenever it likes, so what this prints is in expected.txt.

interface Held {
  own?: unknown;
}

/** A promise that only what is called with it can settle, and what does that. */
function pending(held: Held): Promise<Held> {
  return new Promise((resolve) => {
    held.own = [held.own, () => resolve(held)];
  });
}

function garbage() {
  for (let i = 0; i < 30_000; i++) {
    const first: { next?: object } = {};
    first.next = { next: first };
  }
}

export async function main() {
  const starts: [string, (held: Held) => Promise<unknown>][] = [
    ['then', (held) => pending(held).then((it) => [it, held])],
    ['catch', (held) => pending(held).catch(() => held)],
    ['finally', (held) => pending(held).finally(() => console.log(held))],
    ['all', (held) => Promise.all([pending(held), held])],
    ['race', (held) => Promise.race([pending(held), pending(held)])],
    ['any', (held) => Promise.any([pending(held), Promise.reject(held)])],
    ['allSettled', (held) => Promise.allSettled([pending(held), Promise.resolve(held)])],
  ];
  for (const [name, start] of starts) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) {
      const held: Held = {};
      refs.push(new WeakRef(held));
      const promise = start(held);
      held.own = [held.own, promise];
    }
    // The program could still hear of what was rejected before.
    await new Promise((resolve) => setTimeout(resolve, 1));
    garbage();
    console.log(name, refs.filter((ref) => ref.deref()).length);
  }
}

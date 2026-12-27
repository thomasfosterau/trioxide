// Promises that functions return and that never settle are freed too, whether they have an object or
// not. Node collects whenever it likes, so what this prints is in expected.txt.

interface Held {
  own?: unknown;
}

async function pending(held: Held): Promise<Held> {
  await new Promise<void>((resolve) => {
    held.own = [held.own, resolve];
  });
  return held;
}
async function ready(held: Held): Promise<Held> {
  return held;
}
function pair(held: Held) {
  return Promise.all([pending(held), ready(held), held]);
}
function mapped(held: Held) {
  const all = [held, held];
  return Promise.all(all.map((it) => pending(it)));
}
function passed(held: Held) {
  const same = () => held;
  return pending(same());
}
async function late(held: Held) {
  return pair(held);
}
async function lateCall(held: Held) {
  return passed(held);
}
type Source = (held: Held) => Promise<Held>;
const sources: Record<'own' | 'passed' | 'other', Source> = {
  own: async (held) => {
    const same = await pending(held);
    return same;
  },
  passed: (held) => pending(held),
  other: async (held) => held,
};
const last: Source[] = [(held) => sources.own(held)];
const pairs = { of: (held: Held) => Promise.all([sources.own(held), sources.other(held)]) };
/** Its functions hold the object that the promise is in. */
function holder(held: Held) {
  return {
    wait: async () => (await sources.own(held)).own,
    pass: () => sources.own(held),
  };
}
function through<T>(run: () => Promise<T>): Promise<T> {
  return run();
}

function garbage() {
  for (let i = 0; i < 30_000; i++) {
    const first: { next?: object } = {};
    first.next = { next: first };
  }
}

export async function main() {
  const starts: [string, (held: Held) => Promise<unknown>][] = [
    ['pair', (held) => pair(held)],
    ['awaited pair', async (held) => (await pair(held)).length],
    ['mapped', (held) => mapped(held)],
    ['awaited mapped', async (held) => (await mapped(held)).length],
    ['passed', (held) => passed(held)],
    ['awaited passed', async (held) => (await passed(held)).own],
    ['late', async (held) => (await late(held)).length],
    ['late call', async (held) => (await lateCall(held)).own],
    ['value', async (held) => (await sources.own(held)).own],
    ['value with an object', (held) => sources.own(held) as Promise<unknown>],
    ['passed value', async (held) => (await sources.passed(held)).own],
    ['value for another', async (held) => (await last[0]!(held)).own],
    ['value of all', async (held) => (await pairs.of(held)).length],
    ['holder', (held) => holder(held).wait()],
    ['passing holder', async (held) => (await holder(held).pass()).own],
    ['through', async (held) => (await through(() => pending(held))).own],
    ['through a value', async (held) => (await through(async () => await pending(held))).own],
    ['together', async (held) => (await Promise.all([pair(held), passed(held)])).length],
  ];
  for (const [name, start] of starts) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) {
      const held: Held = {};
      refs.push(new WeakRef(held));
      const promise = start(held);
      held.own = [held.own, promise];
    }
    await new Promise((resolve) => setTimeout(resolve, 1));
    garbage();
    console.log(name, refs.filter((ref) => ref.deref()).length);
  }
}

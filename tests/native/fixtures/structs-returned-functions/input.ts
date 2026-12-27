// Each kind of function here has only one function expression that makes it.

const counter = (): (() => number) => { let n = 0; return () => ++n; };

function counters(): void {
  const [first, second] = [counter(), counter()];
  first();
  first();
  console.log(first(), second(), first === second, typeof first);
}

function memoize(work: (key: string) => number): (key: string) => number {
  const known = new Map<string, number>();
  return (key) => {
    let value = known.get(key);
    if (value === undefined) {
      value = work(key);
      known.set(key, value);
    }
    return value;
  };
}

function memoized(): void {
  let calls = 0;
  const length = memoize((key) => { calls++; return key.length; });
  console.log(length("abc"), length("abc"), length("de"), calls);
}

// Something else than the function changes the variable after it was made.
function changedLater(): void {
  let factor = 2;
  const scale = (() => { const inner = (x: number): number => x * factor; return inner; })();
  console.log(scale(5));
  factor = 3;
  console.log(scale(5));
}

// A function for each round of a loop, in a list.
function perRound(): void {
  const adders: ((x: number) => number)[] = [];
  for (let i = 0; i < 3; i++) adders.push((x) => (i += 10) + x);
  console.log(adders.map((add) => add(1)).join(), adders[1](1), adders[2](0));
  const last = adders.pop();
  console.log(last?.(5), adders.length, adders[7]?.(1));
}

// The function refers to itself, and to an object that has it.
interface Machine { state: string; next: ((by: number) => string) | null }
function cycles(): void {
  const machine: Machine = { state: "a", next: null };
  machine.next = (by) => {
    machine.state += by;
    return machine.state;
  };
  console.log(machine.next(1), machine.next(2), machine.state);
  const down = (n: number): number => (n <= 0 ? 0 : n + down(n - 1));
  const held = { down };
  console.log(held.down(4), down(3));
}

function throwing(limit: number): (step: string) => string {
  let used = 0;
  return (step) => {
    if (++used > limit) throw new RangeError(`${step} is over ${limit}`);
    return step.repeat(used);
  };
}

function errors(): void {
  const take = throwing(2);
  try {
    console.log(take("x"), take("y"));
    take("z");
  } catch (error) {
    console.log((error as Error).message);
  }
}

function later(): (() => number) | undefined {
  return undefined;
}

class Store {
  #value = 1;
  #listeners: ((value: number) => void)[] = [];
  subscribe(listener: (value: number) => void): () => void {
    this.#listeners.push(listener);
    return () => { this.#listeners = this.#listeners.filter((it) => it !== listener); };
  }
  set(value: number): void { this.#value = value; for (const it of this.#listeners) it(this.#value); }
}

function subscriptions(): void {
  const store = new Store();
  const seen: number[] = [];
  const stop = store.subscribe((value) => { seen.push(value); });
  store.set(2);
  store.set(3);
  stop();
  stop();
  store.set(4);
  console.log(seen.join());
}

export function main(): void {
  counters();
  memoized();
  changedLater();
  perRound();
  cycles();
  errors();
  subscriptions();
  console.log(later()?.());
}

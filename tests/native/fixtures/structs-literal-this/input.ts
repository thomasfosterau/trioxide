// Object literals whose methods use `this`.

interface Watcher {
  runs: number;
  name: string;
  next: Watcher | undefined;
  notify(by?: number): number;
  stop(): void;
}

let active: Watcher | undefined;
const seen: string[] = [];

function watch(name: string, step: number): Watcher {
  const watcher: Watcher = {
    runs: 0,
    name,
    next: undefined,
    notify(by = step) {
      const previous = active;
      active = this;
      this.runs += by;
      seen.push(`${this.name}:${this.runs}`);
      active = previous;
      return this.next === undefined ? this.runs : this.next.notify(by + 1);
    },
    stop() {
      this.next = undefined;
      const later = () => {
        this.runs = -1;
      };
      later();
    },
  };
  return watcher;
}

// `this` that a closure keeps, a parameter that is captured, and methods that call each other.
interface Counter {
  total: number;
  add(amount: number): Counter;
  twice(amount: number): Counter;
  adder(factor: number): (amount: number) => number;
}

function counter(): Counter {
  return {
    total: 0,
    add(amount) {
      this.total += amount;
      return this;
    },
    twice(amount) {
      return this.add(amount).add(amount);
    },
    adder(factor) {
      return (amount) => this.add(amount * factor).total;
    },
  };
}

// The object changes while the arguments are evaluated, and while the method runs.
interface Cell {
  id: number;
  replace(value: number): number;
}
let current: Cell = cell(1);
function cell(id: number): Cell {
  return {
    id,
    replace(value) {
      current = cell(value);
      return this.id;
    },
  };
}
function other(value: number): number {
  current = cell(value);
  return value + 1;
}

export function main(): string {
  const first = watch("first", 1);
  const second = watch("second", 10);
  first.next = second;
  const results: unknown[] = [first.notify(), first.notify(5), second.runs];
  first.stop();
  results.push(first.runs, first.next?.notify() ?? "none", first.notify(1));
  results.push(counter().twice(4).add(1).total);
  const add = counter().adder(3);
  results.push(add(1), add(2));
  results.push(current.replace(other(7)), current.id, current.replace(9), current.id);
  let missing: Watcher | undefined = seen.length > 100 ? first : undefined;
  try {
    missing!.notify();
  } catch (error) {
    results.push((error as Error).message);
  }
  missing = second;
  results.push(missing.notify(2), active === undefined, seen.join());
  return JSON.stringify(results);
}

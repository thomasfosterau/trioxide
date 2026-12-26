// Libraries mark their classes on the prototype and make a type guard for each of them.
function predicate<T>(name: string, theClass: new (...args: any[]) => T): (it: any) => it is T {
  const mark = 'isMarked' + name;
  theClass.prototype[mark] = true;
  return function (it: any) {
    return it !== null && typeof it === 'object' && it[mark] === true;
  } as any;
}

class Cell {
  private reads = 0;

  constructor(public label = 'cell') {}

  report() {
    this.reads++;
    return this.reads;
  }
}

class Counter extends Cell {
  constructor(public count: number) {
    super('counter');
  }

  get() {
    return this.count + this.report();
  }
}

class Plain {
  size = 1;

  grow() {
    this.size *= 2;
    return this.size;
  }
}

class Stopped extends Error {
  constructor(readonly reason: string) {
    super(`stopped: ${reason}`);
    Object.setPrototypeOf(this, new.target.prototype);
  }
}

const isCell = predicate('Cell', Cell);
const isCounter = predicate('Counter', Counter);
const references = (globalThis as any).WeakRef?.prototype;

// A guard that a function makes, whose parameter gets instances and other values.
function having(name: string): (it: any) => boolean {
  return (it: any) => it != null && it[name] !== undefined;
}

const hasSize = having('size');

function stop(reason: string) {
  try {
    throw new Stopped(reason);
  } catch (error) {
    return error instanceof Stopped ? [error.reason, error.message] : [];
  }
}

export function main() {
  const cell = new Cell();
  const counter = new Counter(3);
  const plain = new Plain();
  let sum = 0;
  for (let index = 0; index < 10; index++) {
    sum += cell.report() + counter.get() + plain.grow();
  }
  const marks: string[] = [];
  for (const key in counter) marks.push(key);
  const marked = Object.fromEntries([['isMarkedCell', true]]);
  const values: unknown[] = [cell, counter, plain, {}, null, 'cell', marked];
  console.log({
    sum,
    cells: values.map((it) => isCell(it)),
    counters: values.map((it) => isCounter(it)),
    sized: [hasSize(plain), hasSize(cell), hasSize({ size: 2 }), hasSize(4)],
    keys: [Object.keys(counter), Object.keys(plain)],
    marks,
    has: ['isMarkedCell' in counter, 'count' in counter, 'isMarkedCell' in plain, (cell as any).isMarkedCell],
    stopped: stop('done'),
    references: typeof references.deref,
    label: isCell(values[1]) ? values[1].label : '',
  });
}

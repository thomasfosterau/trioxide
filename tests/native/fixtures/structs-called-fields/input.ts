// Fields that hold a function which the program only calls through them, and some that it doesn't.
import { Base, Circle, Other, Shape } from './shapes.js';

class Counter {
  count = 0;
  log: string[] = [];
  next: Counter | undefined;
  increment = (by: number) => {
    this.count += by;
    return this;
  };
  // It has functions of its own, which outlive the call.
  later = (by: number) => () => {
    this.count += by;
    return this.count;
  };
  each = (values: number[]) => {
    values.forEach((value) => this.log.push(`${this.count}:${value}`));
    return this.log.map((it) => it.length).join();
  };
  fall = (depth: number): number => (depth === 0 ? this.count : this.fall(depth - 1) + 1);
  fail = (message: string): number => {
    if (this.count > 0) throw new RangeError(message);
    return this.count;
  };
  maybe = (value?: string) => value ?? 'none';
}

class Made {
  total: number;
  add: (value: number) => number;
  scaled: () => number;
  constructor(start: number, scale: number) {
    this.total = start;
    this.add = (value) => (this.total += value);
    // It also takes something from the constructor.
    this.scaled = () => this.total * scale;
  }
}

/** Whose functions the program also uses as values. */
class Values {
  seen = 0;
  passed = (value: number) => value + ++this.seen;
  compared = () => this.seen;
  tested = () => ++this.seen;
  changed = () => 'old';
  taken = () => this.seen;
  listed = () => this.seen;
  optional = () => 'called';
}

class Secret {
  #value = 3;
  #read = () => this.#value;
  open = () => this.#read() + 1;
}

class Waiting {
  count = 0;
  wait = async (by: number) => {
    await null;
    return (this.count += by);
  };
}

function attempt(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

function find(all: Counter[], count: number): Counter | undefined {
  return all.find((it) => it.count === count);
}

export async function main(): Promise<string> {
  const lines: string[] = [];
  let counter = new Counter();
  const first = counter;
  lines.push(String(counter.increment(2).increment(3).count));
  const later = counter.later(10);
  lines.push(`${later()} ${later()} ${counter.count}`);
  lines.push(counter.each([1, 2, 3]), String(counter.fall(4)));
  lines.push(attempt(() => counter.fail('too many')), attempt(() => new Counter().fail('never')));
  lines.push(`${counter.maybe()} ${counter.maybe('given')} ${counter.maybe(undefined)}`);
  // The object is evaluated before the arguments.
  counter.increment((counter = new Counter()).increment(1).count);
  lines.push(`${first.count} ${counter.count}`);
  counter.next = first;
  first.next = counter;
  lines.push(`${counter.next.increment(1).next?.increment(5).count}`);
  lines.push(attempt(() => find([counter], 6)!.increment(1).count));
  lines.push(attempt(() => (find([counter], -1) as Counter).increment(1).count).split(':')[0]!);
  lines.push(String(find([counter], -1)?.increment(1).count));

  const made = new Made(5, 3);
  lines.push(`${made.add(2)} ${made.scaled()}`);

  const values = new Values();
  const other = new Values();
  lines.push([1, 2, 3].map(values.passed).join());
  lines.push(`${values.compared === values.compared} ${values.compared === other.compared} ${values.compared()}`);
  lines.push(values.tested ? `tested ${values.tested()}` : 'not there');
  lines.push(values.changed());
  values.changed = () => 'new';
  lines.push(values.changed(), other.changed());
  const { taken } = values;
  lines.push(String(taken()));
  const list = [values.listed, other.listed];
  lines.push(list.map((it) => it()).join());
  lines.push(values.optional?.());

  lines.push(String(new Secret().open()));
  const waiting = new Waiting();
  lines.push(`${await waiting.wait(2)} ${await waiting.wait(3)}`);

  const circle = new Circle('circle', 1.5);
  lines.push(new Shape('square', 2).describe('m'), circle.describe('cm', 2), String(circle.round()));
  for (const it of [new Base(), new Other()]) {
    lines.push(`${it.read()} ${it.twice()}`);
  }
  return lines.join('\n');
}

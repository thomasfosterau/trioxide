// Classes with generator methods and `[Symbol.iterator]()`, whose instances are structs.

class Range {
  constructor(
    readonly from: number,
    readonly to: number,
  ) {}

  *[Symbol.iterator](): Generator<number> {
    for (let i = this.from; i < this.to; i++) yield i;
  }

  *pairs(step: number): Generator<[number, number], string> {
    for (const i of this) yield [i, i * step];
    return `${this.from}..${this.to}`;
  }
}

// What is iterated over is an array's iterator.
class Bag {
  #items: string[] = [];

  add(item: string): this {
    this.#items.push(item);
    return this;
  }

  [Symbol.iterator](): Iterator<string> {
    return this.#items[Symbol.iterator]();
  }

  *shouted() {
    yield* this;
    for (const item of this) yield item.toUpperCase();
  }
}

// One with an iterator of its own, which says when it is closed.
class Countdown {
  constructor(private start: number) {}

  [Symbol.iterator](): Iterator<number> {
    let left = this.start;
    return {
      next: () => (left > 0 ? { done: false, value: left-- } : { done: true, value: undefined }),
      return: () => {
        console.log("closed at", left);
        return { done: true, value: undefined };
      },
    };
  }
}

// An instance is its own iterator.
class Steps implements IterableIterator<number> {
  private at = 0;
  constructor(private count: number) {}
  next(): IteratorResult<number> {
    return this.at < this.count
      ? { done: false, value: this.at++ }
      : { done: true, value: undefined };
  }
  [Symbol.iterator]() {
    return this;
  }
}

abstract class Shape {
  abstract [Symbol.iterator](): Generator<string>;
  describe() {
    return [...this].join("+");
  }
}
class Square extends Shape {
  constructor(private side: number) {
    super();
  }
  *[Symbol.iterator]() {
    for (let i = 0; i < 4; i++) yield `s${this.side}`;
  }
}
class Dot extends Shape {
  *[Symbol.iterator]() {
    yield "dot";
  }
}

class Feed {
  constructor(private parts: string[]) {}
  async *[Symbol.asyncIterator]() {
    for (const part of this.parts) {
      await null;
      yield part;
    }
  }
  async *twice() {
    yield* this;
    yield* this;
  }
}

class Failing {
  constructor(private at: number) {}
  *[Symbol.iterator]() {
    try {
      for (let i = 0; ; i++) {
        if (i === this.at) throw new Error(`failed at ${i}`);
        yield i;
      }
    } finally {
      console.log("cleaned up", this.at);
    }
  }
}

function sum(...values: number[]): number {
  let total = 0;
  for (const value of values) total += value;
  return total;
}

function find(range: Range, wanted: number): string {
  for (const value of range) {
    if (value === wanted) return `found ${value}`;
  }
  return "not found";
}

function countdown() {
  for (const value of new Countdown(5)) {
    if (value === 3) break;
    console.log(value);
  }
  const [first, second] = new Countdown(9);
  console.log(first, second);
}

export async function main(): Promise<void> {
  const range = new Range(2, 6);
  for (const value of range) console.log(value);
  console.log([...range], [0, ...range, 9].length, sum(...range), Math.max(...range));
  console.log(Array.from(range), Array.from(range, (it) => it * 2), new Set(range).size);
  console.log(find(range, 4), find(range, 40));
  const pairs = range.pairs(10);
  let step = pairs.next();
  while (!step.done) {
    console.log(step.value);
    step = pairs.next();
  }
  console.log(step);
  console.log(new Map(range.pairs(3)).get(4), Object.fromEntries(range.pairs(2)));
  const [a, , b, ...rest] = range;
  console.log(a, b, rest);
  const iterator = range[Symbol.iterator]();
  console.log(iterator.next(), iterator.return(7), iterator.next());

  const bag = new Bag().add("x").add("y");
  console.log([...bag], [...bag.shouted()]);
  bag.add("z");
  console.log(await Promise.all(bag));

  countdown();

  const steps = new Steps(3);
  console.log(steps.next());
  for (const value of steps) console.log("step", value);

  const shapes: Shape[] = [new Square(2), new Dot(), new Square(3)];
  for (const shape of shapes) {
    console.log(shape.describe());
    for (const part of shape) {
      console.log(part);
      break;
    }
  }

  const feed = new Feed(["one", "two"]);
  for await (const part of feed) console.log(part);
  for await (const part of feed.twice()) console.log("twice", part);

  try {
    for (const value of new Failing(2)) console.log(value);
  } catch (error) {
    console.log((error as Error).message);
  }
  for (const value of new Failing(5)) {
    console.log(value);
    if (value === 1) break;
  }
  const ranges = new Map([["a", range]]);
  for (const name of ["a", "b"]) {
    try {
      const range = ranges.get(name)!;
      for (const value of range) console.log(name, value);
    } catch (error) {
      console.log((error as Error).message);
    }
    try {
      console.log(name, sum(...ranges.get(name)!));
    } catch (error) {
      console.log("not iterable", error instanceof TypeError);
    }
  }
  try {
    const values = new Failing(1)[Symbol.iterator]();
    console.log(values.next().value, values.throw(new Error("thrown")));
  } catch (error) {
    console.log((error as Error).message);
  }
}

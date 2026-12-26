// Objects made with the prototype of another, which have its methods without its constructor.

class Failure {
  code: number;
  constructor(code: number) {
    this.code = code;
  }
  text(): string {
    return `code ${this.code}`;
  }
}
class Broken extends Error {
  code: number;
  constructor(code: number) {
    super("broken");
    this.code = code;
  }
  text(): string {
    return `code ${this.code}`;
  }
}
function cloneAny(it: any): any {
  return Object.assign(Object.create(Object.getPrototypeOf(it)), it);
}
function errors(): void {
  for (const make of [() => new Failure(3), () => new Broken(4)]) {
    try {
      throw make();
    } catch (error) {
      if (error instanceof Failure || error instanceof Broken) {
        console.log(error.text());
        const copy = cloneAny(error);
        copy.code++;
        console.log(
          copy.text(),
          copy instanceof Failure,
          copy instanceof Broken,
          error.text(),
        );
      }
    }
  }
}

class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
  sum(): number {
    return this.x + this.y;
  }
}

function clone<T extends object>(it: T): T {
  return Object.assign(Object.create(Object.getPrototypeOf(it)), it);
}

function cloneInSteps(it: any): any {
  const prototype = Object.getPrototypeOf(it);
  const made = Object.create(prototype);
  for (const key of Object.keys(it)) made[key] = it[key];
  return made;
}

interface Counter {
  value: number;
  add(by: number): number;
}

function counter(value: number): Counter {
  return {
    value,
    add(by) {
      this.value += by;
      return this.value;
    },
  };
}

export function main(): void {
  const point = new Point(1, 2);
  point.x = 5;
  const copy = clone(point);
  copy.x = 10;
  console.log(
    point.sum(),
    copy.sum(),
    copy instanceof Point,
    cloneInSteps(point).sum(),
  );
  const list = [1, 2, 3].map((it) => it * 2);
  console.log(
    clone({ a: list }).a.length,
    Object.getPrototypeOf(clone(list)) === Array.prototype,
  );
  const first = counter(1);
  first.add(1);
  const second = clone(first);
  second.add(5);
  const third = cloneInSteps(first);
  console.log(first.value, second.value, third.add(3), first.value);
  errors();
}

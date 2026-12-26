// Functions inside others, and in constants, that are only called.
const square = (x: number) => x * x;
const half = function (x: number) {
  return x / 2;
};

function captures(n: number, label: string) {
  let total = 0;
  const seen: string[] = [];
  function add(x: number) {
    total += square(x);
    seen.push(label + x);
  }
  const both = (a: number, b: number) => {
    add(a);
    add(b);
  };
  for (let i = 0; i < n; i++) both(i, half(i));
  return `${total} ${seen.join()}`;
}

function recursive(n: number) {
  function fib(i: number): number {
    return i < 2 ? i : fib(i - 1) + fib(i - 2);
  }
  const isEven = (i: number): boolean => (i === 0 ? true : isOdd(i - 1));
  const isOdd = (i: number): boolean => (i === 0 ? false : isEven(i - 1));
  return [fib(n), isEven(n), isOdd(n)];
}

// The dead zone of a captured variable is checked where the function is called.
function early() {
  let seen = 0;
  function read() {
    for (let i = 0; i < 1; i++) seen++;
    return later;
  }
  try {
    console.log(read());
  } catch (error) {
    console.log(String(error));
  }
  const later = 5;
  console.log(read(), seen);
}

// So is that of the function itself.
function earlyConstant() {
  try {
    console.log(next(1));
  } catch (error) {
    console.log(String(error));
  }
  const next = (x: number) => x + 1;
  console.log(next(1));
}

function indirectlyEarly() {
  const outer = () => inner();
  try {
    console.log(outer());
  } catch (error) {
    console.log(String(error));
  }
  const inner = () => "inner";
  console.log(outer());
}

// Each round of a loop has its own variables.
function loops() {
  const kept: (() => number)[] = [];
  for (let i = 0; i < 3; i++) {
    let own = i * 10;
    const bump = () => {
      own += i;
    };
    bump();
    bump();
    kept.push(() => own);
  }
  return kept.map((f) => f());
}

// Captured through several functions, and through closures that are objects.
function deep(prefix: string) {
  let count = 0;
  const outer = (a: string) => {
    const middle = (b: string) => {
      const inner = (c: string) => {
        count++;
        return prefix + a + b + c;
      };
      return inner("1") + inner("2");
    };
    return [3, 4].map((x) => middle(String(x))).join("|");
  };
  const later = () => outer("z") + count;
  return [outer("y"), later, count] as const;
}

class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
  // Uses `this` through an arrow function, so that one stays an object.
  sum() {
    const add = (z: number) => this.x + this.y + z;
    return add(1);
  }
}
function instances() {
  const origin = new Point(1, 2);
  const list = [1, 2, 3];
  const distance = (to: Point) => Math.hypot(to.x - origin.x, to.y - origin.y);
  const at = (index: number) => list[index];
  const move = (by: number) => {
    origin.x += by;
    list.push(by);
  };
  move(3);
  return [distance(new Point(1, 6)), at(3), at(9), origin.sum()];
}

// Ones that are used in another way.
function used() {
  function named(a: number, b: number) {
    return a + b;
  }
  const constant = (a: number) => a;
  constant(1);
  let changed = (a: number) => a + 1;
  changed(1);
  changed = (a) => a + 2;
  return [named.length, named(1, 2), constant.name, changed(1), typeof named];
}

function missing(this: unknown) {
  function own() {
    return arguments.length;
  }
  const none = (a?: number, b?: string) => `${a} ${b}`;
  const nothing = () => {};
  const maybe = (x: number) => {
    if (x > 1) return x;
  };
  return [own(), none(), none(1), nothing(), maybe(1), maybe(2)];
}

function throws(message: string) {
  const fail = () => {
    throw new RangeError(message);
  };
  try {
    fail();
  } catch (error) {
    return (error as Error).message;
  }
}

function mutatedParameter(n: number) {
  const next = () => n++;
  next();
  next();
  return n;
}

function cases(x: number) {
  switch (x) {
    case 0:
      const zero = () => {
        for (let i = 0; i < 1; i++) x++;
        return "zero";
      };
      return zero();
    default:
      try {
        return zero();
      } catch (error) {
        return String(error);
      }
  }
}

function* generated(n: number) {
  const twice = (x: number) => x * 2;
  for (let i = 0; i < n; i++) yield twice(i);
}

async function waits(n: number) {
  const next = (x: number) => x + n;
  await null;
  return next(await 1);
}

// Closures of lists' methods that call them, and the other way around.
function lists(limit: number) {
  const numbers = [5, 3, 8, 1];
  const points = [new Point(1, 2), new Point(3, 4)];
  const big = (x: number) => {
    for (const y of numbers) if (y > limit && x > y) return true;
    return false;
  };
  const count = () => numbers.filter((x) => big(x)).length;
  const furthest = (by: number) => {
    let most = 0;
    points.forEach((it) => {
      if (it.x * by > most) most = it.x * by;
    });
    return most;
  };
  const kept = new Map([["a", 1]]);
  kept.forEach((value, key) => {
    if (big(value + 9)) kept.set(key, count());
  });
  return [count(), furthest(2), points.some((it) => big(it.y + 4)), kept];
}

// A class made anew by every call.
function classes(name: string) {
  const make = (by: number) => {
    class Local {
      value = by;
      text() {
        return name + this.value;
      }
    }
    return new Local().text();
  };
  return make(1) + make(2);
}

// Patterns, default values and other calls keep one an object.
function others() {
  const pattern = ({ a }: { a: number }) => a;
  const byDefault = (a = 2) => a;
  const rest = (...all: number[]) => all.length;
  const spread = (a: number, b: number) => a - b;
  const chained = (a: number) => a;
  const pair: [number, number] = [5, 2];
  return [pattern({ a: 1 }), byDefault(), rest(1, 2), spread(...pair), chained?.(3)];
}

// Numbers that only such functions change need no binding on the heap.
function changes(start: number, isOn: boolean) {
  let total = 0;
  let last: number | undefined;
  let text = "";
  const step = (x: number) => {
    total += x;
    start -= 1;
    isOn = !isOn;
    last = isOn ? x : undefined;
    text += x;
    return total++;
  };
  let sum = total + step(5) * total;
  sum += step(sum);
  for (let i = 0; i < 6; i++) {
    const skip = () => (i += 2);
    if (i % 2 === 1) sum += skip();
    step(i);
  }
  const old = total++ + --total;
  let escaped = 1;
  const change = () => {
    escaped *= 2;
  };
  change();
  const reader = () => escaped;
  change();
  return [total, start, isOn, last, text, sum, old, reader, reader()];
}

/** A function in a block that needs nothing from around it, next to a closure that needs it. */
function sameNames(numbers: any) {
  const results = [];
  for (const offset of [1, 2]) {
    function isSmall(n: number) {
      return n < 3;
    }
    const find = () => numbers.findLast(isSmall) + offset;
    results.push(find(), numbers.find(isSmall));
  }
  return results;
}

export async function main() {
  console.log(captures(4, "x"));
  console.log(recursive(15));
  early();
  earlyConstant();
  indirectlyEarly();
  console.log(loops());
  {
    const [text, later, count] = deep("p");
    console.log(text, count, later(), later());
  }
  console.log(instances());
  console.log(used());
  console.log(missing());
  console.log(throws("failed"));
  console.log(mutatedParameter(5));
  console.log(cases(0), cases(1));
  console.log([...generated(4)]);
  console.log(await waits(4));
  console.log(lists(2));
  console.log(classes("c"));
  console.log(others());
  console.log(changes(9, true));
  console.log(sameNames([1, 2, 3]));
}

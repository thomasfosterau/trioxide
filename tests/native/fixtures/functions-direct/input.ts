// Top-level functions that are only called can be called without their objects, and take and
// return unboxed numbers and booleans. None of that may show.
function fib(n: number): number {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}

function isEven(n: number): boolean {
  if (n === 0) return true;
  else return isOdd(n - 1);
}
function isOdd(n: number): boolean {
  if (n === 0) return false;
  else return isEven(n - 1);
}

// Sometimes returns nothing.
function perhaps(n: number): number | undefined {
  if (n > 1) return n;
}

// Missing arguments are `undefined`, even where every other call passes a number.
function optional(a: number, b?: number): string {
  return `${a} ${b}`;
}
function sum(a: number, b?: any): number {
  return a + b;
}

// Parameters that are assigned, by the function or by a closure.
function countdown(n: number): string {
  let text = '';
  while (n > 0) text += n--;
  return text;
}
function retyped(value: any): any {
  value = `${value}!`;
  return value;
}
function counter(start: number): () => number {
  return () => start++;
}

// Returns from inside of statements that have something to do afterwards.
const log: string[] = [];
function finish(n: number): number {
  try {
    if (n > 1) return n * 2;
    if (n < 0) throw new RangeError('negative');
    return -0;
  } catch {
    return NaN;
  } finally {
    log.push(`finish ${n}`);
  }
}
function overridden(n: number): number {
  try {
    return n;
  } finally {
    if (n === 1) return 100;
  }
}
function isPresent(items: Iterable<number>, wanted: number): boolean {
  for (const item of items) {
    if (item === wanted) return true;
  }
  return false;
}

// Called directly, and also used as a value.
function twice(n: number): number {
  return n * 2;
}
function apply(f: (n: any) => any, value: any): any {
  return f(value);
}

// These need what only a call through the object has.
function argumentCount(..._: unknown[]): number {
  return arguments.length;
}
function receiver(this: unknown): string {
  return typeof this;
}

function pair(a: any, b: any): string {
  return `${a},${b}`;
}

// The type of what these return depends only on themselves.
function forever(n: number): any {
  return n > 3 ? forever(n - 1) : never(n);
}
function never(n: number): any {
  return n > 0 ? forever(n - 1) : 'done';
}

function deep(n: number): number {
  return deep(n + 1) + 1;
}
function depth(n: number): number {
  return n === 0 ? 0 : 1 + depth(n - 1);
}

function* values(): Generator<number> {
  try {
    yield 1;
    yield 2;
  } finally {
    log.push('closed');
  }
}

export function exported(n: number): number {
  return n + 1;
}

export function main(): void {
  console.log(fib(20), isEven(10), isOdd(10), typeof isEven(3));
  console.log(perhaps(2), perhaps(1), typeof perhaps(1));
  console.log(optional(1, 2), optional(1), sum(1, 2), sum(1), sum(1, 'x'));
  console.log(countdown(5), retyped(1), retyped('a'));
  const next = counter(5);
  console.log(next(), next(), counter(1)());
  console.log(finish(4), Object.is(finish(1), -0), finish(-1), overridden(1), overridden(2), log);
  console.log(isPresent(values(), 1), isPresent([1, 2], 3), log);
  console.log(twice(4), [1, 2].map(twice), apply(twice, '21'), twice.name, twice.length, twice === twice);
  console.log(argumentCount(1, 2, 3), receiver());
  let x: any = 1;
  console.log(pair(x, (x = 2)), pair((x = 'a'), x), pair(x++, x), pair(x, x));
  let object: any = { x };
  console.log(pair(object.x, (object = { x: 'later' }).x));
  console.log(forever(10), never(2), exported(1));
  try {
    console.log(deep(0));
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
  console.log(depth(5000), [5000].map((n) => depth(n)));
  try {
    pair(1, missing.x);
  } catch (error) {
    console.log((error as Error).message);
  }
}
const missing: any = undefined;

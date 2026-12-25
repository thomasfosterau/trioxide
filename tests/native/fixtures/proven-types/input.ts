// Values the analysis proves to be numbers or booleans become `f64` and `bool`, and values that
// only have such a declared type don't.

class Counter {
  n = 0;
  on = false;
  late: number | undefined;
  text: string | number = 1;
  #hidden = 5;
  step(by: number): number {
    this.n += by;
    this.n -= 0.5;
    this.n *= 2;
    this.on = !this.on;
    this.#hidden++;
    return this.on ? this.n++ : --this.n;
  }
  hidden(): number {
    return this.#hidden--;
  }
  odd(): unknown[] {
    const before = this.late;
    this.late!++;
    const nan = this.late;
    this.late ??= 3;
    this.late = 4;
    this.late ||= 9;
    (this.text as number)++;
    (this.text as string) += 'x';
    return [before, nan, this.late, this.text];
  }
}

function overwritten(limit: number, ...rest: number[]): number {
  let total = 0;
  for (let i = 0; i < limit; i++) total += rest[i];
  return total;
}

function missing(a?: number, b = 2): string {
  return `${a} ${b} ${a! + b} ${typeof a}`;
}

function branches(which: number): unknown {
  let value;
  if (which > 1) value = 1;
  else if (which > 0) value = 2;
  return value;
}

function hoisted(flag: boolean): unknown {
  if (flag) var inner = 7;
  const seen = inner!;
  var inner = 8;
  return [seen, inner];
}

let shared = 0;
const bump = () => ++shared + shared++ + shared;

function order(): number[] {
  let x = 1;
  const a = x + (x = 10) + x++ * (x -= 2);
  const box = { v: 3 };
  const b = box.v + (box.v = 20) + box.v++ * (box.v -= 2);
  return [a, x, b, box.v];
}

function caught(): unknown {
  let n = 1;
  try {
    n = 2;
    JSON.parse('{');
    n = 3;
  } catch (error) {
    return [n, error instanceof SyntaxError];
  }
  return n;
}

function* numbers(count: number): Generator<number, boolean, number> {
  let sum = 0;
  for (let i = 0; i < count; i++) sum += (yield i * 2) ?? 1;
  return sum > 2;
}

export function main(): void {
  const counters = [new Counter(), new Counter()];
  for (let i = 0; i < 5; i++) console.log(counters[i % 2].step(i), counters[0].hidden());
  console.log(counters[1].odd(), counters[1].n, counters[1].on);
  console.log(overwritten(3, 1, 2, 3), overwritten(3, 1), overwritten(0));
  console.log(missing(), missing(1), missing(1, 5), missing(undefined, undefined));
  console.log(branches(2), branches(1), branches(0));
  console.log(hoisted(true), hoisted(false));
  console.log(bump(), bump(), shared);
  console.log(order(), caught());
  const it = numbers(2);
  console.log(it.next(), it.next(4), it.next(5), it.next());

  // Declared as numbers, but not numbers.
  const wrong = JSON.parse('{"a":"1","b":null,"c":true}') as unknown as { a: number; b: number; c: number };
  wrong.b += 1;
  wrong.c++;
  console.log(wrong.a + 1, wrong.a * 2, wrong.b, wrong.c, wrong.a === 1);
  const list = [1, 2, 3];
  let sum = 0;
  for (let i = 0; i <= list.length; i++) sum += list[i];
  console.log(sum, list[1] > 1 && list[2] < 3, -list[0], +list[5]);
  list.length = 5;
  console.log(list[4] + 1, list[4] === undefined);
  const holder: { n: number; big: bigint } = { n: 1, big: 1n };
  holder.big++;
  holder.big += 2n;
  Object.defineProperty(holder, 'n', { get: () => 'got', set() {} });
  console.log(holder.n + 1, ++holder.n, holder.big);
  const proto = Object.create({ inherited: 1 }) as { inherited: number };
  proto.inherited++;
  console.log(proto.inherited, Object.keys(proto), -0 * counters[0].n, Object.is(-0 * 1, -0));
}

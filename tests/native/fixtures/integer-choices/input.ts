/** Numbers that are chosen, limited or rounded, which are integers if what they come from is. */
export function main(): void {
  choices(5, 0);
  choices(-5, 3);
  limits(7, -3);
  limits(-7, 200);
  quotients(-7, 2);
  quotients(7, 1000);
  quotients(-Number.MAX_SAFE_INTEGER, 3);
  zeros(3);
  remainders();
  inlined([3, 8, 12, -4, 0], 5);
  firsts(1);
  firsts(20);
  repeated(4);
}

/** Tells `-0` from `0`. */
function show(...values: (number | undefined)[]): void {
  console.log(values.map((it) => (Object.is(it, -0) ? "-0" : String(it))).join(" "));
}

function choices(n: number, other: number): void {
  let sum = 0;
  for (let i = 0; i < 10; i++) {
    sum += i % 2 === 0 ? i : -i;
    sum += (i > 4 ? n : other) || 1;
    sum += i && other;
    sum = (sum++, sum);
  }
  let last = 0;
  const same = (last = n) + last;
  show(sum, same, n > 0 ? n : 0.5, n > 0 ? -0 : n, (n > 0 && n) || -1, other || n, other ? n : NaN);
}

function limits(n: number, other: number): void {
  show(Math.min(n, other), Math.max(n, other), Math.max(n, other, 5), Math.min(n, 1.5));
  show(Math.abs(n), Math.sign(n), Math.sign(other), Math.floor(n), Math.ceil(n), Math.round(n));
  show(Math.max(0, Math.min(n, 5)), Math.min(n + 7, -0), Math.max(n, NaN), Math.trunc(n));
  show(Math.abs(n) % 4, Math.max(-5, n) * 2, Math.abs(Number.MIN_SAFE_INTEGER) + n);
}

function quotients(n: number, size: number): void {
  show(Math.floor(n / size), Math.trunc(n / size), Math.floor(n / 2), Math.trunc(n / 2));
  show(Math.floor(n / -2), Math.floor(n / 0), Math.floor(n / 0.5), Math.floor((n % 5) / size));
  let steps = 0;
  for (let at = -20; at < 20; at++) steps += Math.floor(at / 7) * 10 + Math.floor(at / 4);
  show(steps);
}

/** Integers whose results can be `-0`. */
function zeros(n: number): void {
  for (let i = -n; i <= n; i++) {
    show(i % n, -i, i * -1, Math.trunc(i / 5), Math.round(i / 5), Math.ceil(i / 5), i % n === 0 ? 0 : i);
  }
}

function remainders(): void {
  const parsed: number[] = JSON.parse(
    "[7, -7, 0, -0, 2.5, -2.5, 4294967295, 4294967296, 9007199254740991, 9007199254740993, 1e300, -1e300]",
  );
  for (const x of parsed) show(x % 7, x % 2, x % -3, x % 4294967296, x % 0.5, x % 0, x % 1e300);
  for (const y of parsed) show(100 % y, -100 % y, 9007199254740991 % y, 0.5 % y, Infinity % y);
}

function wrap(value: number, size: number): number {
  const rest = value % size;
  return rest < 0 ? rest + size : rest;
}

function next(n: number): number {
  return n % 2 === 0 ? n / 2 : 3 * n + 1;
}

function small(n: number): number | undefined {
  return n > 5 ? undefined : n;
}

function name(n: number | undefined): string {
  return n === undefined ? "none" : `${n + 1}`;
}

/** Small functions become part of others, and their parameters variables. */
function inlined(list: number[], size: number): void {
  let sum = 0;
  for (let i = -3; i < 30; i++) sum += wrap(i, size) + wrap(i * 3, 7);
  let steps = 0;
  for (let n = 27; n !== 1; n = next(n)) steps++;
  show(sum, steps);
  for (const it of list) {
    console.log(name(small(it)), name(it), wrap(it, size), small(it) ?? wrap(-it, size));
  }
}

/** Variables that get their first value later, or perhaps not. */
function firsts(n: number): void {
  let always;
  if (n > 5) always = n;
  else always = -n;
  let maybe: number | undefined;
  if (n > 5) maybe = n * 2;
  let either: number | undefined;
  if (n > 5) {
    either = small(n);
  } else {
    either = n;
  }
  let thrown: number;
  try {
    if (n > 5) throw new Error("large");
    thrown = n;
  } catch {
    thrown = -1;
  }
  let flag;
  flag = n > 5;
  let big;
  big = BigInt(n);
  let mixed;
  if (n > 5) mixed = n;
  else mixed = "small";
  let late: number | undefined;
  const read = (): number | undefined => late;
  const before = read();
  late = n;
  console.log(always, maybe, either, thrown, flag, big * 3n, mixed, before, read());
}

function repeated(count: number): void {
  const seen: string[] = [];
  for (let i = 0; i < count; i++) {
    let kept: number | undefined;
    if (i % 2 === 1) kept = i;
    let size;
    switch (i) {
      case 0:
        size = 10;
        break;
      case 1:
        break;
      default:
        size = i;
    }
    outer: {
      let inner;
      if (i === 2) break outer;
      inner = i * 2;
      seen.push(`inner ${inner}`);
    }
    seen.push(`${kept} ${size}`);
  }
  console.log(seen.join(", "));
}

// Declarations that take objects apart which can be Rust structs.

interface Point {
  x: number;
  y: number;
  label?: string;
}

interface Segment {
  from: Point;
  to: Point | undefined;
  tag: string | null;
}

class Cell {
  value = 1;
  next: Cell | undefined = undefined;
}

function segment(size: number, open: boolean): Segment {
  return { from: { x: size, y: size + 1 }, to: open ? undefined : { x: 0, y: 0, label: 'end' }, tag: null };
}

function length(it: Segment): number {
  const { from, to = { x: 100, y: 100 } } = it;
  const { x, y: height } = from;
  let { x: right, label = 'unlabelled' } = to;
  right += 1;
  console.log(label);
  return Math.abs(right - x) + Math.abs(to.y - height);
}

function closures(it: Point): () => string {
  let { x, y, label = `made up ${x + y}` } = it;
  return () => {
    x++;
    return `${x} ${y} ${label}`;
  };
}

function cells(): number {
  const first = new Cell();
  const second = new Cell();
  second.value = 5;
  first.next = second;
  const { value, next } = first;
  const { next: last = new Cell() } = second;
  last.value += 10;
  return value + (next ? next.value : 0) + last.value + (second.next === undefined ? 0.5 : 0);
}

const top = { deep: { count: 1 }, name: 'top' };
const { deep, name } = top;

function bump(): number {
  deep.count++;
  return top.deep.count;
}

function pick(index: number): Point | undefined | null {
  if (index === 0) return { x: 1, y: 2 };
  if (index === 1) return undefined;
  return null;
}

function fails(index: number): void {
  const it = pick(index);
  try {
    const { y, x } = it!;
    console.log(x, y);
  } catch (error) {
    console.log(String(error));
  }
}

// These keep objects.
function kept(): void {
  const whole = { a: 1, b: { c: 2 }, d: 3 };
  const { a, ...rest } = whole;
  console.log(a, rest);
  const nested = { b: { c: 2 } };
  const {
    b: { c },
  } = nested;
  console.log(c);
  const printed = { inner: { z: 1 } };
  const { inner } = printed;
  console.log(inner);
  const wide = { p: 1 } as any;
  const { p, toString: text, q = 'default' } = wide;
  console.log(p, typeof text, q);
  var { v } = { v: { w: 1 } };
  console.log(v.w);
}

export function main(): void {
  console.log(length(segment(3, true)), length(segment(4, false)));
  const next = closures({ x: 1, y: 2 });
  next();
  console.log(next(), closures({ x: 1, y: 2, label: 'given' })());
  console.log(cells(), bump(), name);
  for (let index = 0; index < 3; index++) fails(index);
  kept();
}

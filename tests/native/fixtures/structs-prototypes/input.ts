// A program that compares prototypes and names them can still have structs: nothing here can
// change what objects inherit.

const names = Object.getOwnPropertyNames(Object.prototype).sort().join();

function isPlain(thing: object): boolean {
  const proto = Object.getPrototypeOf(thing);
  return (
    proto === Object.prototype ||
    proto === null ||
    Object.getPrototypeOf(proto) === null ||
    Object.getOwnPropertyNames(proto).sort().join() === names
  );
}

function kind(thing: unknown): string {
  const type = Object.prototype.toString.call(thing).slice(8, -1);
  switch (type) {
    case 'Object':
      return 'an object';
    case 'Array':
      return 'an array';
    default:
      return type;
  }
}

function isSafe(key: string): boolean {
  return !(key === '__proto__' || key === 'constructor' || 'prototype' === key);
}

const symbol = Symbol.for('structs-prototypes');
(globalThis as any)[symbol] ??= { count: 1 };
(globalThis as any)[symbol].count++;

function typed(name: string, length: number): unknown {
  const Constructor = (globalThis as any)[name];
  return length > 2 ? new Constructor(length) : new (globalThis as any)[name](1);
}

class Point {
  x: number;
  constructor(x: number) {
    this.x = x;
  }
}

export function main(): void {
  const points: { x: number; y: number }[] = [];
  for (let i = 0; i < 4; i++) points.push({ x: i, y: i * 2 });
  let sum = 0;
  for (const { x, y } of points) sum += x * y;
  console.log(sum, points.length);

  console.log(isPlain({}), isPlain([]), isPlain(Object.create(null)), isPlain(new Map()));
  console.log(kind({}), kind([]), kind(null), kind(new Date(0)));
  // Such names as data could lead to a prototype, if the program had them in its text.
  console.log(['a', '__PROTO__', 'Constructor'].filter((it) => isSafe(it.toLowerCase())).join());
  console.log((globalThis as any)[symbol].count, typed('Uint8Array', 3), typed('Float64Array', 1));
  const date: object = new Date(0);
  console.log(date.constructor === Date, date.constructor === Object, new Point(3).x);
}

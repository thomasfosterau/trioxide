// `JSON.stringify` of objects and arrays that can be structs, and those that can't.

interface Item {
  id: number;
  name: string;
  tags: string[];
  price?: number;
  parent: { id: number } | null;
}

function items(count: number): Item[] {
  const all: Item[] = [];
  for (let id = 0; id < count; id++) {
    const item: Item = {
      id,
      name: `Item "${id}" é\n\u2028`,
      tags: id % 2 === 0 ? [] : ['a', 'b\\c'],
      parent: id > 1 ? { id: id - 1 } : null,
    };
    all.push(item);
  }
  return all;
}

console.log(JSON.stringify(items(4)));
console.log(JSON.stringify({ ok: true, items: items(1), total: 0.1 + 0.2 }));

// Numbers that JSON writes in other ways.
const numbers = [0, -0, 1.5, -12, 1e21, 1e-7, NaN, Infinity, 2 ** 53, -(2 ** 60), 123456789012345];
console.log(JSON.stringify(numbers));
console.log(JSON.stringify({ zero: -0, none: NaN }));

// Holes and `undefined` are `null` in arrays, and left out of objects.
const flags = [true, false];
flags[4] = true;
console.log(JSON.stringify(flags));
const names: (string | undefined)[] = ['a', undefined, ''];
console.log(JSON.stringify(names), names.length);

function options(debug: boolean | undefined, level: number | undefined, name: string | undefined) {
  return { debug, level, name };
}
console.log(JSON.stringify(options(undefined, undefined, undefined)));
console.log(JSON.stringify(options(false, undefined, 'x')));
console.log(JSON.stringify(options(undefined, 3, undefined)));

// Values without a type of their own.
const anything: unknown[] = [1, 'two', null, undefined, () => 1, Symbol('s'), { a: [1] }];
console.log(JSON.stringify(anything));
function holder(value: unknown) {
  return { first: 1, value, last: 2 };
}
const date = new Date(0);
const custom = {
  toJSON(key: string) {
    return `key ${key}`;
  },
};
for (const value of [1, 'two', null, undefined, () => 1, Symbol('s'), { a: [1] }, date, custom]) {
  console.log(JSON.stringify(holder(value)));
}
console.log(JSON.stringify([[custom], [custom, custom]]));
try {
  console.log(JSON.stringify(holder(1n)));
} catch (error) {
  console.log(String(error));
}
const cyclic: { self?: unknown } = {};
cyclic.self = cyclic;
try {
  console.log(JSON.stringify(holder(cyclic)));
} catch (error) {
  console.log(String(error));
}

// Properties keep the order in which each object got them.
function ordered(which: number) {
  if (which === 0) {
    return { a: 1, c: 3 };
  }
  return which === 1 ? { a: 1, b: 2, c: 3 } : { b: 2, c: 3 };
}
console.log([0, 1, 2].map((which) => JSON.stringify(ordered(which))).join());
function other(which: boolean): { x: number; y: number } {
  return which ? { x: 1, y: 2 } : { y: 2, x: 1 };
}
console.log(JSON.stringify(other(true)), JSON.stringify(other(false)));

function late(more: boolean) {
  const object: { a: number; b?: number; c?: number } = { a: 1 };
  if (more) {
    object.c = 3;
  }
  object.b = 2;
  return object;
}
console.log(JSON.stringify(late(true)), JSON.stringify(late(false)));

// Spreading.
const defaults = { host: 'localhost', port: 80, secure: false };
const changed = { ...defaults, port: 8080, path: '/' };
console.log(JSON.stringify(changed));
console.log(JSON.stringify({ port: 1, ...defaults }));
function configure(given: { port?: number; host?: string }) {
  return { ...given, port: 1, secure: true };
}
console.log(JSON.stringify(configure({ host: 'a' })), JSON.stringify(configure({ port: 2, host: 'b' })));

// A type that contains itself.
interface Tree {
  value: number;
  children: Tree[];
}
const tree: Tree = { value: 1, children: [{ value: 2, children: [] }] };
console.log(JSON.stringify(tree));
const loop: Tree = { value: 1, children: [] };
loop.children.push(loop);
try {
  console.log(JSON.stringify(loop));
} catch (error) {
  console.log((error as Error).name);
}

// Classes, collections, and other uses of `JSON`.
class Point {
  x = 1;
  y = 2;
}
console.log(JSON.stringify(new Point()), JSON.stringify([new Point()]));
console.log(JSON.stringify(new Map([[1, 2]])), JSON.stringify({ set: new Set([1]) }));
const indented = { a: 1, b: [1, 2] };
console.log(JSON.stringify(indented, null, 2));
const pages = [
  { title: 'a', empty: [] as number[], none: {}, any: { list: [1, { deep: [] }] } as unknown },
  { title: 'b', empty: [1], none: {}, any: undefined },
];
console.log(JSON.stringify(pages, null, 2));
console.log(JSON.stringify(pages, null, '\t'));
console.log(JSON.stringify(pages, null, 0) === JSON.stringify(pages), JSON.stringify([1], null, 1.9));
function maybe(which: number): { a: number } | null | undefined {
  return which === 0 ? { a: 1 } : which === 1 ? null : undefined;
}
console.log(JSON.stringify(maybe(0)), JSON.stringify(maybe(1)), JSON.stringify(maybe(2)));
const text = JSON.stringify({ length: 'four' });
console.log(text.length, text.toUpperCase());
{
  const JSON = { stringify: (value: { a: number }) => `mine ${value.a}` };
  console.log(JSON.stringify({ a: 1 }));
}

// All of it runs when the module is evaluated.
export function main(): void {}

// Objects and arrays that are frozen, sealed or can't get more properties.

function attempt(name: string, change: () => unknown, hasMessage = true) {
  try {
    console.log(name, change());
  } catch (error) {
    // Node words some errors differently.
    console.log(name, hasMessage ? (error as Error).message : (error as Error).name);
  }
}

function describe(it: any) {
  // For V8 a sealed array without elements is frozen, though its length can be assigned.
  const isOpen = Array.isArray(it) && it.length === 0 && Object.getOwnPropertyDescriptor(it, 'length')!.writable;
  console.log(
    isOpen || Object.isFrozen(it), Object.isSealed(it), Object.isExtensible(it),
    JSON.stringify(Object.getOwnPropertyDescriptors(it)), Reflect.ownKeys(it),
  );
}

const symbol = Symbol('own');

function objects(): any[] {
  let stored = 0;
  return [
    {},
    { a: 1, b: { c: 2 } },
    { a: 1, 3: 'three', 1: 'one' },
    { a: 1, get b() { return stored; }, set b(it) { stored = it; } },
    { a: 1, [symbol]: 2 },
    Object.defineProperty({ a: 1 }, 'hidden', { value: 5, writable: true }),
    Object.fromEntries(Array.from({ length: 70 }, (_, i) => ['key' + i, i]).slice(0, 70)),
  ];
}

function arrays(): any[] {
  const sparse: any[] = [1, 2];
  sparse[100000] = 3;
  const tagged: any = Object.assign([1, 2], { raw: 'raw' });
  const accessor: any = Object.defineProperty([1, 2, 3], 1, { get: () => 'got' });
  class Stack extends Array {}
  return [[], [1, { a: 2 }, 'three'], [1, , 3], tagged, accessor, Stack.of(4, 5), sparse];
}

function change(it: any) {
  attempt('assign', () => ((it.a = 5), it.a));
  attempt('setter', () => ((it.b = 7), typeof it.b));
  attempt('add', () => ((it.other = 5), it.other));
  attempt('delete', () => delete it.a);
  attempt('delete missing', () => delete it.missing);
  attempt('define the same', () => Object.defineProperty(it, 'a', { value: it.a }) === it);
  attempt('define', () => Object.defineProperty(it, 'a', { value: 'new' }) === it);
  attempt('attribute', () => Object.defineProperty(it, 'a', { enumerable: false }) === it);
  attempt('prototype', () => Object.setPrototypeOf(it, null) === it);
  attempt('reflect', () => [Reflect.set(it, 'a', 9), Reflect.deleteProperty(it, 'a'), Reflect.defineProperty(it, 'z', {})]);
  attempt('copy', () => ({ ...it, a: 'copy' }).a);
}

function changeList(it: any) {
  attempt('assign', () => ((it[0] = 5), it[0]));
  attempt('append', () => ((it[it.length] = 5), it.length));
  attempt('delete', () => delete it[0]);
  attempt('delete missing', () => delete it[50]);
  attempt('length', () => ((it.length = 0), it.length), false);
  attempt('same length', () => Object.defineProperty(it, 'length', { value: it.length }) === it);
  attempt('define the same', () => Object.defineProperty(it, 0, { value: it[0] }) === it);
  attempt('define', () => Object.defineProperty(it, 0, { value: 'new' }) === it);
  attempt('push', () => it.push(1));
  attempt('push nothing', () => it.push());
  attempt('pop', () => it.pop());
  attempt('shift', () => it.shift());
  attempt('unshift', () => it.unshift(1, 2));
  attempt('splice', () => it.splice(0, 1));
  attempt('sort', () => it.sort());
  attempt('reverse', () => it.reverse());
  attempt('fill', () => it.fill(0));
  attempt('copyWithin', () => it.copyWithin(0, 1));
  attempt('reflect', () => [Reflect.set(it, 0, 9), Reflect.deleteProperty(it, 0), Reflect.defineProperty(it, 9, {})]);
  attempt('extend', () => ((it.name = 'list'), it.name));
}

function read(it: any) {
  const few = it.length < 100;
  console.log(it.length, it[0], it.at(-1), 1 in it, 7 in it, it.indexOf(3), it.includes(undefined), it.slice(0, 2));
  if (!few) return;
  console.log(it.map((x: any) => x), it.concat([9]), [...it], it.join(), JSON.stringify(it), Object.keys(it));
  console.log(structuredClone([...it]), it.toSorted(), it.filter(Boolean), Array.from(it), Math.max(...it.filter(Number)));
  const [first, ...rest] = it;
  console.log(first, rest, it);
  for (const index in it) console.log(index, it[index]);
}

// The same code runs with objects before and after they are frozen.
function reuse() {
  const set = (it: any, value: number) => {
    'use strict';
    it.count = value;
    return it.count;
  };
  const get = (it: any) => it.count + it.inherited;
  const base: any = { inherited: 1 };
  const all = Array.from({ length: 40 }, (_, i) => Object.assign(Object.create(base), { count: i }));
  let failed = 0;
  let sum = 0;
  for (let round = 0; round < 6; round++) {
    all.forEach((it, i) => {
      try {
        sum += set(it, i);
      } catch {
        failed++;
      }
      sum += get(it);
      if (i % 5 === round) Object.freeze(it);
      if (i % 7 === round) Object.seal(it);
    });
  }
  console.log(failed, sum, all.filter(Object.isFrozen).length, all.filter(Object.isSealed).length);
  Object.freeze(base);
  attempt('inherited', () => ((all[39].inherited = 2), all[39].inherited));
  attempt('frozen prototype', () => ((base.inherited = 2), base.inherited));
  const child = Object.create(base);
  attempt('read-only above', () => ((child.inherited = 2), child.inherited));
  console.log(get(all[0]));

  const listed = Object.create(Object.freeze(['a', 'b']));
  attempt('list above', () => ((listed[0] = 1), listed[0]), false);
  console.log(listed.length, listed[1]);
}

function cycles() {
  for (let i = 0; i < 2000; i++) {
    const list: any[] = [{ i }];
    list.push(list, { list });
    Object.freeze(list);
    const node: any = { list };
    node.self = node;
    Object.freeze(node);
  }
}

export function main() {
  for (const kinds of [objects, arrays]) {
    for (const restrict of [Object.freeze, Object.seal, Object.preventExtensions]) {
      console.log('---', restrict.name);
      for (const it of kinds()) {
        const isLarge = it.length > 100 || 'key0' in it;
        console.log(restrict(it) === it);
        if (isLarge) console.log(Object.isFrozen(it), Object.isSealed(it), Reflect.ownKeys(it).length);
        else describe(it);
        if (kinds === objects) {
          change(it);
          if (!isLarge) describe(it);
        } else {
          read(it);
          if (!isLarge) {
            changeList(it);
            describe(it);
          }
        }
      }
    }
  }
  // One after the other.
  const it = Object.freeze(Object.seal(Object.preventExtensions([1, 2] as any[])));
  describe(it);
  describe(Object.seal(Object.freeze([1, 2])));
  describe(Object.freeze(Object.freeze({ a: 1 })));
  describe(Object.freeze((a: number) => a));
  reuse();
  cycles();
}

// `arguments`, bound functions, subclasses, the functions that settle a promise, and arrays made
// from arrays: each has parts that are only made when something looks at them.
/* eslint-disable */
type Any = any;

const keep = (it: Any): Any => it;
const describe = (it: Any) =>
  Reflect.ownKeys(it).map((key) => {
    const own: Any = Reflect.getOwnPropertyDescriptor(it, key);
    const flags = ['writable', 'enumerable', 'configurable'].filter((name) => own[name]).join();
    const value = 'value' in own ? (typeof own.value === 'function' ? own.value.name : own.value) : 'accessor';
    return `${String(key)}=${value} (${flags})`;
  }).join('; ');
const attempt = (run: () => Any) => {
  try {
    return String(run());
  } catch (error: Any) {
    return `${error.name}: ${error.message}`;
  }
};

function all(..._: Any[]): Any {
  return keep(arguments);
}

function readArguments() {
  const some = all('a', { b: 1 }, 3);
  console.log(some.length, some[0], some[1].b, some[3], '1' in some, 5 in some, 'length' in some);
  console.log(describe(all(1, 'x')));
  console.log(describe(all()));
  console.log(some, all(), Object.prototype.toString.call(some));
  console.log(Object.keys(some).join(), JSON.stringify(some), [...some].length, Array.from(some).length);
  console.log(Array.prototype.slice.call(some, 1).length, Math.max.apply(null, all(3, 9, 4)));
  console.log(attempt(() => some.callee), attempt(() => some.missing), some.hasOwnProperty('0'));
}

function changeArguments() {
  const it = all(1, 2, 3);
  it[0] = 'first';
  it.length = 2;
  it.more = true;
  delete it[1];
  console.log(it.length, it[0], it[1], it[2], it.more, describe(it));
  const other = all(1, 2);
  Object.defineProperty(other, 0, { value: 'fixed', writable: false });
  console.log(attempt(() => { other[0] = 1; }), other[0], other[1], other.length);
  const frozen = Object.freeze(all(1));
  console.log(Object.isFrozen(frozen), attempt(() => { (frozen as Any)[0] = 2; }), attempt(() => { (frozen as Any).x = 2; }));
  const shorter = all(1, 2);
  delete shorter.length;
  console.log(shorter.length, shorter[1], Object.keys(shorter).join());
  const listed = [];
  for (const key in all('p', 'q')) listed.push(key);
  console.log(listed.join(), { ...all('p', 'q') });
  const itself: Any = all(1);
  itself.self = itself;
  console.log(all(itself)[0] === itself);
}

function sum(this: Any, a: number, b: number, c: number) {
  return `${this?.name} ${a} ${b} ${c}`;
}

function bindFunctions() {
  const bound: Any = keep(sum).bind({ name: 'one' });
  const more: Any = bound.bind({ name: 'two' }, 1, 2);
  console.log(bound(1, 2, 3), more(3, 4), describe(bound), describe(more));
  console.log(bound.name, more.name, more.length, 'prototype' in bound, more);
  console.log(describe(keep(sum).bind(null, 1, 2, 3, 4)), describe(keep((x: Any) => x).bind(null)));
  const named: Any = (a: Any) => a;
  Object.defineProperty(named, 'name', { value: 'renamed' });
  Object.defineProperty(named, 'length', { value: 7.9 });
  console.log(describe(named.bind(null, 1)));
  Object.defineProperty(named, 'name', { value: 3 });
  Object.defineProperty(named, 'length', { value: -Infinity });
  console.log(describe(named.bind(null)));
  Object.defineProperty(named, 'length', { value: Infinity });
  console.log(describe(named.bind(null, 1)));
  delete named.name;
  delete named.length;
  console.log(describe(named.bind(null)));
  const symbols: Any = { [Symbol('tag')]() {}, get got() { return 1; } };
  console.log(describe(symbols[Object.getOwnPropertySymbols(symbols)[0]].bind(null)));
  console.log(describe((Object.getOwnPropertyDescriptor(symbols, 'got') as Any).get.bind(null)));
  const changed = keep(sum).bind(null);
  changed.extra = 1;
  console.log(delete changed.name, changed.name === '', describe(changed));
  class Point {
    x: Any;
    y: Any;
    constructor(x: Any, y: Any) {
      this.x = x;
      this.y = y;
    }
  }
  const At: Any = keep(Point).bind(null, 1);
  console.log(new At(2), new At(3) instanceof Point, new At(3) instanceof At);
}

class Base {
  [key: string]: Any;
  constructor(a: Any) {
    this.a = a;
  }
  twice() {
    return this.a * 2;
  }
}

class Middle extends Base {
  field = 'field';
  constructor(a: Any, how: Any = '') {
    if (how === 'early') console.log(attempt(() => 'unreached'), this.a);
    if (how === 'never') return;
    if (how === 'instead') return { instead: true } as Any;
    if (how === 'number') return 5 as Any;
    super(a);
    if (how === 'again') super(a);
    for (let i = 0; i < 2; i++) this[`n${i}`] = i + this.twice();
    this.c = this.a;
    if (how === 'number after') return 5 as Any;
    if (how === 'undefined after') return undefined;
  }
}

class Last extends Middle {
  constructor(a: Any) {
    super(a);
    this.self = this;
    this.d = super.twice() + this.twice();
  }
}

class Shared extends Base {
  constructor(a: Any, before: boolean) {
    const read = () => this.a;
    const start = () => super(a);
    if (before) console.log(attempt(read));
    start();
    console.log(attempt(read), attempt(start));
  }
}

class Listed extends (keep(Array) as typeof Array) {
  constructor(...items: Any[]) {
    super();
    this.push(...items);
  }
}

function subclasses() {
  for (const how of ['', 'early', 'never', 'instead', 'number', 'again', 'number after', 'undefined after']) {
    console.log(how, attempt(() => JSON.stringify(new (keep(Middle))(2, how))));
  }
  const last = new (keep(Last))(4);
  console.log(last.self === last, last.d, Object.keys(last).join(), last instanceof Base);
  new (keep(Shared))(1, true);
  const listed = new (keep(Listed))(1, 2, 3);
  const doubled = listed.map((it: Any) => it * 2);
  console.log(doubled, doubled instanceof Listed, listed.slice(1), listed.slice(1) instanceof Listed);
  console.log((keep(Listed) as Any).from([1, 2]), (keep(Listed) as Any).from([1, 2], String));
}

async function promises() {
  const kept: Any[] = [];
  const first = new Promise((resolve: Any, reject: Any) => {
    kept.push(resolve, reject);
    resolve('first');
    reject('ignored');
    resolve('ignored');
  });
  console.log(await first, describe(kept[0]), describe(kept[1]), kept[0](1), attempt(() => new kept[0]()));
  const second = new Promise((_, reject) => { reject(new Error('second')); throw new Error('ignored'); });
  console.log(await second.catch((error) => error.message));
  const chained = new Promise((resolve) => resolve({ then: (done: Any, not: Any) => { not('refused'); done(1); } }));
  console.log(await chained.catch((reason) => reason));
  const own: Any = new Promise((resolve) => setTimeout(() => resolve(own)));
  console.log(await own.catch((error: Any) => error.message));
}

function arrays() {
  const list: Any = keep([1, 2, 3, 4]);
  const holes: Any = keep([1, , 3, ,]);
  console.log(list.map((it: Any, i: Any, all: Any) => it * i + all.length), list.slice(1, -1), list.slice(3, 1), list.slice());
  console.log(holes.map((it: Any) => it * 2), holes.slice(), holes.slice(1), Array.from(holes), 1 in holes.map(String));
  console.log(Array.from(list), Array.from(list, (it: Any, i) => it + i), Array.from(keep(new Set([1, 1, 2]))));
  const shrinking: Any = keep([1, 2, 3, 4]);
  console.log(shrinking.map((it: Any) => { shrinking.length = 2; return it; }).length, shrinking);
  const growing: Any = keep([1, 2]);
  console.log(growing.map((it: Any) => { growing.push(it); return it; }), growing.length);
  console.log(attempt(() => list.map((it: Any) => { if (it > 2) throw new Error(`at ${it}`); return it; })));
  const cut: Any = keep([1, 2, 3, 4]);
  console.log(cut.slice(1, { valueOf() { cut.length = 2; return 4; } }), cut.length);
  const copy = Array.from(list) as Any;
  copy.push(5);
  copy[8] = 9;
  console.log(copy, list.length, copy.map((it: Any) => it));
  const typed: Any = keep([1, 2]);
  typed.constructor = { [Symbol.species]: function (length: Any) { return { made: length }; } };
  console.log(typed.map((it: Any) => it + 1), typed.slice(1));
  const own: Any = keep([1, 2]);
  own[Symbol.iterator] = function* () { yield 'own'; };
  console.log(Array.from(own), new Set(own), Array.prototype.map.call('ab', (it: Any) => it + it));
}

function collections() {
  const pair: Any = keep([['a', 1], ['b', 2], ['a', 3]]);
  console.log(new Map(pair), new Set(keep([1, -0, NaN, NaN, '1', 0])), Object.is([...new Set(keep([-0]))][0], 0));
  console.log(attempt(() => new Map(keep([1]))), attempt(() => new Set(keep(5))), new Set(keep(null)).size, new Set(keep('aba')));
  class Loud extends Set {
    override add(it: Any) {
      return super.add(`${it}!`);
    }
  }
  console.log(new (keep(Loud))([1, 2]));
}

export async function main() {
  readArguments();
  changeArguments();
  bindFunctions();
  subclasses();
  await promises();
  arrays();
  collections();
}

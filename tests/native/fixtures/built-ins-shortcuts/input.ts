// What built-ins do where the runtime has a shorter way for the usual case.

const attempt = (run: () => unknown) => {
  try {
    return run();
  } catch (error) {
    return String(error);
  }
};

function keys() {
  const object: any = { b: 1, a: 2, [Symbol('s')]: 3 };
  Object.defineProperty(object, 'hidden', { value: 4 });
  Object.defineProperty(object, 'getter', { get: () => attempt(() => { throw new Error('read'); }), enumerable: true });
  console.log(Object.keys(object));
  delete object.b;
  object.b = 5;
  console.log(Object.keys(object), Object.keys({ z: 1, 10: 1, y: 1, 2: 1 }), Object.keys(Object.create({ inherited: 1 })));
  const names = Object.keys({ x: 1 });
  names.push('y');
  console.log(names, Object.keys('ab'), Object.keys([7, , 8]), Object.keys(5), attempt(() => Object.keys(null as any)));
  const large = Object.fromEntries(Array.from({ length: 40 }, (_, i) => [`k${(i * 7) % 40}`, i]));
  for (let i = 0; i < 40; i += 3) delete large[`k${i}`];
  console.log(Object.keys(large).join());
  const asked: string[] = [];
  const proxy = new Proxy({ p: 1, q: 2 }, {
    ownKeys: (target) => (asked.push('ownKeys'), Reflect.ownKeys(target)),
    getOwnPropertyDescriptor: (target, key) => (asked.push(String(key)), Reflect.getOwnPropertyDescriptor(target, key)),
  });
  console.log(Object.keys(proxy), asked);
}

function elements() {
  class Species extends Array {
    static made: any;
    static get [Symbol.species]() { return function () { return Species.made; } as any; }
  }
  const source = Species.from([1, 2, 3]) as any;
  const map = (made: any) => {
    Species.made = made;
    const result = attempt(() => source.map((value: number) => value * 2));
    return result === made ? Object.getOwnPropertyDescriptors(made) : result;
  };
  const fixed = [0, 0, 0];
  Object.defineProperty(fixed, 'length', { writable: false });
  const short = [0];
  Object.defineProperty(short, 'length', { writable: false });
  const readOnly: number[] = [];
  Object.defineProperty(readOnly, 1, { value: 9 });
  const accessor: number[] = [];
  Object.defineProperty(accessor, 1, { get: () => 9, set() { console.log('set'); }, configurable: true });
  console.log(map([]), map([9, 9, 9, 9]), map(fixed), String(map(short)).slice(0, 9));
  console.log(map(readOnly), map(accessor), map(Object.freeze([0, 0, 0])), map(Object.preventExtensions([0])));

  Object.defineProperty(Array.prototype, 1, { set() { console.log('inherited setter'); }, configurable: true });
  console.log([1, 2, 3].map((value) => value + 1).length, [1, 2, 3].filter((value) => value > 1).length, Array.from('abc').length);
  delete (Array.prototype as any)[1];

  const holes = new Array(3);
  console.log(holes, holes.length, 1 in holes, new Array(0), [, 1, ,].map((value) => value), attempt(() => new Array(2 ** 32)));
  holes[5] = 1;
  const large = new Array(2 ** 32 - 1);
  large[7] = 'x';
  console.log(holes, large.length, Object.keys(large));
}

function collections() {
  const map = new Map<any, any>();
  const object = {}, symbol = Symbol('s');
  for (const key of [NaN, -0, '', 'a', 10n, object, symbol, null]) map.set(key, typeof key);
  const read = () => [NaN, 0, '', 'a', 10n, object, symbol, null, undefined, {}, '0', 1].map((key) => map.get(key)).join();
  console.log(map.size, read(), Object.is([...map.keys()][1], 0));
  map.set('a', 'again');
  console.log(map.size, [...map.keys()].indexOf('a'));
  map.set(undefined, 'ninth').set('tenth', 10);
  console.log(map.size, read(), map.delete(NaN), map.delete(NaN), map.delete('a'), map.has('a'), map.size);
  map.set('a', 'last');
  console.log(read(), [...map.values()].map(String));

  // Across the size where keys get an index, while something iterates.
  const set = new Set<number>([0]);
  const seen: number[] = [];
  for (const value of set) {
    seen.push(value);
    if (value < 60) set.add(value + 1).add(value + 2);
    if (value % 3) set.delete(value);
    if (value === 50) for (let i = 0; i < 48; i++) set.delete(i);
  }
  console.log(seen.length, new Set(seen).size, [...set], set.size);
  for (const value of set) if (set.delete(value) && value < 80) set.add(value + 20);
  console.log([...set], set.size);
  const iterator = set.values();
  set.clear();
  set.add(1);
  console.log(iterator.next(), iterator.next(), set.size, set.has(1), set.has(60));
}

function texts() {
  const text = Object.prototype.toString;
  const tagged = { get [Symbol.toStringTag]() { return 'Mine'; } };
  console.log([undefined, null, 1, 'a', true, 1n, Symbol(), [], {}, () => {}, new Date(0), /a/, new Error(), new Map(), tagged, new Proxy([], {})].map((value) => text.call(value)).join());
  console.log(text.call({ [Symbol.toStringTag]: 5 }), text.call((function () { return arguments; })()));
  (Number.prototype as any)[Symbol.toStringTag] = 'Patched';
  console.log(text.call(1));
  delete (Number.prototype as any)[Symbol.toStringTag];

  console.log(JSON.stringify('a"\n\ud800é'), JSON.stringify(''), JSON.stringify('a', null, 2), JSON.stringify('a', ['b']), JSON.stringify(new String('boxed')));
  console.log(JSON.stringify('a', function (this: any, key, value) { return key === '' ? { keys: Object.keys(this).length, value } : value; }));
  (String.prototype as any).toJSON = () => 'not asked';
  console.log(JSON.stringify('a'), JSON.stringify(['a']));
  delete (String.prototype as any).toJSON;
}

function inherited() {
  class Base { value() { return 'base'; } }
  class Derived extends Base {}
  const read = (object: any) => object.value;
  const object: any = new Derived();
  const out = [read(object)(), read(object)()];
  (Derived.prototype as any).value = () => 'derived';
  out.push(read(object)());
  delete (Derived.prototype as any).value;
  out.push(read(object)());
  Object.defineProperty(Base.prototype, 'value', { get() { return () => this === object; } });
  out.push(read(object)());
  Object.setPrototypeOf(Derived.prototype, null);
  out.push(read(object));
  console.log(out);
}

export function main() {
  keys();
  elements();
  collections();
  texts();
  inherited();
}

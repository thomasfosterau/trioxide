// Properties that a literal has after a spread, whose places it remembers.
type Any = Record<PropertyKey, any>;

const extend = (state: Any, value: number): Any => ({ ...state, b: value, c: [value], a: value });
const twice = (state: Any): Any => ({ ...state, x: 1, y: 2, ...state, y: 3, z: 4, 'w w': 5 });
const numbered = (state: Any): Any => ({ ...state, last: 1, 7: 'seven', first: 2, 3: 'three' });
const computed = (state: Any, key: PropertyKey): Any => ({ ...state, before: 1, [key]: 2, after: 3 });
const show = (it: Any) => Reflect.ownKeys(it).map((key) => `${String(key)}=${JSON.stringify(it[key])}`).join(' ');

function mutated(state: Any): Any {
  const change = () => {
    state.a = 'changed';
    state.late = true;
    return 'b';
  };
  return { ...state, b: change(), c: state.a };
}

function throwing(state: Any): string {
  const fail = (): never => {
    throw new Error('no value');
  };
  try {
    return show({ ...state, a: 1, b: fail() });
  } catch (error) {
    return (error as Error).message;
  }
}

function accessors(count: { reads: number }): Any {
  const source = {
    get a() {
      count.reads += 1;
      return count.reads;
    },
  };
  return {
    ...source,
    a: 5,
    c: 7,
    get b() {
      return this.a * 10;
    },
  };
}

const defaults = { a: 'default', b: 'default', z: 'default' };
const merged = (first: Any, second: Any): Any => ({ ...defaults, ...first, ...second, last: true });

const base = { greet: () => 'base' };
const linked = (state: Any): Any => ({
  __proto__: base,
  ...state,
  greet() {
    return `own ${super.greet()}`;
  },
  b: 1,
  named: () => 0,
});

export function main() {
  const out: string[] = [];
  for (let round = 0; round < 3; round++) {
    out.push(show(extend({}, round)), show(extend({ a: 0, b: 0, c: 0 }, round)), show(extend({ c: 0, d: 0 }, round)));
    out.push(show(twice({ y: 'y', q: 'q' })), show(twice({ 'w w': 'w', x: 'x' })), show(numbered({ 5: 'five', first: 0 })));
    out.push(show(computed({ after: 0 }, 'key')), show(computed({ after: 0 }, 'before')), show(computed({}, 4)));
    out.push(show(computed({ [Symbol.iterator]: 1 }, Symbol.asyncIterator)));
    out.push(show(mutated({ a: 'a' })), throwing({ b: 1 }));
    const count = { reads: 0 };
    const made = accessors(count);
    out.push(show(made), String(count.reads), JSON.stringify(Object.getOwnPropertyDescriptor(made, 'b')));
    const link = linked({ b: 0, greet: 0 });
    out.push(show(link), link.greet(), link.named.name, String(Object.getPrototypeOf(link) === base));
    out.push(show(merged({ b: 1 }, { c: 2, a: 3 })), show(merged({ b: 1 }, { get c() { return 2; }, a: 3 })));
    out.push(show(merged({ 3: 1 }, { [Symbol.iterator]: 2 })), show(merged([4, 5], 'ab' as any)), show(merged({}, null as any)));
    const assigned = Object.assign({ b: 0 }, { a: 1 }, { b: 2, c: 3 });
    out.push(show(assigned), show(defaults));
    const frozen = Object.freeze({ a: 1, b: 2 });
    out.push(show(extend(frozen, 9)), String(Object.isFrozen(extend(frozen, 9))), JSON.stringify(frozen));
  }
  // More shapes than it remembers.
  for (let round = 0; round < 2; round++) {
    for (let i = 0; i < 24; i++) {
      out.push(show(extend({ [`k${i}`]: i, ...(i % 2 ? { a: 'a' } : { b: 'b' }) }, i)));
    }
  }
  const first = extend({ kept: { deep: 1 } }, 1);
  const second = extend(first, 2);
  second.kept.deep = 2;
  second.c.push('second');
  second.more = true;
  out.push(show(first), show(second), show({ ...null, a: 1 }), show({ ...(undefined as any), a: 1, b: 2 }));
  // An object that ends up in a cycle.
  let node: Any = { up: null };
  for (let i = 0; i < 100; i++) {
    const child: Any = { ...node, up: node, i };
    child.self = child;
    node = child;
  }
  out.push(String(node.up.up.i), String(node.self === node));
  for (const line of out) console.log(line);
}

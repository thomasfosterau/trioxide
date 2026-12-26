// Instances in arrays and collections that hold other things too, which are ordinary ones.
class A { n = 1; get(): number { return this.n; } }
class B { s = 'b'; name(): string { return this.s; } }
class C { #x = 3; x(): number { return this.#x; } }
export function main(): void {
  const a = new A(); const b = new B();
  const list = [a, b, null, 4]; const map = new Map<string, A | B | number[]>([['a', a], ['b', b]]);
  map.set('c', [1]); const set = new Set<unknown>([a, new C(), 'x']);
  for (const it of list) if (it instanceof A) { it.n++; console.log(it.get()); } else if (it instanceof B) console.log(it.name());
  console.log(a.get(), list.includes(a), list.indexOf(b), map.get('a') === a, set.has(a), [...set].length);
  list.push(new A()); console.log(list); console.log([...map.values()].map((it) => it instanceof A ? it.get() : it instanceof B ? it.name() : it.length));
  const pair: [A, B, () => number] = [a, b, () => a.n]; const [x, y, z] = pair; console.log(x.get(), y.name(), z());
  for (const it of set) if (it instanceof C) console.log(it.x());
  console.log([[a], b, [[b]]].flat(3).length);
}

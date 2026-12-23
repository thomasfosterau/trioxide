// Objects: literals, property order, descriptors, prototypes, symbols, Proxy and Reflect, copying.

export function main() {
  const sym = Symbol("sym");
  const o: any = { b: 1, a: 2, 2: "two", 1: "one", [sym]: 3, "with-dash": 4, get acc() { return this.b; }, set acc(v) { this.b = v; }, nested: { deep: { er: { most: 1 } } }, fn() {}, arrow: () => {}, cls: class A {} };
  console.log(o, Object.keys(o), JSON.stringify(o), Reflect.ownKeys(o));
  o.acc = 10;
  console.log(o.acc, { ...o, b: 5 }.b, Object.assign({}, null, { x: 1 }, "ab"), { ..."hi", ...null, ...[9] });
  const proto = { hello() { return "hello " + (this as any).name; } };
  const child = { __proto__: proto, name: "child", hello() { return super.hello() + "!"; } } as any;
  console.log(child.hello(), Object.getPrototypeOf(child) === proto, "hello" in child, Object.hasOwn(child, "hello"));
  const frozen = Object.freeze({ a: 1, inner: { b: 2 } }) as any;
  for (const action of [() => { frozen.a = 2; }, () => { frozen.c = 2; }, () => { delete frozen.a; }, () => { Object.defineProperty(frozen, "a", { value: 5 }); }, () => { Object.defineProperty({}, "x", { get() {}, value: 1 } as any); }, () => { "use strict"; ({ get x() { return 1; } } as any).x = 2; }, () => { (5 as any).x = 1; }, () => { Object.setPrototypeOf(Object.preventExtensions({}), {}); }]) {
    try { action(); console.log("no error"); } catch (e) { console.log(String(e)); }
  }
  frozen.inner.b = 3;
  console.log(frozen, Object.isFrozen(frozen), Object.isSealed(Object.seal({ a: 1 })));
  const d = Object.defineProperties({}, { hidden: { value: 1 }, shown: { value: 2, enumerable: true, writable: true }, get: { get: () => 3, enumerable: true, configurable: true } });
  console.log(d, Object.getOwnPropertyDescriptors(d), (d as any).hidden);
  const traps: string[] = [];
  const proxy: any = new Proxy({ real: 1 } as any, {
    get(t, k, r) { traps.push(`get ${String(k)}`); return Reflect.get(t, k, r) ?? `virtual ${String(k)}`; },
    set(t, k, v, r) { traps.push(`set ${String(k)}`); return Reflect.set(t, k, v, r); },
    has(t, k) { traps.push(`has ${String(k)}`); return k === "magic" || k in t; },
    deleteProperty(t, k) { traps.push(`delete ${String(k)}`); return delete t[k]; },
    ownKeys(t) { traps.push("ownKeys"); return Reflect.ownKeys(t); },
    getOwnPropertyDescriptor(t, k) { traps.push(`gopd ${String(k)}`); return Reflect.getOwnPropertyDescriptor(t, k); },
    defineProperty(t, k, desc) { traps.push(`define ${String(k)}`); return Reflect.defineProperty(t, k, desc); },
  });
  proxy.x = 1; proxy.x += 1; delete proxy.x;
  console.log(proxy.real, proxy.fake, "magic" in proxy, "nope" in proxy, Object.keys(proxy), { ...proxy });
  console.log(traps.join(", "));
  const callable: any = new Proxy(function () {}, { apply: (_t, self, args) => ["apply", self, args], construct: (_t, args) => ({ made: args }) });
  console.log(callable(1, 2), callable.call("me", 3), new callable(4));
  const { proxy: revocable, revoke } = Proxy.revocable({}, {});
  revoke();
  try { (revocable as any).x; } catch (e) { console.log(String(e)); }
  console.log(Reflect.construct(Date, [0]) instanceof Date, Reflect.has({ a: 1 }, "a"), Reflect.apply(Math.max, null, [1, 3]));
  const cyc: any = { name: "cyc", list: [] }; cyc.self = cyc; cyc.list.push(cyc);
  console.log(cyc);
  try { JSON.stringify(cyc); } catch (e) { console.log((e as Error).message); }
  console.log(Object.entries({ x: 1, y: [2] }), Object.fromEntries(new Map([["a", 1]])), Object.groupBy([1, 2, 3], (n) => (n % 2 ? "odd" : "even")));
  const wm = new WeakMap(), key = {}; wm.set(key, 1);
  console.log(wm.get(key), wm.has({}), new WeakRef(key).deref() === key);
  console.log(Object.is(-0, 0), Object.is(NaN, NaN), String(Symbol("d")), sym.description, Symbol.for("a") === Symbol.for("a"), Symbol.keyFor(Symbol.for("a")));
  const conv = { [Symbol.toPrimitive](hint: string) { return hint === "number" ? 42 : hint; } } as any;
  console.log(+conv, `${conv}`, conv + "", conv * 2);
  console.log(structuredClone({ a: [1, { b: new Date(0) }], m: new Map([[1, new Set([2])]]) }));
  class Temp { static [Symbol.hasInstance](v: unknown) { return v === 1; } }
  console.log((1 as any) instanceof Temp, globalThis === (globalThis as any).globalThis);
  let evalOrder = ""; const _ = { [(evalOrder += "a", "k1")]: (evalOrder += "b"), [(evalOrder += "c", "k2")]: (evalOrder += "d") };
  console.log(evalOrder);
  const dup = { a: 1, b: 2, a: 3 } as any; console.log(dup);
}

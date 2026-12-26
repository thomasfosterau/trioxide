// Destructuring in declarations, parameters, assignments and loops, with defaults and rest.

function* gen() {
  try { yield 1; yield 2; yield 3; } finally { console.log("closed"); }
}
const side = (name: string) => (console.log("default", name), name);

export function main() {
  const [a, , b = side("b"), c = side("c"), ...rest] = [1, 2, undefined, null, 5, 6];
  console.log(a, b, c, rest);
  const { x, y: { z = 3, ...inner } = {} as any, ["dy" + "n"]: dyn = side("dyn"), ...others } = { x: 1, y: { w: 1, v: 2 }, p: 1, q: 2 } as any;
  console.log(x, z, inner, dyn, others);
  const [first] = gen();
  const [g1, ...g2] = gen();
  console.log(first, g1, g2);
  let p = 1, q = 2;
  [p, q] = [q, p];
  console.log(p, q);
  const target: any = { list: [] };
  ({ a: target.a, b: target["b"], c: [target.list[0], target.list[1] = 9], ...target.rest } = { a: 1, b: 2, c: [3], d: 4, e: 5 } as any);
  console.log(target);
  let m, n: any;
  console.log(({ m, n = 5 } = { m: 1 } as any), m, n);
  for (const [k, { v }] of Object.entries({ one: { v: 1 }, two: { v: 2 } })) console.log(k, v);
  for (const { length } of ["a", "bcd"]) console.log(length);
  const f = ({ a, b: { c } = { c: 2 } }: any, [d, e = d] = [1]) => [a, c, d, e];
  console.log(f({ a: 1 }), f({ a: 1, b: { c: 3 } }, [4, 5]));
  // The same patterns on objects of different kinds, which their accesses remember.
  const inherited = Object.create({ name: "from a prototype" });
  const sources: any[] = [
    { name: "own", 0: "zero" }, { 0: "zero", name: "later" }, inherited, [1, 2], "text", 7,
    { get name() { return "from a getter"; } }, Object.assign(() => {}, { 0: "function" }), new Proxy({}, { get: (_, key) => `proxied ${String(key)}` }),
  ];
  for (let round = 0; round < 2; round++) {
    for (const source of sources) {
      const { name, 0: first, "1": second = "none", length: size, ...others } = source;
      let assigned: any, zeroth: any;
      ({ name: assigned, 0: zeroth = "nothing" } = source);
      console.log(name, first, second, size, others, assigned, zeroth);
    }
    inherited.name = "own now";
  }
  const { length, [0]: head } = "héllo";
  console.log(length, head);
  const [h, i, j] = "a😀b";
  console.log(h, i, j);
  const { fn = function () {}, arrow = () => {}, cls = class {} } = {} as any;
  console.log(fn.name, arrow.name, cls.name);
  const [[deep] = [side("deep")]] = [];
  console.log(deep);
  try { const { nope } = null as any; } catch (e) { console.log((e as Error).name); }
  try { const [nope] = {} as any; } catch (e) { console.log((e as Error).name); }
  const map = new Map([["k", [1, 2]]] as const);
  for (const [key, [one, two]] of map) console.log(key, one, two);
  const self = ([s, t = s + 1, u = s + t]: number[]) => s + t + u;
  console.log(self([1]), self([1, 5]));
  console.log((() => { let r; [r = 5, ...[r]] = [undefined, 7] as any; return r; })());
  // A target's object comes after its key and before its value.
  const order: string[] = [];
  const next = (name: string, value: any) => (order.push(name), value);
  const into: any = {};
  ({ [next("key", "a")]: next("target", into)[next("property", "p")] = next("default", 1) } = {
    get a() { return next("get", undefined); },
  } as any);
  ({ [next("key 2", "a")]: next("target 2", into).q, ...next("rest", into).r } = { a: 1, b: 2 } as any);
  console.log(order.join(), into);
  var { v1, v2 = v1 } = { v1: 4 } as any;
  console.log(v1, v2);
}

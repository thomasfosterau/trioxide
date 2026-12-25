export function main(): void {
function show(value: unknown): void { console.log(value); }
// Dynamic uses.
const a: Record<string, number> = { one: 1 };
for (const k of ["x", "y"]) a[k] = k.length;
show(a);
// Lists that become tuples or not.
const mixed = [1, "a", true];
show(mixed.length); show(mixed.map((x) => typeof x));
const t: [number, string] = [1, "z"];
show(t);
const [n, , m] = [1, 2, 3, 4]; show(n + m!);
let pairs: [string, number][] = [];
pairs = [...pairs, ["q", 1]];
pairs.unshift(["r", 2]);
show(pairs.map((p) => p[0] + p[1]).join());
pairs.forEach(([k, v], i) => show(k + v + i));
show(pairs.find(([k]) => k === "q")?.[1]);
show(pairs.filter((p) => p[1] > 1).length);
const found = pairs.find(([k]) => k === "nope"); show(found === undefined);
// Optional tuple elements.
function opt(x: boolean): [string, number?] { return x ? ["s", 1] : ["t"]; }
const [s1, c1] = opt(true), [s2, c2] = opt(false);
show(`${s1} ${c1} ${s2} ${c2}`); show(opt(false).length);
// Records in closures and with functions.
const handlers: Record<string, (x: number) => number> = { double: (x) => x * 2 };
handlers["inc"] = (x) => x + 1;
for (const name of ["double", "inc"]) show(handlers[name]!(5));
const fs: (() => string)[] = [];
for (const k in a) fs.push(() => k);
show(fs.map((f) => f()).join());
// Object with fixed and computed names.
const field = "dyn";
const o = { fixed: 1, [field]: 2 }; show(o.fixed + o["dyn"]!); show(o);
const keyed = { "a-b": 1, 'c d': 2 }; show(keyed["a-b"] + keyed["c d"]); show(Object.keys(keyed));
// Struct whose keys are listed.
const p = { x: 1, y: 2 }; show(Object.keys(p)); show(Object.entries(p)); show(Object.values(p).reduce((q, w) => q + w, 0));
for (const k in p) show(p[k as "x"]);
const q: { x: number; y?: number } = { x: 1 }; show("y" in q); show(delete q.y); show(Object.keys(q));
// Nested records.
const deep: Record<string, Record<string, number>> = {};
for (const [x, y] of [["a", "b"], ["a", "c"], ["d", "e"]] as [string, string][]) {
  const inner = deep[x] ?? (deep[x] = {});
  inner[y] = (inner[y] ?? 0) + 1;
}
show(JSON.stringify(deep)); show(deep);
// Values that are null.
const maybe: Record<string, number | null> = {};
maybe["a"] = null; maybe["b"] = 2; show(maybe["a"] === null); show(maybe["c"] === undefined); show(maybe);
// Sets and maps from things.
show(new Set(Object.keys(a)).size); show(new Map(Object.entries(a)).get("x")); show([...new Map(Object.entries(a))].length);
show(Object.fromEntries(Object.entries(a).map(([k, v]) => [k, v * 2])));
show(Object.assign({}, a)); show({ ...a, z: 1 });
// Inherited names.
const words: Record<string, number> = {};
// null prototype
// Frozen
const frozen = Object.freeze({ a: 1 } as Record<string, number>); show(frozen["a"]);
try { frozen["b"] = 1; } catch (e) { show((e as Error).message); }
// Spread of undefined, default parameters with patterns.
function dflt([x, y]: [number, number] = [1, 2]) { return x + y; } show(dflt()); show(dflt([3, 4]));
function rest([h, ...tl]: number[]) { return h! + tl.length; } show(rest([1, 2, 3]));
const nest = ([[x], y]: [[number], number]) => x + y; show(nest([[1], 2]));
let u = 1, v = 2; [u, v] = [v, u]; show(u); const tt: [number, number] = [5, 6]; [u, v] = tt; show(u + v);
show([[1, "b"], [2, "a"]].sort((x, y) => (x[1]! < y[1]! ? -1 : 1)).join(";"));
show(String([1, "x"])); show([1, "x"].toString()); show(`${t}`); show(t.length); show(t.concat([2, "w"]).length); show(t.includes("z"));
let str = "a,b"; for (const part of str.split(",")) show(part); show(str.split(",", 1)); show(str.split(",")[5]); show("abc".split(undefined as any));
const [l, r] = str.split(","); show(l! + r!); show(str.split(",").reverse().join(""));
const cnt: { [k: string]: number } = {}; for (const ch of "hello") cnt[ch] = (cnt[ch] || 0) + 1; show(cnt); show(Object.keys(cnt).length);
const byId: Record<number, { id: number }> = {}; for (let i = 0; i < 3; i++) byId[i * 10] = { id: i }; show(byId[10]!.id); show(byId);
const idx: Record<string, number> = {}; let i = 0; idx[i++] = i; idx[i++] = i; show(idx);
}

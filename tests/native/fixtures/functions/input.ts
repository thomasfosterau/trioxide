// Functions: parameters, closures, `this`, `arguments`, hoisting, names, recursion, tagged templates.

function defaults(a: number, b = a + 1, { c = b * 2, d: [e, ...f] = [1, 2, 3] } = {} as any, ...rest: unknown[]) {
  return [a, b, c, e, f, rest, arguments.length];
}
function counter() {
  let n = 0;
  return { up: () => ++n, down: () => --n, get value() { return n; } };
}
function thisOf(this: unknown) {
  return this;
}
const fact = function inner(n: number): number {
  return n <= 1 ? 1 : n * inner(n - 1);
};
const isEven = (n: number): boolean => (n === 0 ? true : isOdd(n - 1));
const isOdd = (n: number): boolean => (n === 0 ? false : isEven(n - 1));

function overload(a: string): string;
function overload(a: number): number;
function overload(a: any) {
  return a;
}
function tag(strings: TemplateStringsArray, ...values: unknown[]) {
  return strings.raw.map((raw, i) => `${raw}|${strings[i]}|${values[i] ?? ""}`).join(";");
}
function sameTemplate() {
  return ((s: TemplateStringsArray) => s)`x${1}y`;
}
function hoisted() {
  const before = later();
  var x = 1;
  {
    function later2() { return x; }
    x = 5;
    return [before, later2(), typeof undeclared];
  }
  function later() { return typeof x; }
}
declare const undeclared: unknown;

function loops() {
  const fs: (() => number)[] = [];
  for (let i = 0; i < 3; i++) fs.push(() => i);
  for (const i of [10, 20]) fs.push(() => i);
  for (var j = 0; j < 2; j++) fs.push(() => j);
  let k = 0;
  while (k < 2) { const captured = k++; fs.push(() => captured); }
  for (let i = 0, step = () => i; i < 2; i++) fs.push(step);
  return fs.map((f) => f());
}

// How many arguments there are, with and without the object.
function countOnly(..._: unknown[]) { return arguments.length + 0.5; }
function countInArrow(..._: unknown[]) { return () => arguments.length; }
function countChanged(..._: unknown[]) { (arguments as { length: unknown }).length = "changed"; return arguments.length; }
function countDeleted(..._: unknown[]) { return [arguments.length, delete (arguments as { length?: number }).length, arguments.length]; }
function* countLater(..._: unknown[]) { yield 0; yield arguments.length; }
function countCalled() { return (arguments as any).length(); }

export function main() {
  console.log(defaults(1));
  console.log(defaults(1, undefined, { c: 5, d: [7] }, "x", "y"));
  console.log(defaults.length, defaults.name, (() => {}).name, fact.name, isEven.name, Function.prototype.toString.name);
  const c = counter();
  c.up(); c.up(); c.down();
  console.log(c.value, c, counter().value);
  console.log(thisOf.call(5), thisOf(), thisOf.bind("bound").call("other"), thisOf.apply(null, []));
  console.log(fact(10), isEven(100), isOdd(7));
  console.log(overload("a"), overload(1));
  console.log(tag`a\n${1}b\u0041${"two"}c`);
  console.log(sameTemplate() === sameTemplate(), Object.isFrozen(sameTemplate()));
  console.log(hoisted());
  console.log(loops());
  const add = (a: number) => (b: number) => (c: number) => a + b + c;
  console.log(add(1)(2)(3));
  const bound = Math.max.bind(null, 5);
  console.log(bound(1, 9), bound.name, bound.length, defaults.bind(null, 1).name);
  console.log((function () { return arguments; })(...([1, 2] as unknown as [])), typeof function () {});
  console.log(countOnly(1, undefined), countInArrow(1, 2)(), countChanged(1), countDeleted(1), [...countLater(1, 2, 3)]);
  try { countCalled(); } catch (e) { console.log(String(e)); }
  const object = {
    method() { return this.x; }, x: 9, arrow: () => typeof this, async am() {}, *gm() {}, get g() { return this.x + 1; },
    set s(v: number) { this.x = v; }, ["dyn" + "amic"]() { return 1; }, [Symbol.toStringTag]: "Tagged",
  };
  console.log(object.method(), object.g, (object.s = 3), object.method(), object, String(object));
  const { method } = object;
  try { method(); } catch (e) { console.log(String(e)); }
  console.log(((a, b) => a + b).length, ((...a) => a.length)(1, 2, 3), ((a, b = 1, c) => 0).length);
  console.log([1, 2, 3].map(String), ["1", "2", "3"].map(Number), ["1", "2", "3"].map(parseInt as any));
  let depth = 0;
  const recurse = () => { depth++; recurse(); };
  try { recurse(); } catch (e) { console.log((e as Error).name, depth > 1000); }
  console.log(((x) => { x = x + 1; return x; })(1), (function (a: number) { a = 5; return arguments[0]; })(1));
  void (function iife() { console.log("iife", iife.name); })();
}

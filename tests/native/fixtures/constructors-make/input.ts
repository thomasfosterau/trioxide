// @ts-nocheck
// Constructors that start by assigning properties of `this`.
class Point { constructor(x, y) { this.x = x; this.y = y; } norm() { return this.x * this.x + this.y * this.y; } }
class Cased { constructor(v) { this.v = v; } set v(it) { this.w = it * 2; } get v() { return this.w; } }
class Fielded { a = 1; constructor(b) { this.b = b; } }
class Holder { constructor(f) { this.f = f; this.g = () => this.f; } }
class Child extends Point { constructor(x) { super(x, x + 1); this.z = 3; } }
class Lacks { constructor(a, b = 2) { this.a = a; this.b = b; } }
class Tricky { constructor(a) { this.__proto__ = a; this.k = 1; } }
class Overwrites { constructor(norm) { this.norm = norm; } norm() { return "method"; } }
class Twice { constructor(a) { this.a = a; this.a = 5; } }
const Impl = function (value) { this["~v"] = value; };
Impl.prototype = { get double() { return this["~v"] * 2; }, kind: "impl" };
function Old(a, b) { this.a = a; this.b = b; this.list = [a, { b }]; }
Old.prototype.sum = function () { return this.a + this.b; };
const make = (C, ...args) => { let last; for (let i = 0; i < 3; i++) last = new C(...args); return last; };
export function main() {
  const out = [];
  for (const [C, ...args] of [[Point, 1, 2], [Cased, 4], [Fielded, 5], [Holder, 6], [Child, 7], [Lacks, 8], [Tricky, { p: 1 }], [Overwrites, 9], [Twice, 1], [Impl, 10], [Old, 1, 2]]) {
    const it = make(C, ...args);
    out.push([C.name, C.length, Object.keys(it), JSON.stringify(it), it instanceof C, it.constructor === C, Object.getPrototypeOf(it) === C.prototype]);
  }
  out.push(new Impl(4).double, new Impl(4).kind, new Old(1, 2).sum(), new Child(1).norm());
  const target = {};
  Old.call(target, 3, 4);
  out.push(target, Old.call({}, 1, 2));
  for (const f of [() => Old(1, 2), () => Point(1, 2), () => Point.call({}, 1, 2), () => Impl(1)]) {
    try { f(); out.push("no error"); } catch (error) { out.push(error.name + ": " + error.message); }
  }
  // Another target, prototypes that change, and setters that appear.
  function Other() {}
  const reflected = Reflect.construct(Point, [1, 2], Other);
  out.push(reflected instanceof Other, reflected instanceof Point, reflected.x);
  const Bound = Old.bind(null, 5);
  out.push(new Bound(6), new Bound(6) instanceof Old);
  const P = new Proxy(Point, {});
  out.push(new P(1, 2), new P(1, 2) instanceof Point);
  Old.prototype = { changed: true };
  out.push(new Old(1, 2).changed, new Old(1, 2).sum);
  Old.prototype = 5;
  out.push(Object.getPrototypeOf(new Old(1, 2)) === Object.prototype);
  Object.defineProperty(Point.prototype, "x", { set(v) { this._x = v; }, get() { return "set " + this._x; }, configurable: true });
  out.push(new Point(1, 2).x, Object.keys(new Point(1, 2)));
  Object.defineProperty(Point.prototype, "x", { value: 1, writable: false, configurable: true });
  try { new Point(1, 2); } catch (error) { out.push(error.name + ": " + error.message); }
  delete Point.prototype.x;
  out.push(Object.keys(new Point(1, 2)), new Point(Point));
  const frozen = Object.freeze(new Point(1, 2));
  out.push(Object.isFrozen(frozen), Object.isExtensible(new Point(1, 2)));
  const cycle = new Point(1, 2); cycle.x = cycle;
  out.push(cycle);
  class Changing { constructor(a) { this.a = a; } }
  const first = new Changing(1); first.b = 2; first.c = 3;
  out.push(first, new Changing(2));
  console.log(out);
  rest();
}
class Longer { constructor(a, b) { this.a = a; this.b = b; if (a > 1) this.c = [a]; this.f = () => this.a + 1; } get() { return this.f(); } }
class Caught { constructor(a) { this.a = a; this.f = () => this; const own = { own: () => this }; this.own = own; } }
class Throws { constructor(a) { this.a = a; if (a) throw new Error("no " + this.a); this.b = 1; } }
class Ends { constructor(a) { this.a = a; throw new TypeError("ends"); } }
class Later extends Longer { constructor(a) { super(a, 2); this.d = new.target === Later; } }
class Returning { constructor(a) { this.a = a; if (a) return { other: a }; } }
class Again { constructor(a) { this.a = a; this.a = a + 1; this.x = 1; this.y = 2; } }
function Node(type, at) { this.type = type; this.start = at; this.end = 0; if (at) this.range = [at, 0]; }
function Named(a) { this.a = a; this.n = new.target === Named; this.count = arguments.length; }
function rest() {
  function show(f) { try { console.log(f()); } catch (e) { console.log(e.name, e.message); } }
  for (let i = 0; i < 3; i++) {
    show(() => [new Longer(i, 2), new Longer(i, 1).get(), new Later(i), new Later(i).get()]);
    show(() => { const it = new Caught(i); return [it.f() === it, it.own.own() === it, it.a]; });
    show(() => new Throws(i)); show(() => new Ends(i)); show(() => [new Returning(i), new Again(i)]);
    show(() => [new Node("x", i), new Named(i), new Named(1, 2)]);
    show(() => { const it = {}; return [Node.call(it, "t", i), it, Node.call(it, "u", 1)]; });
    show(() => Node("x", 1)); show(() => Longer(1));
    show(() => Reflect.construct(Node, ["r", 1], Longer) instanceof Longer);
  }
}

// Generic classes and functions that are used in ways that need more than their types.
import { Lazy, Own, Reg, first, make } from "./lazy.js";
class P {
  constructor(readonly x: number) {}
}
class Q {
  constructor(
    readonly s: string,
    readonly n: number,
  ) {}
}
class Early<T> {
  constructor(readonly v: T) {}
  get() {
    return this.v;
  }
}
function early<T>(v: T) {
  return new Early(v).get();
}
class Kin<T> {
  constructor(readonly v: T) {}
  same(o: Kin<unknown>) {
    return this.constructor === o.constructor;
  }
  again(v: T): Kin<T> {
    return new (this.constructor as any)(v);
  }
}
class Tg<T> {
  kind = new.target?.name;
  constructor(readonly v: T) {
    if (new.target === Tg) this.kind = "base";
  }
}
class Tg2 extends Tg<P> {
  constructor() {
    super(new P(9));
  }
}
async function wait<T>(v: T): Promise<T> {
  await null;
  return v;
}
function* twice<T>(v: T): Generator<T> {
  yield v;
  yield v;
}
async function* later<T>(...v: T[]): AsyncGenerator<T> {
  for (const it of v) {
    await null;
    yield it;
  }
}
class Bad<T> {
  constructor(readonly v: T) {}
  fail(): never {
    throw new Error(`bad ${this.v}`);
  }
}
let count = 0;
function counted<T>(v: T): [number, T] {
  count++;
  return [count, v];
}
abstract class Base<T> {
  abstract make(): T;
  twice(): T[] {
    return [this.make(), this.make()];
  }
  toString() {
    return `${this.twice().length} of ${this.make()}`;
  }
}
class BP extends Base<P> {
  make() {
    return new P(1);
  }
}
class BS extends Base<string> {
  make() {
    return "s";
  }
}
type Opt<T> = { some: true; value: T } | { some: false };
const some = <T>(value: T): Opt<T> => ({ some: true, value });
const none = <T>(): Opt<T> => ({ some: false });
function find<T>(l: T[], f: (t: T) => boolean): Opt<T> {
  for (const it of l) if (f(it)) return some(it);
  return none();
}
function memo<A, R>(f: (a: A) => R): (a: A) => R {
  const seen = new Map<A, R>();
  return (a) => {
    if (!seen.has(a)) seen.set(a, f(a));
    return seen.get(a)!;
  };
}
class Again<T> {
  constructor(readonly v: T) {}
  same(o: Again<unknown>) {
    return this.constructor === o.constructor;
  }
  again(v: T): Again<T> {
    const C = this.constructor as typeof Again<T>;
    return new C(v);
  }
}
class Sub extends Again<string> {
  hi() {
    return "sub " + this.v;
  }
}
class Vec {
  static zero = 0;
  constructor(
    public x: number,
    public y: number,
  ) {}
  clone(): this {
    return new (this.constructor as any)(this.x, this.y);
  }
  plus(o: Vec) {
    this.x += o.x;
    this.y += o.y;
    return this;
  }
}
class Vec3 extends Vec {
  z = 5;
}

export async function main() {
  console.log(early(new P(2)).x, early(new Q("s", 1)).s, early("t"));
  const k1 = new Kin(new P(1)),
    k2 = new Kin("a");
  console.log(
    k1.same(k2),
    k1.again(new P(3)).v.x,
    k2.again("b").v,
    Object.getPrototypeOf(k1) === Object.getPrototypeOf(k2),
  );
  console.log(new Tg(new P(1)).kind, new Tg("x").kind, new Tg2().kind, new Tg2().v.x);
  console.log(
    (await wait(new P(4))).x,
    await wait("w"),
    [...twice(new P(5))].map((p) => p.x).join(),
    [...twice("z")].join(),
  );
  for await (const p of later(new P(6), new P(7))) console.log(p.x);
  for await (const s of later("m", "n")) console.log(s);
  const l1 = new Lazy(() => new P(8)),
    l2 = new Lazy(() => "lazy");
  console.log(l1.get().x, l1.get() === l1.get(), l2.get(), Lazy.runs);
  for (const f of [() => new Bad(1).fail(), () => new Bad("two").fail()])
    try {
      f();
    } catch (e) {
      console.log((e as Error).message, (e as Error).stack!.split("\n").length > 1);
    }
  console.log(
    new Early(new P(1)),
    new Early("s"),
    [new Early(1), new Early(null)],
    structuredClone(new Early(2)),
  );
  console.log(JSON.stringify([new Early(new P(1)), new Early("s")]));
  const reg = new Reg<P>();
  reg.set("a", new P(1));
  const reg2 = new Reg<string>();
  reg2.set("a", "b");
  console.log(
    reg.get("a")!.x,
    reg2.get("a"),
    reg.count,
    reg2.count,
    first([new P(3)])!.x,
    first(["f"]),
  );
  const o1 = make(new P(1)),
    o2 = make("s");
  console.log(o1.get().x, o2.get(), typeof o1.get, o1, o2);
  const own = [new Own(new P(1)), new Own("s")];
  console.log(own.map((it) => it.tag()).join(), own[0] instanceof Own);
  console.log(counted(new P(1))[0], counted("s")[0], counted(3), count);
  const bases: Base<unknown>[] = [new BP(), new BS()];
  console.log(bases.map(String).join(";"), new BP().twice()[1].x, new BS().twice()[1]);
  const fp = find([new P(1), new P(2)], (p) => p.x > 1),
    fs = find(["a"], (s) => s === "b");
  console.log(fp.some && fp.value.x, fs.some, fp, fs);
  const mp = memo((n: number) => new P(n)),
    ms = memo((s: string) => s.length);
  console.log(mp(1) === mp(1), mp(2).x, ms("abc"));
  const k = new Again(new P(1)),
    s = new Sub("a");
  console.log(
    k.same(s),
    k.again(new P(3)).v.x,
    (s.again("b") as Sub).hi(),
    k.same(new Again(new P(2))),
  );
  const v = new Vec(1, 2),
    w = v.clone().plus(v),
    z = new Vec3(3, 4).clone();
  console.log(v.x, w.x, w.y, z.z, z instanceof Vec3, w instanceof Vec3, v, z);
  console.log(
    (v.constructor as any).zero,
    v.constructor.name,
    new (Object.getPrototypeOf(v).constructor)(7, 8).x,
  );
}

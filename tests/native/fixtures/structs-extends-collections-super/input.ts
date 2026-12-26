// Classes that extend `Map` and `Set`, use `super`, and hold each other.
class M extends Map<string, number> {
  override get size(): number { return super.size * 10; }
  own(): string { let s = ""; super.forEach((v, k) => { s += k + v; }); for (const k of super.keys()) s += k; return s + [...super.values()].join() + [...super.keys()].length; }
  chain(): M { return super.set("ch", 5); }
  firstKey(): string | undefined { return super.keys().next().value; }
}
class S extends Set<number> { override add(n: number): this { return n < 0 ? this : super.add(n); } sum() { let t = 0; this.forEach((n) => (t += n)); return t; } }
class Tree { kids = new S(); parent: Tree | null = null; map = new M(); link(o: Tree) { this.parent = o; o.parent = this; return this; } }
class SelfMap extends Map<string, SelfMap> { depth(): number { let d = 0; for (const m of this.values()) d = Math.max(d, m.depth()); return d + 1; } }
export function main(): void {
  const m = new M(); m.set("a", 1).set("b", 2); console.log(m.size, m.own(), m.chain() === m, m.get("ch"), m.firstKey());
  let t = 0; for (const v of m.values()) t += v; console.log(t);
  const s = new S(); s.add(1).add(-1).add(5); console.log(s.size, s.sum(), s.delete(5), s.size);
  for (let i = 0; i < 100; i++) { const a = new Tree(), b = new Tree(); a.link(b).kids.add(i); if (i === 99) console.log(a.kids.sum(), a.map.size); }
  const top = new SelfMap(); top.set("self", new SelfMap().set("x", new SelfMap())); console.log(top.depth());
  const loop = new SelfMap(); loop.set("me", loop); console.log(loop.get("me") === loop, loop.size);
  s.clear(); console.log([...s].length, s.size);
}

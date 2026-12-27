// Classes that extend `Array`, one of which overrides what others call. Those that don't extend it
// are still structs.
class Stack<T> extends Array<T> { top(): T { return this[this.length - 1]; } }
class Odd extends Array<number> {
  override push(...items: number[]): number { return super.push(...items.map((i) => i * 10)); }
  override map(f: any): any { return ["mapped"]; }
  override indexOf(): number { return -7; }
  override *[Symbol.iterator](): any { yield 42; yield 43; }

}
class P { constructor(public x: number, public y: number) {} len() { return this.x + this.y; } }
class Ps extends Array<P> { sum() { let s = 0; for (const p of this) s += p.len(); return s; } }
function total(xs: number[]): number { let t = 0; for (const x of xs) t += x; for (let i = 0; i < xs.length; i++) t += xs[i] * 100; return t; }
function add(xs: number[], v: number) { xs.push(v); return xs.length + xs.indexOf(v); }
function mapped(xs: number[]) { return xs.map((x) => x + 1).join(); }
function spread(...xs: number[]) { return xs.length; }
function first([a, b]: number[]) { return `${a} ${b}`; }
function copy(xs: number[]) { return [...xs, 1].join() + Array.from(xs).join() + Math.max(...xs) + [0].concat(xs).join(); }
export function main(): void {
  const plain = [1, 2, 3]; const odd = new Odd(); odd.push(1, 2);
  for (const xs of [plain, odd]) { console.log(total(xs)); console.log(add(xs, 5)); console.log(mapped(xs)); console.log(spread(...xs)); console.log(first(xs)); console.log(copy(xs)); }
  const s = new Stack<number>(); s.push(3, 4); console.log(s.top(), s.length, s, s.map((x) => x * 2) instanceof Stack, Array.isArray(s), JSON.stringify(s));
  const ps = new Ps(); ps.push(new P(1, 2), new P(3, 4)); console.log(ps.sum(), ps.filter((p) => p.x > 1).sum(), ps[0]);
  const m = new Map(odd.entries()); console.log(m); const set = new Set(odd); console.log(set);
  const { length } = odd; console.log(length, odd.slice().length, odd.reduce((a, b) => a + b, 0), odd.concat([1]).length);

}

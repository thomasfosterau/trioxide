// `entries()`, `keys()`, rest elements, and `Boolean`, `String` and `Number` as callbacks.
class M { constructor(readonly c: number, readonly n: string) {} toString(): string { return this.n + this.c; } valueOf(): number { return this.c * 2; } }
export function main(): void {
  const all: M[] = []; for (const c of [5, 3, 9, 3]) all.push(new M(c, "m"));
  let s = 0; for (const [i, m] of all.entries()) { s += i * m.c; if (i === 2) continue; if (m.c === 100) break; } console.log(s);
  for (const [i, m] of all.entries()) { if (i === 0) all.push(new M(1, "late")); console.log(i, m.c, m.n); }
  for (const i of all.keys()) console.log(i, all[i]!.c);
  for (const [, m] of all.entries()) s += m.c; for (const [i] of all.entries()) s += i; console.log(s);
  const [first, ...rest] = all; console.log(first!.c, rest.length, rest.map((m) => m.c).join()); rest.pop(); console.log(all.length);
  const [x, , y = new M(0, "d"), ...z] = all.slice(0, 2); console.log(x!.c, y.c, z.length); const [...copy] = all; copy.length = 0; console.log(all.length);
  const some: (M | undefined)[] = [new M(1, "a"), undefined, new M(2, "b")]; console.log(some.filter(Boolean).length, some.filter(Boolean)[1]!.c, some.some(Boolean), some.every(Boolean), some.findIndex(Boolean));
  console.log(all.map(String).join("|"), all.map(Number).join("|"), "1 2 3".split(" ").map(Number).reduce((a, b) => a + b, 0), ["1.5x"].map(parseFloat)[0]);
  const nums: (number | undefined)[] = [1, 2]; nums[4] = 7; const [p, ...q] = nums; console.log(p, q.length, 1 in q, q.join());
  for (const [i, v] of nums.entries()) console.log(i, v);
  function sum([h, ...t]: number[]): number { return h === undefined ? 0 : h + sum(t); } console.log(sum([1, 2, 3, 4]));
  let none: M[] | undefined; try { for (const [i, m] of none!.entries()) console.log(i, m); } catch (e) { console.log(String(e)); }
  const texts = ["a", "b"]; const fs: (() => string)[] = []; for (const [i, t] of texts.entries()) fs.push(() => t + i); console.log(fs.map((f) => f()).join());
  let last = -1; for (const [i, m] of all.entries()) { last = i; (m as { c: number }).c = i; } console.log(last, all[3]!.c);
  const maybe = (m?: M): boolean => Boolean(m) && Boolean(m!.c) && !Boolean(0) && Boolean("x") && !Boolean(""); console.log(maybe(all[0]), maybe(), Boolean(null), Boolean(NaN), Boolean([]));
}

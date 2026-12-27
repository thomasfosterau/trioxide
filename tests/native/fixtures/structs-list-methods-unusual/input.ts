// Callbacks that change or keep the array, holes, and classes that extend `Array`.
class P { x: number; tags: string[]; constructor(x: number, tags: string[] = []) { this.x = x; this.tags = tags; } }
class Stack extends Array<P> { top(): P | undefined { return this.findLast((p) => p.x > 0); } total(): number { let t = 0; for (const [i, p] of this.entries()) t += i * p.x; return t; } keysOf(): number { let t = 0; for (const i of this.keys()) t += i; return t; } }
export function main(): void {
  const stack = new Stack(); stack.push(new P(1, ["a"]), new P(2, ["b", "c"]), new P(-3));
  console.log(stack.top()?.x, stack.total(), stack.keysOf(), stack.flatMap((p) => p.tags).length, stack.toSorted((a, b) => a.x - b.x)[0]!.x, stack.toReversed().length, stack.with(0, new P(9))[0]!.x, stack.reduceRight((s, p) => s * 2 + p.x, 0), stack.lastIndexOf(stack[1]!));
  // Callbacks that change the list.
  const ps = [new P(1), new P(2), new P(3), new P(4)];
  console.log(ps.reduceRight((s, p, i) => { if (i === 3) ps.length = 2; return s + p.x; }, 0), ps.length);
  const qs = [new P(1), new P(2), new P(3)];
  console.log(qs.findLast((p, i) => { if (i === 2) qs.pop(); return p === undefined || p.x === 1; })?.x, qs.length);
  console.log(qs.flatMap((p) => { if (qs.length < 5) qs.push(new P(p.x + 10)); return [p.x]; }).join(), qs.length);
  for (const [i, p] of qs.entries()) { if (i === 1) qs.splice(2, 1); if (i < 9 && p.x === 11) qs.push(new P(50)); } console.log(qs.map((p) => p.x).join());
  for (const i of qs.keys()) { if (i === 0) qs.pop(); } console.log(qs.length);
  console.log(qs.toSorted((a, b) => { qs.length = 0; return b.x - a.x; }).map((p) => p.x).join(), qs.length);
  // Integers, texts and Booleans.
  const ints = [3, 1, 2]; for (let i = 0; i < 3; i++) ints[i]! |= 0; console.log(ints.with(-1, 8).join(), ints.toSpliced(0, 1, 5, 6).join(), ints.lastIndexOf(2), ints.toSorted((a, b) => b - a).join(), ints.reduceRight((a, b) => a - b));
  const [h, ...t] = ints; let sum = h!; for (const [i, v] of t.entries()) sum += i * v; console.log(sum, t.length);
  console.log([true, false].toSorted().join(), ["b", "a", "c"].findLast((s) => s < "c"), ["x", "y"].with(1, "z").join(""), [["a"], ["b", "c"]].flat().join("-"));
  const nested: number[][] = [[1, 2], [], [3]]; for (const [i, row] of nested.entries()) for (const [j, v] of row.entries()) console.log(i, j, v);
  console.log(nested.flatMap((r) => r.map((v) => v * 2)).join(), nested.flat().reduce((a, b) => a + b));
  // Functions that keep the array or an element.
  const kept: P[][] = []; const cs = [new P(1), new P(2)]; cs.forEach((p, i, all) => { kept.push(all); }); console.log(kept[0] === cs, kept.length);
  const later: (() => number)[] = cs.map((p, i, all) => () => p.x + all.length + i); cs.push(new P(3)); console.log(later.map((f) => f()).join());
  const firsts = cs.filter((p, _i, all) => p === all[0]); console.log(firsts.length);
  // A pattern with default values and a rest.
  function parts([a = new P(7), ...more]: P[]): number { return a.x + more.reduce((s, p) => s + p.x, 0); } console.log(parts([]), parts(cs));
  const swap = [1, 2, 3]; const [a1, b1, ...c1] = swap; [swap[0], swap[1]] = [b1!, a1!]; console.log(swap.join(), c1.join());
  try { cs.with(3, new P(1)); } catch (e) { console.log((e as Error).name, (e as Error).message); }
  let maybe: P[] | undefined = cs.length > 5 ? cs : undefined; console.log(maybe?.findLast((p) => p.x > 0)?.x, maybe?.flatMap((p) => p.tags)?.length, maybe?.toReversed().length);
  const union = cs.flatMap((p): (P | string)[] => [p, "s"]); console.log(union.length, typeof union[1]);
  const mixed = cs.flatMap((p) => (p.x > 1 ? [p.x] : p.x)); console.log(mixed.join());
  console.log(cs.findLastIndex((p) => p.x === 1), [NaN, 1].lastIndexOf(NaN), cs.flat().length);
  async function each(): Promise<void> { for (const [i, p] of cs.entries()) { await null; console.log(i, p.x); } } void each();
}

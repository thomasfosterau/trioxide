// Methods of arrays of instances that return copies, look from the end or join arrays.
class M { tags: string[] = []; constructor(readonly c: number, readonly n: string) {} toString(): string { return this.n + this.c; } }
export function main(): void {
  const all: M[] = []; for (const c of [5, 3, 9, 3]) { const m = new M(c, "m"); m.tags.push("t" + c, "u"); all.push(m); }
  console.log(all.findLast((m) => m.c < 9)?.c, all.findLastIndex((m) => m.c > 5), all.findLast((m) => m.c > 100)?.c, all.findLastIndex((m) => m.c > 100));
  console.log(all.toSorted((a, b) => a.c - b.c).map((m) => m.c).join(), all.map((m) => m.c).join(), all.toReversed()[0]!.c, all[0]!.c);
  console.log(all.with(0, new M(1, "w"))[0]!.c, all.with(-1, all[0]!)[3]!.c, all.toSpliced(1, 2, new M(7, "s"), new M(8, "s")).map((m) => m.c).join(), all.length);
  try { all.with(4, all[0]!); } catch (e) { console.log(String(e)); }
  try { all.with(-4.5 - 1, all[0]!); } catch (e) { console.log(String(e)); }
  console.log(all.lastIndexOf(all[1]!), all.lastIndexOf(new M(3, "m")), all.indexOf(all[3]!));
  console.log(all.flatMap((m) => m.tags).join(), all.flatMap((m) => (m.c === 3 ? [] : [m, m])).length, all.flatMap((m) => m.n).join(), all.flatMap((m) => [m.c, m.c * 2]).length);
  console.log(all.reduceRight((s, m) => s + m.c, ""), all.reduceRight((a, b) => (a.c > b.c ? a : b)).c);
  const grid = [[new M(1, "g"), new M(2, "g")], [new M(3, "g")]];
  console.log(grid.flat().length, grid.flat().map((m) => m.c).join(), [[1, 2], [3]].flat().join());
  console.log(all.filter((m, i, l) => l.findIndex((o) => o.c === m.c) === i).length, all.map((m, i, l) => m.c / l.length).join(), all.reduce((s, m, i, l) => s + l[l.length - 1 - i]!.c * m.c, 0));
  all.forEach((m, i, l) => { if (i === 0) l.push(new M(4, "p")); if (i === 1) l = []; }); console.log(all.length);
  console.log([3, 1, 2].toSorted().join(), ["b", "a"].toSorted().join(), [3, 1, 2].toReversed().join(), [1, 2, 1].lastIndexOf(1), [0.5, 1].with(1, 7).join());
  const h: (number | undefined)[] = []; h[3] = 1; h[0] = 5; console.log(h.toSorted((a, b) => a! - b!).join(), 1 in h.toReversed(), 1 in h, h.lastIndexOf(undefined), h.findLast((x) => x === undefined), h.findLastIndex((x) => x === undefined), h.reduceRight((s, x) => s + String(x), ""));
  try { ([] as M[]).reduceRight((a) => a); } catch (e) { console.log(String(e)); }
}

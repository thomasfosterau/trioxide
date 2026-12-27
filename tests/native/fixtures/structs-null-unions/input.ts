// Values that are null or of one primitive type.
import { maker } from './untyped.js';
interface Row {
  name: string | null;
  score: number | null;
  done: boolean | null;
  note?: string | null;
}
class Cell {
  #v: number | null = null;
  label: string | null;
  constructor(label: string | null) {
    this.label = label;
  }
  get value(): number | null {
    return this.#v;
  }
  set value(v: number | null) {
    this.#v = v;
  }
  bump(): number | null {
    this.#v = this.#v === null ? 1 : this.#v + 1;
    return this.#v;
  }
}
function half(n: number | null): number | null {
  return n === null || n % 2 ? null : n / 2;
}
function show(...all: unknown[]): string {
  return all.map((it) => typeof it + ":" + String(it)).join(",");
}
function name(i: number): string | null {
  return i % 3 ? "n" + i : null;
}
function any(x: unknown): unknown {
  return x;
}
let last: number | null = null;
let word: string | null = null;
let flag: boolean | null = null;
function set(i: number): void {
  last = i > 2 ? i : null;
  word = i > 1 ? "w" + i : null;
  flag = i % 2 ? i > 2 : null;
}
function find(xs: readonly number[], x: number): number | null {
  for (let i = 0; i < xs.length; i++) if (xs[i] === x) return i;
  return null;
}
export function main(): void {
  const rows: Row[] = [];
  for (let i = 0; i < 6; i++)
    rows.push({
      name: name(i),
      score: i % 4 ? i / 2 : null,
      done: i % 5 ? i % 2 === 0 : null,
    });
  rows.push(
    { name: null, score: 0, done: false, note: null },
    { name: "", score: NaN, done: true, note: "x" },
  );
  let t = 0;
  for (const r of rows) {
    if (r.name !== null) t += r.name.length;
    if (r.score != null) t += r.score * 2;
    if (r.done) t += 1;
    if (!r.score) t += 10;
    t += r.score ?? 100;
    t += r.score || 1000;
    const label = r.name ?? "none";
    const part = r.name?.length ?? -1;
    const upper = r.name && r.name.toUpperCase();
    console.log(
      label,
      part,
      upper,
      r.done === false,
      r.score === r.score,
      typeof r.score,
      typeof r.name,
      `${r.name} ${r.score}`,
      r.name + "!",
      String(r.done),
    );
    console.log(
      r.name === "n1",
      r.name == null,
      r.score! + 1,
      r.note === undefined,
      r.note == null,
      show(r.name, r.score, r.done, r.note),
    );
  }
  console.log(t, JSON.stringify(rows), rows);
  const c = new Cell(null);
  console.log(c.value, c.bump(), c.bump(), c.value, c.label);
  c.value = null;
  c.value ??= 7;
  console.log(c.value, c.label ?? "l");
  c.label = "q";
  console.log(c.label.length, c);
  let h: number | null = 48;
  const steps: (number | null)[] = [];
  while (h !== null) {
    steps.push(h);
    h = half(h);
  }
  steps.push(h);
  console.log(steps, steps.indexOf(null), steps.includes(6), steps.length);
  for (let i = 0; i < 5; i++) {
    set(i);
    console.log(
      last,
      word,
      flag,
      any(last),
      any(word) === word,
      last! > 2,
      last == 3,
      last !== null && last > 3,
    );
  }
  console.log(find([3, 4, 5], 5), find([3], 9), find([1, 2], 2)! + 1);
  const m = new Map<string, number | null>();
  m.set("a", 1).set("b", null);
  console.log(
    m.get("a"),
    m.get("b"),
    m.get("c"),
    m.get("b") === null,
    m.get("c") === undefined,
    [...m.values()],
  );
  let best: number | null = null;
  for (const x of [3, 9, 2]) if (best === null || x > best) best = x;
  console.log(best);
  let text: string | null = null;
  for (const x of ["b", "a"])
    if (text === null || x < text) text = x;
    else text += x;
  console.log(text);
  const pick = rows.length > 3 ? 4 : null;
  console.log(pick, pick === 4);
  const f = () => {
    best = best === null ? 0 : null;
    return best;
  };
  console.log(f(), f(), best);
  const [a, b]: [string | null, number | null] = [name(0), half(4)];
  console.log(a, b);
  switch (b) {
    case null:
      console.log("null");
      break;
    case 2:
      console.log("two");
  }
  let n: number | null = 5;
  n++;
  n += 2;
  console.log(n, -n, n | 0, Math.max(n, 3), isNaN(n));
  try {
    throw name(1);
  } catch (e) {
    console.log(e);
  }
  const o: Record<string, string | null> = { x: null, y: "1" };
  o.z = name(2);
  console.log(o.x, o.y, o.z, o.w === undefined, Object.values(o));
  for (const seen of ['1', null, {}, 1n]) {
    const { make, clone } = maker(seen);
    const made = make('a', { key: 1, ref: 4 });
    console.log(made, make('b', null), clone(made));
  }
}

interface Point {
  x: number;
  y: number;
}

function count(words: string[]): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const word of words) {
    counts[word] = (counts[word] ?? 0) + 1;
  }
  return counts;
}

function updates(): string {
  const totals: Record<string, number> = {};
  const names = ["b", "a", "b", "c"];
  for (const name of names) {
    totals[name] ??= 10;
    totals[name] += 1;
    totals[name]++;
  }
  totals["b"]! -= 0.5;
  const before = totals["a"]!++;
  const after = ++totals["a"]!;
  let log = `${before} ${after} ${totals["nothing"]} ${totals.b} ${totals.missing}`;
  for (const name in totals) {
    log += ` ${name}=${totals[name]}`;
  }
  return log;
}

function numbers(): string {
  const names: Record<number, string> = {};
  for (const id of [30, 4, 7]) {
    names[id] = `n${id}`;
  }
  names[-1] = "minus";
  names[1.5] = "half";
  names[4] = "four";
  return `${Object.keys(names).join()} ${Object.values(names).join("|")} ${names[7]} ${names[8]}`;
}

function order(): string {
  const all: Record<string, boolean> = {};
  for (const key of ["z", "10", "2", "a", "02", "4294967294", "4294967295", "1"]) {
    all[key] = key.length > 1;
  }
  const entries: string[] = [];
  for (const [key, value] of Object.entries(all)) {
    entries.push(`${key}:${value}`);
  }
  return entries.join(" ");
}

function objects(): string {
  const points: Record<string, Point> = { first: { x: 1, y: 2 } };
  for (const name of ["second", "third"]) {
    points[name] = { x: name.length, y: -1 };
  }
  points["first"]!.x += 5;
  const third = points["third"];
  if (third) third.y = 9;
  const fourth = points["fourth"];
  let sum = 0;
  for (const point of Object.values(points)) {
    sum += point.x * point.y;
  }
  return `${sum} ${fourth === undefined} ${points["second"]?.x} ${points["fifth"]?.x}`;
}

function lists(): string {
  const groups: Record<string, string[]> = {};
  for (const word of ["ant", "bee", "asp", "cat", "bug", "ape"]) {
    const first = word[0]!;
    (groups[first] ??= []).push(word);
  }
  return Object.entries(groups)
    .map(([first, words]) => `${first}: ${words.join(", ")}`)
    .join("; ");
}

function membership(): string {
  const seen: Record<string, number> = {};
  for (const name of ["one", "two", "three"]) {
    seen[name] = name.length;
  }
  const log: unknown[] = [];
  log.push("one" in seen, "four" in seen, "toString" in seen, "valueOf" in seen);
  log.push(Object.hasOwn(seen, "two"), Object.hasOwn(seen, "toString"));
  log.push(seen.hasOwnProperty("three"), seen.hasOwnProperty("valueOf"));
  log.push(delete seen["two"], delete seen["never"], "two" in seen, delete seen.one);
  seen["two"] = 2;
  log.push(Object.keys(seen).join());
  return log.join(" ");
}

function removal(): string {
  const left: Record<string, number> = {};
  for (const name of ["a", "b", "c", "d"]) {
    left[name] = 1;
  }
  let log = "";
  for (const name in left) {
    if (name === "a") {
      delete left["c"];
      left["e"] = 1;
      continue;
    }
    log += name;
  }
  return log;
}

function copies(): string {
  const base: Record<string, number> = { a: 1, b: 2 };
  const key = "c";
  const more = { ...base, [key]: 3, b: 5 };
  base["a"] = 100;
  const nothing: Record<string, number> | undefined = Object.keys(more).length > 9 ? more : undefined;
  const empty: Record<string, number> = { ...nothing, [key + key]: 1 };
  return `${JSON.stringify(more)} ${JSON.stringify(base)} ${JSON.stringify(empty)}`;
}

function written(): string {
  const all: Record<string, { name: string; values: number[] }> = {};
  for (const name of ["x", 'quo"te', "7", "é"]) {
    all[name] = { name, values: [name.length] };
  }
  console.log(all);
  const flat: Record<string, string | undefined> = {};
  flat["here"] = "yes";
  flat["gone"] = undefined;
  console.log(flat, count([]));
  return `${JSON.stringify(all)}\n${JSON.stringify(all, null, 2)}\n${JSON.stringify(flat)}`;
}

function assigned(): string {
  const last: Record<string, number> = {};
  let key = "a";
  const value = (last[key] = key.length + (key = "b").length);
  last[key] = value * 2;
  return `${last["a"]} ${last["b"]} ${last[key]}`;
}

class Cache {
  #entries: Record<string, number> = {};
  hits = 0;

  get(name: string): number {
    const known = this.#entries[name];
    if (known !== undefined) {
      this.hits++;
      return known;
    }
    const made = name.length * 3;
    this.#entries[name] = made;
    return made;
  }

  names(): string[] {
    return Object.keys(this.#entries).sort();
  }
}

function missing(all: Record<string, number> | null, name: string): string {
  try {
    return String(all![name]);
  } catch (error) {
    return (error as Error).message;
  }
}

export function main(): void {
  console.log(count(["a", "b", "a", "toStrings"]));
  console.log(updates());
  console.log(numbers());
  console.log(order());
  console.log(objects());
  console.log(lists());
  console.log(membership());
  console.log(removal());
  console.log(copies());
  console.log(written());
  console.log(assigned());
  const cache = new Cache();
  console.log(cache.get("abc") + cache.get("de") + cache.get("abc"), cache.hits, cache.names());
  console.log(missing({ a: 1 }, "a"), missing({ a: 1 }, "b"), missing(null, "c"));
  const grown: Record<string, number> = {};
  for (let index = 0; index < 1000; index++) {
    grown[`key${index % 300}`] = index;
  }
  let total = 0;
  for (const name in grown) total += grown[name]!;
  console.log(total, Object.keys(grown).length);
}

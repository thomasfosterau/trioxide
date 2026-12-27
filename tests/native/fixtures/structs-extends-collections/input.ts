// Classes that extend `Map` and `Set`.

class Counter extends Map<string, number> {
  inc(key: string, by = 1): this {
    return this.set(key, (this.get(key) ?? 0) + by);
  }
  total(): number {
    let total = 0;
    for (const value of this.values()) total += value;
    return total;
  }
  sorted(): string[] {
    const out: string[] = [];
    for (const [key, value] of this) out.push(`${key}=${value}`);
    return out.sort();
  }
}

class Point {
  constructor(
    public x: number,
    public y: number,
  ) {}
}

// It overrides `get`, and has fields.
class DefaultMap<K, V> extends Map<K, V> {
  made = 0;
  constructor(private make: (key: K) => V) {
    super();
  }
  override get(key: K): V {
    if (!this.has(key)) {
      this.made++;
      this.set(key, this.make(key));
    }
    return super.get(key)!;
  }
}

// It overrides `set`, and calls the language's.
class Recent extends Map<number, Point> {
  readonly #limit: number;
  constructor(limit: number) {
    super();
    this.#limit = limit;
  }
  override get(key: number): Point | undefined {
    const value = super.get(key);
    if (value !== undefined) {
      super.delete(key);
      super.set(key, value);
    }
    return value;
  }
  override set(key: number, value: Point): this {
    super.delete(key);
    super.set(key, value);
    if (this.size > this.#limit) {
      const oldest = this.keys().next().value;
      if (oldest !== undefined) this.delete(oldest);
    }
    return this;
  }
}

class Tags extends Set<string> {
  addAll(...tags: string[]): this {
    for (const tag of tags) this.add(tag);
    return this;
  }
  override has(tag: string): boolean {
    return super.has(tag.toLowerCase());
  }
  get list(): string {
    return [...this].join();
  }
}

// One that extends such a class.
class LoudCounter extends Counter {
  shout(): string {
    return this.sorted().join("!").toUpperCase();
  }
  override inc(key: string, by = 1): this {
    return super.inc(key, by * 2);
  }
}

// What the constructor gets are entries.
class Table extends Map<string, Point> {
  name = "table";
  far(): number {
    let far = 0;
    this.forEach((point, key) => {
      far = Math.max(far, point.x + point.y + key.length);
    });
    return far;
  }
}

class Named extends Map<string, number> {
  constructor(
    readonly name: string,
    entries: [string, number][],
  ) {
    super(entries);
  }
}

// The constructor of `Map` calls `set` for each entry.
class Traced extends Map<string, number> {
  override set(key: string, value: number): this {
    return super.set(key + "!", value);
  }
}

class Shown extends Map<string, number> {}

function count(counter: Counter | undefined): number {
  return counter?.size ?? -1;
}

function check(name: string, value: string | number | boolean | undefined): void {
  console.log(name, value);
}

// What the constructor gets can be nothing.
class Maybe extends Map<string, number> { constructor(e?: [string, number][]) { super(e); } }
class Uniq extends Set<Point> { constructor(items?: Point[] | null) { super(items); } }
class Copy extends Map<string, Point> { constructor(from?: Map<string, Point> | null, readonly tag = "t") { super(from); } }
function plain(xs?: number[]) { return new Set(xs).size; }
function optional(): void {
  console.log(new Maybe().size, new Maybe([["a", 1], ["b", 2]]).get("b"));
  const p = new Point(1, 0); console.log(new Uniq([p, p, new Point(2, 0)]).size, new Uniq().size, new Uniq(null).size);
  const c = new Copy(); c.set("q", p); const d = new Copy(c, "u"); console.log(d.size, d.get("q")!.x, d.tag, new Copy(null).size);
  const none: (Copy | null)[] = [null, d]; const names: string[] = [];
  for (const nullable of none) {
    try { for (const [key, p] of nullable!) names.push(key + p.x); } catch (error) { names.push((error as Error).message); }
    try { names.push(String(nullable!.size)); } catch (error) { names.push((error as Error).message); }
    try { nullable!.set("w", p); names.push(String(nullable?.has("w"))); } catch (error) { names.push((error as Error).message); }
    try { names.push(String([...nullable!.keys()].length)); } catch (error) { names.push((error as Error).message); }
  }
  for (const name of names) console.log(name);
  console.log(plain(), plain([1, 1, 2]));
}

export function main(): void {
  const counter = new Counter();
  counter.inc("a").inc("b", 5).inc("a");
  check("counter", counter.sorted().join());
  check("total", counter.total());
  check("size", counter.size);
  check("missing", counter.get("c"));
  check("deleted", counter.delete("a"));
  check("deleted again", counter.delete("a"));
  check("count", count(counter) + count(undefined));
  counter.set("z", 1).set("y", 2);
  check("chained", [...counter.keys()].join());

  const squares = new DefaultMap<number, number>((key) => key * key);
  check("squares", squares.get(3) + squares.get(3) + squares.get(4));
  check("made", squares.made);
  check("entries", [...squares].map(([key, value]) => `${key}:${value}`).join());

  const recent = new Recent(2);
  recent.set(1, new Point(1, 1)).set(2, new Point(2, 2));
  check("found", recent.get(1)?.x);
  recent.set(3, new Point(3, 3));
  check("recent", [...recent.keys()].join());
  check("dropped", recent.has(2));

  const tags = new Tags();
  tags.addAll("a", "b", "a").add("c");
  check("tags", tags.list);
  check("has", tags.has("B") && !tags.has("d"));
  let joined = "";
  for (const tag of tags) joined += tag;
  check("joined", joined);

  const loud = new LoudCounter();
  loud.inc("a").inc("b");
  const all: Counter[] = [counter, loud];
  for (const one of all) check("each", one.inc("q").sorted().join());
  check("shout", loud.shout());

  const table = new Table([
    ["near", new Point(1, 2)],
    ["far", new Point(10, 20)],
  ]);
  check("far", table.far());
  check("table", table.name + table.size);
  check("point", table.get("far")?.y);
  const copy = new Table(table);
  copy.clear();
  check("copy", copy.size + table.size);

  const named = new Named("n", [["x", 1], ["y", 2]]);
  check("named", named.name + named.size + named.get("y"));
  const traced = new Traced([["x", 1]]);
  check("traced", [...traced.keys()].join());

  optional();
  const some = counter.size > 0 ? counter : null;
  check("is a map", some instanceof Map && !(tags instanceof Map) && tags instanceof Set);

  // One that something needs an object for stays JavaScript.
  console.log(new Shown([["x", 1]]), new Shown() instanceof Map);
}

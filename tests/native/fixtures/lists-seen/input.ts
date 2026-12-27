// Lists whose type some code doesn't know, which only looks at them.

interface Order {
  id: number;
  customer: string;
  prices: number[];
  tags: string[];
}

function orders(count: number): Order[] {
  const made: Order[] = [];
  for (let i = 0; i < count; i++) {
    made.push({ id: i, customer: `c${i % 3}`, prices: [i, i * 1.5], tags: i % 2 ? ["odd"] : [] });
  }
  return made;
}

/** Code that gets values of any type, and doesn't say more of them. */
class Handlers {
  private handlers = new Map<string, (value: any, ...others: any[]) => any>();

  on(name: string, handler: (value: any, ...others: any[]) => any): void {
    this.handlers.set(name, handler);
  }

  run(name: string, value: unknown, ...others: unknown[]): any {
    return this.handlers.get(name)!(value, ...others);
  }
}

function equal(a: any, b: any): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const keys = Object.keys(a);
  return keys.length === Object.keys(b).length && keys.every((key) => equal(a[key], b[key]));
}

export function main() {
  const lines: unknown[] = [];
  const handlers = new Handlers();
  handlers.on("json", (value) => JSON.stringify(value));
  handlers.on("length", (value) => value.length);
  handlers.on("keys", (value) => [Object.keys(value), "length" in value, 1 in value, 9 in value]);
  handlers.on("names", (value) => Object.getOwnPropertyNames(value));
  handlers.on("own", (value) => Object.getOwnPropertyDescriptor(value, 0));
  handlers.on("size", (value) => Object.getOwnPropertyDescriptor(value, "length"));
  handlers.on("kind", (value) => [
    Array.isArray(value),
    typeof value,
    Object.prototype.toString.call(value),
    value instanceof Array,
    value.constructor === Array,
  ]);
  handlers.on("map", (value) => value.map((it: any, index: number) => [index, it.id ?? it]));
  handlers.on("filter", (value) => value.filter((it: any) => it.id > 1 || it > 1).length);
  handlers.on("each", (value) => {
    const all = [];
    for (const it of value) all.push(it);
    for (const key in value) all.push(key);
    value.forEach((it: any) => all.push(typeof it));
    return all;
  });
  handlers.on("parts", (value) => {
    const [first, , third, ...rest] = value;
    return [first, third, rest.length, value.at(-1), value.slice(1, 3), value.concat([1], value).length];
  });
  handlers.on("find", (value, wanted) => [value.indexOf(wanted), value.includes(wanted)]);
  handlers.on("equal", (value, other) => equal(value, other));
  handlers.on("text", (value) => `${value.join("|")} ${value}`);
  handlers.on("same", (value, other) => value === other);
  handlers.on("copy", (value) => structuredClone(value));
  handlers.on("missing", (value) => [value[99], value.other, value["0"] === value[0], value[-1]]);

  const list = orders(4);
  const numbers = [3, 1.5, 2];
  const texts = ["b", "a", "c"];
  const flags = [true, false];
  let total = 0;
  for (const it of list) total += it.prices[1] + it.tags.length;
  for (const it of numbers) total += it;
  for (const it of texts) total += it.length;
  for (const it of flags) total += it ? 1 : 0;
  lines.push(total);

  for (const name of ["json", "length", "keys", "names", "own", "size", "kind", "map", "filter", "each", "parts"]) {
    lines.push([name, handlers.run(name, list), handlers.run(name, numbers)]);
    lines.push([name, handlers.run(name, texts), handlers.run(name, flags)]);
    lines.push([name, handlers.run(name, list[1].prices), handlers.run(name, list[1].tags)]);
  }
  lines.push(handlers.run("find", list, list[2]), handlers.run("find", numbers, 2), handlers.run("find", texts, "c"));
  lines.push(handlers.run("equal", list, orders(4)), handlers.run("equal", list, orders(3)));
  lines.push(handlers.run("equal", numbers, [3, 1.5, 2]), handlers.run("equal", texts, ["b", "a"]));
  lines.push(handlers.run("text", numbers), handlers.run("text", texts), handlers.run("text", flags));
  lines.push(handlers.run("same", list, list), handlers.run("same", list, orders(4)));
  lines.push(handlers.run("same", list[0], handlers.run("copy", list)[0]));
  lines.push(handlers.run("copy", list), handlers.run("missing", list), handlers.run("missing", texts));

  // Both sides see the same list.
  const seen: any[] = [];
  handlers.on("keep", (value) => seen.push(value));
  handlers.run("keep", list);
  list.push({ id: 9, customer: "new", prices: [], tags: ["late"] });
  list[0].tags.push("first");
  lines.push(seen[0].length, seen[0][4].customer, seen[0][0].tags, seen[0] === seen[0]);
  handlers.run("keep", list);
  lines.push(seen[0] === seen[1]);

  // Its array can have other properties, and be a key.
  const known = new WeakMap<object, string>();
  known.set(list, "orders");
  known.set(numbers, "numbers");
  lines.push(known.get(list), known.get(numbers), known.has(texts), new Set<unknown>([list, list, numbers]).size);
  handlers.on("mark", (value) => {
    value.mark = "marked";
  });
  handlers.run("mark", texts);
  handlers.on("marked", (value) => [value.mark, Object.keys(value), value.length]);
  lines.push(handlers.run("marked", texts), texts.length);

  // A list in itself, through what doesn't say what it holds.
  interface Node {
    name: string;
    children: Node[];
    data?: unknown;
  }
  for (let i = 0; i < 3; i++) {
    const root: Node = { name: `root${i}`, children: [] };
    root.children.push({ name: "child", children: [], data: root.children });
    lines.push((root.children[0].data as Node[])[0].name, root.children.length);
  }
  return lines;
}

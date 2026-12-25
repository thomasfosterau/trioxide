// `Map`s and `Set`s whose keys and values have known types.

interface Product {
  slug: string;
  price: number;
}

class Lru<K, V> {
  private map = new Map<K, V>();
  private readonly limit: number;

  constructor(limit: number) {
    this.limit = limit;
  }

  get(key: K): V | undefined {
    const value = this.map.get(key);
    if (value !== undefined) {
      this.map.delete(key);
      this.map.set(key, value);
    }
    return value;
  }

  set(key: K, value: V): void {
    this.map.delete(key);
    this.map.set(key, value);
    if (this.map.size > this.limit) {
      const first = this.map.keys().next();
      if (!first.done) this.map.delete(first.value);
    }
  }

  get size(): number {
    return this.map.size;
  }
}

function lru(): string {
  const cache = new Lru<string, number>(3);
  let hits = 0;
  for (const word of ["a", "b", "a", "c", "d", "b", "a", "a", "d"]) {
    if (cache.get(word) === undefined) cache.set(word, word.charCodeAt(0));
    else hits++;
  }
  return `${hits} ${cache.size}`;
}

function products(): string {
  const all: Product[] = [];
  for (let i = 0; i < 20; i++) all.push({ slug: "p" + i, price: i * 3 });
  const bySlug = new Map<string, Product>();
  for (const product of all) bySlug.set(product.slug, product);
  let total = 0;
  for (let i = 0; i < 25; i++) {
    const product = bySlug.get("p" + i);
    if (product) total += product.price;
    else total += 1000;
  }
  bySlug.get("p1")!.price = 7;
  const missing = bySlug.get("none")?.price;
  return `${total} ${all[1].price} ${missing} ${bySlug.has("p2")} ${bySlug.has("x")}`;
}

function numbers(): string {
  const counts = new Map<number, number>();
  for (const n of [3, 1, 3, NaN, 0, NaN, 1, 3, -0]) counts.set(n, (counts.get(n) ?? 0) + 1);
  let out = "";
  for (const [key, count] of counts) out += `${key}:${count}:${1 / key} `;
  counts.forEach((count, key) => {
    out += key + count;
  });
  return out + counts.delete(3) + counts.delete(3) + counts.size;
}

function sets(): string {
  const seen = new Set<string>();
  let repeated = 0;
  for (const word of "the cat and the dog and the bird".split(" ")) {
    if (seen.has(word)) repeated++;
    seen.add(word);
  }
  const copy = new Set(seen);
  copy.delete("cat");
  copy.add("cow").add("ant");
  const sorted = [...copy].sort();
  const array = Array.from(seen);
  let all = "";
  copy.forEach((word) => {
    all += word.length;
  });
  for (const word of copy.values()) all += word[0];
  const unique = new Set([1, 2, 2, 3, 3, 3]);
  return `${repeated} ${sorted.join()} ${array.join("-")} ${all} ${unique.size}`;
}

function changes(): string {
  // What is added while it goes through a map comes too, and what is deleted doesn't.
  const map = new Map<number, string>([[1, "one"], [2, "two"], [3, "three"]]);
  let out = "";
  for (const [key, value] of map) {
    out += key + value + " ";
    if (key === 1) map.delete(2);
    if (key < 60) map.set(key + 10, "x");
    if (key > 20) map.delete(key);
  }
  out += map.size;
  for (const key of map.keys()) {
    if (key === 1) map.clear();
    if (map.size === 0 && key === 1) map.set(5, "five");
    out += " " + key;
  }
  const other = new Map(map);
  other.set(6, "six");
  return `${out} ${map.size} ${other.size} ${[...other.values()].join()} ${[...other.keys()].join()}`;
}

function byObject(): string {
  const a: Product = { slug: "a", price: 1 };
  const b: Product = { slug: "a", price: 1 };
  const stock = new Map<Product, number>();
  stock.set(a, 5).set(b, 6);
  stock.set(a, stock.get(a)! + 1);
  let out = "";
  for (const [product, count] of stock.entries()) out += product.slug + count;
  for (const [product] of stock) out += product.price;
  for (const [, count] of stock) out += count;
  const chosen = new Set<Product>();
  chosen.add(b);
  return `${out} ${chosen.has(a)} ${chosen.has(b)}`;
}

function groups(): string {
  const byLength = new Map<number, string[]>();
  for (const word of ["one", "three", "two", "seven", "four"]) {
    const group = byLength.get(word.length);
    if (group) group.push(word);
    else byLength.set(word.length, [word]);
  }
  const nested = new Map<string, Map<string, number>>();
  for (const [from, to] of [["a", "b"], ["a", "c"], ["b", "c"]]) {
    let edges = nested.get(from);
    if (!edges) nested.set(from, (edges = new Map()));
    edges.set(to, edges.size + 1);
  }
  let out = "";
  for (const [length, words] of byLength) out += `${length}=${words.join("+")} `;
  for (const [from, edges] of nested) for (const [to, weight] of edges) out += from + to + weight;
  return out;
}

class Node {
  name: string;
  next = new Map<string, Node>();
  constructor(name: string) {
    this.name = name;
  }
}

function graph(): string {
  // Cycles through maps.
  let names = "";
  for (let round = 0; round < 300; round++) {
    const nodes = new Map<string, Node>();
    for (const name of ["a", "b", "c"]) nodes.set(name, new Node(name));
    for (const from of nodes.values()) {
      for (const [name, to] of nodes) from.next.set(name, to);
    }
    if (round === 299) {
      for (const node of nodes.get("a")!.next.get("b")!.next.values()) names += node.name;
    }
  }
  return names;
}

function mixed(flag: boolean): string {
  const values = new Map<string, number | string | undefined>();
  values.set("a", 1);
  values.set("b", "two");
  values.set("c", undefined);
  let out = "";
  for (const [key, value] of values) out += `${key}${value}`;
  let none: Map<string, number> | undefined;
  if (flag) none = new Map([["z", 26]]);
  return `${out} ${values.has("c")} ${values.get("c")} ${none?.get("z")} ${none?.size}`;
}

function errors(): string {
  let map: Map<string, number> | undefined;
  if (Date.now() < 0) map = new Map();
  let out = "";
  try {
    map!.get("a");
  } catch (error) {
    out += (error as Error).message;
  }
  try {
    for (const [key] of map!) out += key;
  } catch (error) {
    out += ", " + (error as Error).message;
  }
  return out;
}

console.log(lru());
console.log(products());
console.log(numbers());
console.log(sets());
console.log(changes());
console.log(byObject());
console.log(groups());
console.log(graph());
console.log(mixed(true), mixed(false));
console.log(errors());
// Used as objects, they stay so.
const shown = new Map([["a", 1]]);
console.log(shown, new Set([1, "b"]));

// All of it runs when the module is evaluated.
export function main(): void {}

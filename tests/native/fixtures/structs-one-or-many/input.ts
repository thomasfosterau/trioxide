// Functions that take one value or an array of them, tested with Array.isArray.
import { again, wrap } from "./index.js";
import first, { size, toArray as listOf, type OneOrMany } from "./lists.js";
import * as named from "./named.js";
import { one } from "./named.js";

class Item {
  constructor(
    readonly id: number,
    readonly name: string,
  ) {}
  label() {
    return `${this.id}:${this.name}`;
  }
}

class Bag {
  private items: Item[] = [];
  add(it: Item | Item[]): this {
    if (Array.isArray(it)) {
      for (const one of it) this.items.push(one);
    } else {
      this.items.push(it);
    }
    return this;
  }
  put(it: OneOrMany<Item>, at?: number): void {
    const all = Array.isArray(it) ? it : [it];
    if (at === undefined) this.items.push(...all);
    else this.items.splice(at, 0, ...all);
  }
  early(it: Item | readonly Item[] | undefined): number {
    if (!it) return 0;
    if (!Array.isArray(it)) {
      this.items.push(it as Item);
      return 1;
    }
    return it.reduce((sum, one) => sum + this.early(one), 0);
  }
  text() {
    return this.items.map((it) => it.label()).join(" ");
  }
}

// Another class can stand in for this one, as it has no private members.
class Open {
  seen: string[] = [];
  note(it: string | string[]) {
    this.seen.push(Array.isArray(it) ? it.join("+") : it);
  }
}
class Loud extends Open {
  override note(it: string | string[]) {
    super.note(Array.isArray(it) ? it.map((one) => one.toUpperCase()) : it.toUpperCase());
  }
}
const plain: Open = {
  seen: [],
  note(it) {
    this.seen.push("plain", String(it));
  },
};

class Shape {
  #parts: number[] = [];
  extend(parts: number | number[], ...rest: number[]) {
    if (Array.isArray(parts)) this.#parts.push(...parts);
    else this.#parts.push(parts);
    this.#parts.push(...rest);
    return this.#parts.join();
  }
}

class Stack extends Array<Item> {}

type Tree = string | Tree[];
function flat(tree: Tree): string {
  if (Array.isArray(tree)) return `[${tree.map((it) => flat(it)).join()}]`;
  return tree;
}
function depth(tree: Tree): number {
  return Array.isArray(tree) ? 1 + Math.max(0, ...tree.map(depth)) : 0;
}
function changed(it: number | number[]) {
  if (!Array.isArray(it)) it = [it];
  return it.length;
}
function both(a: Item | Item[], b: Item | Item[]) {
  const text = (it: Item | Item[]): string =>
    Array.isArray(it) ? it.map((one) => one.label()).join("&") : it.label();
  return Array.isArray(a) && Array.isArray(b) ? a.length + b.length : text(a) + text(b);
}
// An array has this type too.
function counted(it: { length: number } | number[]) {
  return Array.isArray(it) ? "array" : "other";
}

export function main() {
  const [a, b, c] = [new Item(1, "a"), new Item(2, "b"), new Item(3, "c")];
  const bag = new Bag().add(a).add([b, c]);
  bag.put(a);
  bag.put([b], 0);
  const some: Item | Item[] = bag.text().length > 3 ? [c, c] : c;
  bag.add(some);
  const maybe = (n: number): Item | Item[] => (n > 1 ? [a, b] : c);
  bag.add(maybe(1)).add(maybe(2));
  console.log(bag.text(), bag.early([a, b]), bag.early(c), bag.early(undefined), bag.text());
  const stack = new Stack();
  stack.push(a, b);
  bag.add(stack);
  console.log(bag.text());

  for (const it of [new Open(), new Loud(), plain]) {
    it.note("x");
    it.note(["y", "z"]);
    console.log(it.seen.join());
  }
  const numbers = [1, 2] as const;
  console.log(new Shape().extend(1, 2, 3), new Shape().extend([1, 2], 4));
  const shape = new Shape();
  console.log(shape.extend(...([5, 6] as [number, number])), shape.extend([...numbers]));

  console.log(listOf(a).map((it) => it.label()), listOf([b, c]).length, again("q"), again([1]));
  console.log(listOf([[1], [2, 3]]).length, listOf<number | number[]>([[1], 2]).length);
  console.log(size("ab"), size(["a", "b"], 1), size("a", [1, 2, 3]), first(4), first([5, 6]));
  console.log(wrap("a"), wrap(["a", "b"]));
  console.log(flat(["a", ["b", ["c"]], "d"]), flat("e"), depth([["x"], "y"]), depth("z"));
  console.log(changed(1), changed([1, 2, 3]));
  console.log(both(a, b), both([a], [b, c]), both(a, [b, c]));
  console.log(counted([1]), counted("text"), counted({ length: 3 }));
  console.log(Object.keys(named).join(), one(7), one([8, 9]), named.one([1]));
  const unknown: any = [a];
  console.log(listOf(unknown).length, listOf(JSON.parse("[1,2]")).length, listOf(null).length);
}

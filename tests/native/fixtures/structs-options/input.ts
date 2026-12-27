// Options that no caller gives, or only some do.

class Cache {
  #items = new Map<string, number>();
  add(key: string): number {
    const size = this.#items.size;
    this.#items.set(key, size);
    return size;
  }
  get size(): number {
    return this.#items.size;
  }
}

interface Config {
  cache?: Cache;
  name?: string;
  retries?: number;
  onAdd?: (key: string) => void;
}

class Client {
  #cache: Cache;
  readonly name: string;
  private retries: number;
  constructor(private config: Config = {}) {
    this.#cache = config.cache || new Cache();
    this.name = config.name ?? "none";
    this.retries = config.retries === undefined ? 3 : config.retries;
  }
  add(key: string): number {
    this.config.onAdd?.(key);
    return this.#cache.add(key) + this.retries * 100;
  }
  size(): number {
    return this.#cache.size;
  }
}

interface Shape {
  width: number;
  label?: string;
  scale?: number;
}
function describe(shape: Shape): string {
  const { width, label = "plain", scale } = shape;
  return `${label} ${width} ${scale} ${typeof shape.scale}`;
}

// Assigned later: the order of its properties is when they were assigned.
interface Note {
  text: string;
  author?: string;
  tags?: string[];
}
function later(isSigned: boolean): Note {
  const note: Note = { text: "hello" };
  if (isSigned) note.author = "me";
  note.tags = [];
  return note;
}

interface Parsed {
  id: number;
}
function parsed(text: string): string {
  const value = JSON.parse(text) as Parsed;
  return `${value.id} ${(value as Parsed & { extra?: string }).extra}`;
}

// Only the patterns name what no caller gives.
class Leaf {
  below: Leaf | undefined;
  constructor(readonly value: number) {}
}
class Tree {
  root: Leaf;
  onChange: (count: number) => string;
  constructor({ root, onChange = (count: number) => `changed ${count}` }: {
    root: Leaf;
    onChange?: (count: number) => string;
  }) {
    this.root = root;
    this.onChange = onChange;
  }
}
function opened({ depth, indent = depth * 2, toString: text }: {
  depth: number;
  indent?: number;
  toString?: () => string;
}): string {
  return `${depth} ${indent} ${typeof text}`;
}
function grown(size: number): string {
  const tree = new Tree({ root: new Leaf(0) });
  let current = tree.root;
  for (let i = 1; i < size; i++) current = current.below = new Leaf(i);
  let sum = 0;
  for (let it: Leaf | undefined = tree.root; it; it = it.below) sum += it.value;
  return `${sum} ${tree.onChange(size)}`;
}

export function main(): void {
  console.log(grown(4), opened({ depth: 1 }));
  const first = new Client();
  const second = new Client({ name: "second" });
  console.log(first.name, second.name, first.add("a"), first.add("b"), second.add("c"), first.size());
  console.log(describe({ width: 2 }), describe({ width: 3 }));
  const note = later(true);
  console.log(note.text, note.author, note.tags?.length, later(false).author);
  console.log(later(true), JSON.stringify(later(false)), Object.keys(later(true)));
  console.log(parsed('{"id":1,"extra":"kept"}'), parsed('{"id":2}'));
  const plain: { a: number; toFixed?: () => string } = { a: 1 };
  console.log(plain.toFixed, String(plain.toString()), "toFixed" in plain);
}

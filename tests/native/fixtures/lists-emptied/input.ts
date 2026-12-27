interface Item { name: string; next?: Item }

class Batcher {
  private pending: Item[] = [];
  private sizes: number[] = [];
  flushed: Item[][] = [];
  constructor(private readonly limit: number) {}
  add(name: string): this {
    this.pending.push({ name });
    this.sizes.push(name.length);
    if (this.pending.length >= this.limit) this.flush();
    return this;
  }
  flush(): void {
    this.flushed.push(this.pending);
    this.pending = [];
    this.sizes = [];
  }
  drop(): string[] {
    const first = this.pending[0];
    const names: string[] = [];
    for (const item of this.pending) {
      names.push(item.name);
      this.pending = [];
      this.pending.push({ name: item.name + "!" });
    }
    this.pending = [];
    if (first) names.push(first.name);
    return names;
  }
  refill(count: number): number {
    const old = this.sizes;
    this.sizes = [];
    for (let i = 0; i < count; i++) this.sizes.push(i);
    let sum = 0;
    for (const size of this.sizes) sum += size;
    return sum * 1000 + old.length;
  }
  get state(): string {
    return `${this.pending.length} ${this.sizes.join()} ${this.sizes[0]} ${this.flushed.length}`;
  }
}

class Tree {
  children: Tree[] = [];
  constructor(readonly name: string, readonly parent?: Tree) {
    parent?.children.push(this);
  }
  prune(): number {
    const count = this.children.length;
    this.children = [];
    return count;
  }
}

/** Arguments that replace the list or map whose method is called with them. */
class Replacing {
  items: string[] = ["first"];
  names = new Map<string, number>([["a", 1], ["b", 2]]);
  owner?: Replacing;
  owned: Replacing[] = [];
  private replace(): string {
    this.items = [];
    this.names = new Map([["a", 10]]);
    return "a";
  }
  private keep(): string {
    return `${this.items.length}`;
  }
  run(): string {
    const { items, names } = this;
    this.items.push(this.replace());
    const found = this.names.get(this.keep());
    this.items.push(this.keep(), this.keep());
    const sizes = [items.length, this.items.length, names.size, this.names.size];
    const got = this.names.get(this.replace());
    this.names.set(this.replace(), 5).set("c", 6);
    this.names.set("d", this.names.size);
    this.names.forEach((value, name) => {
      if (value < 20) this.names = new Map([[name, 30]]);
    });
    return [sizes, found, got, [...this.names.entries()].join(";"), this.names.has("c")].join(" ");
  }
  /** Takes out what may be all that has the list it is in. */
  release(): number {
    const count = this.owned.length;
    this.owned[0]?.owned.pop();
    this.owned.pop()?.owned.push(new Replacing());
    return count - this.owned.length;
  }
}

export function main(): void {
  const replacing = new Replacing();
  replacing.owned.push(new Replacing(), new Replacing());
  console.log(replacing.run(), replacing.release(), replacing.release(), replacing.release());
  const batcher = new Batcher(3);
  for (const name of ["a", "bb", "ccc", "dddd", "e"]) batcher.add(name);
  console.log(batcher.state, JSON.stringify(batcher.flushed));
  console.log(batcher.drop(), batcher.state);
  batcher.flush();
  batcher.flush();
  console.log(batcher.state);
  for (const count of [3, 1000, 2, 0]) console.log(batcher.refill(count), batcher.state.length);

  const root = new Tree("root");
  const kept = new Tree("kept", root);
  for (let i = 0; i < 5; i++) new Tree(`child ${i}`, i % 2 ? root : kept);
  console.log(root.prune(), root.children.length, kept.children.map((it) => it.name), kept.parent?.name);
  const again = new Tree("again", root);
  console.log(root.children[0] === again, root.prune(), root.children.length);
  // Something else has the list.
  const before = kept.children;
  console.log(kept.prune(), before.length, kept.children === before, kept.children.length);

  const lists = { rows: [] as number[], holes: [] as (number | undefined)[] };
  lists.rows.push(1, 2);
  lists.holes[3] = 4;
  lists.holes.length = 10;
  lists.rows = [];
  lists.holes = [];
  console.log(lists, lists.holes.length);
  lists.holes.push(1);
  console.log(lists.holes);
  let chain: Tree = root;
  for (let i = 0; i < 100_000; i++) chain = new Tree("", chain);
  root.children = [];
  console.log(root.children.length);
}

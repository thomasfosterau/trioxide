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

export function main(): void {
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

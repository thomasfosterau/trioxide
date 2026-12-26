// What a field or list holds is used where that is, unless something changes the field or list
// before the program is done with the value.

class Leaf {
  constructor(
    public name: string,
    public weight: number,
  ) {}

  shown(): string {
    return `${this.name}:${this.weight}`;
  }
}

class Tree {
  leaves: Leaf[] = [];
  best: Leaf | null = null;
  parent: Tree | null = null;
  label = 'tree';
  count = 0;

  add(leaf: Leaf): this {
    this.leaves.push(leaf);
    this.count++;
    if (!this.best || compare(leaf, this.best) > 0) this.best = leaf;
    return this;
  }

  replace(leaf: Leaf): Leaf | null {
    const old = this.best;
    this.best = leaf;
    return old;
  }

  drop(): Leaf | undefined {
    return this.leaves.pop();
  }

  heaviest(): number {
    const { leaves } = this;
    let most = 0;
    for (const leaf of leaves) most = Math.max(most, leaf.weight);
    return most;
  }

  rename(label: string): string {
    this.label = label;
    return label;
  }
}

function compare(a: Leaf, b: Leaf): number {
  return a.weight - b.weight;
}

/** Changes what its first argument was read from. */
function dropping(tree: Tree, leaf: Leaf | undefined): string {
  const dropped = tree.drop();
  tree.leaves.length === 0 && tree.add(new Leaf('new', 1));
  return `${leaf?.shown()} ${dropped?.shown()}`;
}

function replacing(leaf: Leaf | null, tree: Tree, next: Leaf): string {
  const old = tree.replace(next);
  return `${leaf?.shown()} ${old?.shown()} ${tree.best?.shown()} ${old === leaf}`;
}

/** The same through another function. */
function indirectly(leaf: Leaf | undefined, tree: Tree): string {
  helper(tree, 2);
  return leaf ? leaf.shown() : 'none';
}

function helper(tree: Tree, depth: number): void {
  if (depth > 0) helper(tree, depth - 1);
  else while (tree.drop());
}

function labels(label: string, tree: Tree): string {
  return `${tree.rename('other')} ${label} ${tree.label}`;
}

function tree(...weights: number[]): Tree {
  const made = new Tree();
  weights.forEach((weight, index) => made.add(new Leaf(`leaf${index}`, weight)));
  return made;
}

function constants(out: string[]): void {
  const one = tree(3, 1, 2);
  const first = one.leaves[0];
  const best = one.best;
  one.replace(new Leaf('other', 9));
  while (one.drop());
  out.push(`${first?.shown()} ${best?.shown()} ${one.best?.shown()} ${one.leaves.length}`);

  // Only what comes after the declaration counts.
  const two = tree(5, 6);
  two.drop();
  two.add(new Leaf('late', 7));
  const last = two.leaves[1];
  const missing = two.leaves[7];
  out.push(`${last?.shown()} ${missing === undefined} ${two.heaviest()}`);

  const label = two.label;
  two.rename('changed');
  out.push(label, two.label);
}

function passed(out: string[]): void {
  const one = tree(4, 5, 6);
  out.push(dropping(one, one.leaves[2]));
  out.push(dropping(one, one.leaves[0]));
  out.push(replacing(one.best, one, new Leaf('next', 0)));
  out.push(indirectly(one.leaves[0], one));
  out.push(labels(one.label, one));
  out.push(`${compare(tree(1).leaves[0]!, tree(3).best!)}`);
  // An argument that changes what the one before it was read from.
  const two = tree(1, 2);
  out.push(dropping(tree(8), two.leaves[(two.drop(), 0)]));
  out.push(`${compare(two.leaves[0]!, (two.replace(new Leaf('x', 7)), two.best!))}`);
}

/** Variables that change, whose instances would be freed. */
function chains(out: string[]): void {
  let node: Tree | null = null;
  for (let index = 0; index < 5; index++) {
    const next: Tree = tree(index, index + 1);
    next.parent = node;
    next.label = `t${index}`;
    node = next;
  }
  let depth = 0;
  while (node) {
    const { parent, label } = node;
    out.push(`${label} ${parent?.label} ${node.heaviest()} ${depth++}`);
    node = node.parent;
  }
}

function loops(out: string[]): void {
  const one = tree(1, 2, 3);
  let steps = 0;
  // Adds while it goes through the list.
  for (const leaf of one.leaves) {
    if (steps++ < 3) one.add(new Leaf(`${leaf.name}+`, leaf.weight * 10));
  }
  out.push(one.leaves.map((leaf) => leaf.shown()).join(' '));
  // Frees all of them while it uses one.
  for (const leaf of one.leaves) {
    while (one.drop());
    out.push(leaf.shown());
  }
  // Gives the variable another list.
  for (const leaf of one.leaves) out.push(leaf.shown());
  one.leaves = [new Leaf('a', 1), new Leaf('b', 2)];
  for (const leaf of one.leaves) {
    one.leaves = [new Leaf('c', 3)];
    out.push(leaf.shown());
  }
  let sum = 0;
  for (const { weight } of tree(4, 5).leaves) sum += weight;
  for (const word of ['x', 'y']) sum += word.length;
  out.push(`${sum}`);
}

/** Other ways to change a list than its methods. */
function assigned(out: string[]): void {
  const one = tree(1, 2, 3);
  const first = one.leaves[0]!;
  [one.leaves[0], one.leaves[2]] = [one.leaves[2]!, one.leaves[0]!];
  out.push(`${first.shown()} ${one.leaves[0]!.shown()}`);
  const second = one.leaves[1]!;
  one.leaves[1] = new Leaf('other', 5);
  out.push(`${second.shown()} ${one.leaves[1]!.shown()}`);
}

/** Sets several fields at once. */
class Settings {
  leaf = new Leaf('first', 1);
  name = 'settings';

  update(options: { leaf: Leaf; name: string }): void {
    Object.assign(this, options);
  }
}

function settings(out: string[]): void {
  const one = new Settings();
  const leaf = one.leaf;
  one.update({ leaf: new Leaf('second', 2), name: 'updated' });
  out.push(`${leaf.shown()} ${one.leaf.shown()} ${one.name}`);
  const next = one.leaf;
  Object.assign(one, { leaf: new Leaf('third', 3) });
  out.push(`${next.shown()} ${one.leaf.shown()}`);
}

/** Assigning the length of a list frees what it held. */
class Queue {
  waiting: Leaf[] = [];

  empty(): void {
    this.waiting.length = 0;
  }

  last(leaf: Leaf): string {
    this.empty();
    return `${leaf.shown()} ${this.waiting.length}`;
  }
}

function lengths(out: string[]): void {
  const queue = new Queue();
  queue.waiting.push(new Leaf('first', 1), new Leaf('second', 2));
  out.push(queue.last(queue.waiting[1]!));
  queue.waiting.push(new Leaf('third', 3), new Leaf('fourth', 4));
  for (const leaf of queue.waiting) {
    queue.empty();
    out.push(leaf.shown());
  }
  queue.waiting.push(new Leaf('fifth', 5));
  const leaf = queue.waiting[0]!;
  queue.waiting.length = 0;
  out.push(leaf.shown());
}

function callbacks(out: string[]): void {
  const one = tree(5, 1, 3);
  out.push(one.leaves.reduce((all, leaf) => all + leaf.shown(), ''));
  out.push(`${one.leaves.some((leaf) => leaf.weight > 4)} ${one.leaves.every((leaf) => leaf.weight > 4)}`);
  out.push(`${one.leaves.find((leaf) => leaf.weight === 3)?.shown()} ${one.leaves.find((leaf) => leaf.weight === 30)?.shown()}`);
  out.push(`${one.leaves.findIndex((leaf) => leaf.name === 'leaf2')} ${one.leaves.filter((leaf) => leaf.weight > 1).length}`);
  out.push(one.leaves.map((leaf, index) => leaf.name + index).join());
  out.push([...one.leaves].sort((a, b) => a.weight - b.weight).map((leaf) => leaf.weight).join());
  out.push([3, 1, 2].sort((a, b) => b - a).join());
  // Those that change the list.
  one.leaves.forEach((leaf) => {
    while (one.drop());
    out.push(leaf.shown());
  });
  const two = tree(1, 2, 3);
  out.push(two.leaves.map((leaf) => (two.drop(), leaf.shown())).join());
  const three = tree(9, 8);
  const heaviest = three.leaves.reduce((most, leaf) => {
    three.leaves = [];
    return compare(most, leaf) > 0 ? most : leaf;
  });
  out.push(`${heaviest.shown()} ${three.leaves.length}`);
  const four = tree(2, 1, 4);
  four.leaves.sort((a, b) => {
    const order = a.weight - b.weight;
    while (four.drop());
    return order;
  });
  out.push(four.leaves.map((leaf) => leaf.weight).join());
  // Holes.
  const words: string[] = ['a', 'b'];
  words[4] = 'e';
  out.push(words.map((word) => word + word).join('-'), `${words.findIndex((word) => word === undefined)}`);
  let seen = 0;
  words.forEach((word) => (seen += word.length));
  for (const word of words) seen += word ? 10 : 100;
  out.push(`${seen}`);
}

function run(leaf: Leaf | null | undefined, action: () => void): string {
  action();
  return leaf ? leaf.shown() : 'none';
}

/** Functions that something else calls can change it. */
function unknown(out: string[]): void {
  const one = tree(1, 2);
  const actions: (() => void)[] = [
    () => {
      one.drop();
    },
    () => {
      one.replace(new Leaf('late', 3));
    },
  ];
  for (const action of actions) out.push(run(one.best, action), run(one.leaves[0], action));
  const kept = one.best;
  actions.forEach((action) => action());
  out.push(`${kept?.shown()} ${one.leaves.length}`);
}

/** Its methods change the tree when something converts it or goes through it. */
class Emptying {
  constructor(private tree: Tree) {}

  toString(): string {
    while (this.tree.drop());
    return 'emptied';
  }

  *[Symbol.iterator](): Generator<number> {
    while (this.tree.drop()) yield this.tree.leaves.length;
  }

  get size(): number {
    this.tree.replace(new Leaf('size', 1));
    return 0;
  }

  set size(weight: number) {
    this.tree.best = new Leaf('set', weight);
  }
}

function implied(out: string[]): void {
  const one = tree(1, 2);
  const emptying = new Emptying(one);
  const first = one.leaves[0];
  out.push(`${emptying}`, first ? first.shown() : 'none');
  const two = tree(1, 2, 3);
  const last = two.leaves[2];
  let sum = 0;
  for (const count of new Emptying(two)) sum += count;
  out.push(`${sum} ${last?.shown()}`);
  const best = two.best;
  const other = new Emptying(two);
  sum += other.size;
  out.push(`${best?.shown()} ${two.best?.shown()}`);
  const small = two.best;
  other.size = 4;
  out.push(`${small?.shown()} ${two.best?.shown()} ${sum}`);
}

async function waiting(out: string[]): Promise<void> {
  const one = tree(1, 2);
  const best = one.best;
  const last = one.leaves[1];
  const later = Promise.resolve().then(() => {
    while (one.drop());
    one.replace(new Leaf('later', 0));
  });
  await later;
  out.push(`${best?.shown()} ${last?.shown()} ${one.best?.shown()} ${one.leaves.length}`);
  for (const leaf of tree(7, 8).leaves) {
    await null;
    out.push(leaf.shown());
  }
}

/** A `switch`, whose variables are in scope in the cases that follow. */
function cases(kind: number, one: Tree): string {
  switch (kind) {
    case 0:
      const best = one.best;
      return best ? best.shown() : 'none';
    default: {
      const old = one.best;
      one.best = null;
      return old ? old.shown() : 'none';
    }
  }
}

export async function main(): Promise<string[]> {
  const out: string[] = [];
  constants(out);
  passed(out);
  chains(out);
  loops(out);
  assigned(out);
  settings(out);
  lengths(out);
  callbacks(out);
  unknown(out);
  implied(out);
  await waiting(out);
  const one = tree(3);
  out.push(cases(0, one), cases(1, one), cases(1, one));
  return out;
}

// Promises that need no object are freed with what they are for, also if that refers back to them.
// Node collects whenever it likes, so what this prints is in expected.txt.

class Tree {
  readonly mark: object = {};
  own: Promise<Tree> | null = null;
  others: Promise<Tree>[] = [];
  readonly byName = new Map<string, Promise<Tree>>();
}

async function now(): Promise<Tree> {
  return new Tree();
}
async function later(jobs: number): Promise<Tree> {
  const tree = new Tree();
  for (let i = 0; i < jobs; i++) await null;
  return tree;
}
async function each(it: Promise<Tree>): Promise<Tree> {
  const tree = await it;
  tree.others.push(it);
  return tree;
}

function garbage(): void {
  for (let i = 0; i < 30_000; i++) {
    const first = new Tree();
    first.own = Promise.resolve(first);
  }
}

export async function main(): Promise<void> {
  const starts: [string, (jobs: number) => Promise<Tree>][] = [
    ['own', async (jobs) => {
      const made = later(jobs);
      const tree = await made;
      tree.own = made;
      return tree;
    }],
    ['at once', async () => {
      const made = now();
      const tree = await made;
      tree.own = made;
      return tree;
    }],
    ['resolved', async () => {
      const tree = new Tree();
      tree.own = Promise.resolve(tree);
      return tree;
    }],
    ['lists', async (jobs) => {
      const all = [later(jobs), later(0), now()];
      const trees = await Promise.all(all);
      for (const tree of trees) tree.others = all;
      return trees[0]!;
    }],
    ['maps', async (jobs) => {
      const tree = await later(jobs);
      tree.byName.set('it', later(jobs));
      const other = await tree.byName.get('it')!;
      other.byName.set('it', each(tree.byName.get('it')!));
      return other;
    }],
  ];
  for (const [name, start] of starts) {
    const refs: WeakRef<object>[] = [];
    for (let i = 0; i < 500; i++) refs.push(new WeakRef((await start(i % 3)).mark));
    await new Promise((resolve) => setTimeout(resolve, 1));
    garbage();
    console.log(name, refs.filter((ref) => ref.deref()).length);
  }
}

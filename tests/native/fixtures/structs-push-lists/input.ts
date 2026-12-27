// `list.push(...other)` adds the elements without another list in between.

interface Item {
  id: number;
  children: Item[];
}

function own(): string {
  const list = [1, 2, 3];
  const length = list.push(...list);
  return `${length} ${list.join()}`;
}

function flatten(items: Item[]): Item[] {
  const out: Item[] = [];
  for (const item of items) {
    out.push(item);
    out.push(...flatten(item.children));
  }
  return out;
}

function holes(): string {
  const from = new Array<number>(3);
  from[1] = 5;
  const to = [0];
  to.push(...from);
  return `${to.length} ${1 in to} ${to.join()}`;
}

function maybe(more: number[] | undefined): string {
  const list = [1];
  try {
    list.push(...more!);
  } catch (error) {
    return `${(error as Error).name} ${list.length}`;
  }
  return list.join();
}

export function main(): void {
  console.log(own());
  const tree: Item[] = [
    { id: 1, children: [{ id: 2, children: [] }, { id: 3, children: [{ id: 4, children: [] }] }] },
    { id: 5, children: [] },
  ];
  console.log(
    flatten(tree)
      .map((it) => it.id)
      .join(),
  );
  tree.push(...tree[0]!.children);
  tree[1]!.children.push(...tree.slice(0, 1));
  console.log(tree.length, tree[1]!.children[0] === tree[0]);
  console.log(holes(), maybe([]), maybe([2, 3]), maybe(undefined));
}

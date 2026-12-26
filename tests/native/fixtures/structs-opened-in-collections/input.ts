// Collections of any values, among which are objects of literals that typed code uses too.
interface Item {
  id: number;
  label: string;
}

function make(id: number): Item {
  const item: Item = { id, label: `item ${id}` };
  return item;
}

function bump(item: Item): number {
  item.id += 1;
  return item.id;
}

function describe(values: unknown[]): string {
  const counts = new Map<unknown, number>();
  const seen = new Set<unknown>();
  for (const value of values) {
    counts.set(value, (counts.get(value) ?? 0) + 1);
    seen.add(value);
  }
  return `${[...counts.values()].join()} ${seen.size}`;
}

export function main(): void {
  const item = make(1);
  const parsed: unknown = JSON.parse('{"id": 5}');
  console.log(describe([item, 1, item, parsed, "a", make(1)]), bump(item));
  const counts = new Map<unknown, number>();
  for (const key of [item, parsed, "a", item]) counts.set(key, (counts.get(key) ?? 0) + bump(item));
  console.log(counts.get(item), counts.get(parsed), counts.has(make(2)), counts.size);
  counts.delete(item);
  counts.set(item, 9);
  console.log([...counts.values()].join(), JSON.stringify([...counts]));
  for (const key of counts.keys()) if (typeof key === "object") console.log(key === item, (key as Item).id);
}

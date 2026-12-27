// Lists whose type some code doesn't know, which gives them elements of which it doesn't either.

interface Item {
  id: number;
  name: string;
}

type Change = (list: any, ...others: any[]) => any;

const changes: Record<string, Change> = {
  pop: (list) => list.pop(),
  shift: (list) => list.shift(),
  reverse: (list) => list.reverse(),
  sort: (list) => list.sort((a: any, b: any) => (a.id ?? a) - (b.id ?? b)),
  rotate: (list) => {
    list.push(list.shift());
    return list.length;
  },
  add: (list, item: Item) => list.push(item),
  first: (list, item: Item) => list.unshift(item),
  splice: (list) => list.splice(1, 1),
  insert: (list, item: Item) => list.splice(1, 0, item, item),
  shorten: (list) => {
    list.length = 1;
  },
  lengthen: (list) => {
    list.length += 2;
  },
  remove: (list) => delete list[0],
  assign: (list, item: Item) => {
    list[0] = item;
    list[list.length] = item;
  },
  far: (list, item: Item) => {
    list[list.length + 2] = item;
  },
  fill: (list) => list.fill(list[0]),
  copy: (list) => list.copyWithin(1, 0, 2),
  clear: (list) => {
    list.length = 0;
  },
  apply: (list, item: Item) => list.push.apply(list, [item, item]),
  spread: (list, item: Item) => list.push(...[item, item]),
  swap: (list) => {
    const first = list[0];
    list[0] = list[1];
    list[1] = first;
  },
};

function items(count: number): Item[] {
  const list: Item[] = [];
  for (let i = 0; i < count; i++) list.push({ id: (i * 7) % 5, name: `item ${i}` });
  return list;
}

function describe(list: Item[]): string {
  let text = `${list.length}:`;
  for (const it of list) text += it === undefined ? " none" : ` ${it.id}${it.name}`;
  for (let i = 0; i < list.length; i++) text += i in list ? "+" : "-";
  return text;
}

function sum(list: number[]): number {
  let total = 0;
  for (let i = 0; i < list.length; i++) total += list[i] ?? 100;
  return total;
}

export function main() {
  const lines: unknown[] = [];
  for (const [name, change] of Object.entries(changes)) {
    const list = items(4);
    const numbers = [4, 2.5, 3, 1];
    const result = change(list, { id: 42, name: "new" });
    lines.push(name, typeof result === "object" ? "object" : result, describe(list));
    if (!["add", "first", "insert", "assign", "far", "apply", "spread"].includes(name)) {
      change(numbers);
      lines.push(sum(numbers), numbers.length, numbers);
    }
  }

  // Changes while other code goes through the list.
  const list = items(5);
  let seen = "";
  for (const it of list) {
    seen += it.name;
    if (it.id === 2) changes.pop(list);
    if (list.length < 6 && it.id === 4) changes.add(list, { id: 1, name: "late" });
  }
  lines.push(seen, list.length);
  list.forEach((it, index) => {
    if (index === 1) changes.shift(list);
    seen = `${index}${it.name}`;
  });
  lines.push(seen, list.map((it) => it.id));

  // What an element was stays the same after it is gone.
  const first = list[0];
  changes.clear(list);
  lines.push(first.name, list.length, list[0]?.name);
  return lines;
}

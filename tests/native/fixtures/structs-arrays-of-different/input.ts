// Arrays of things that have little in common keep the types of what they hold.
type Status = 'open' | 'paid' | 'gone';
interface Order {
  id: number;
  status: Status;
  paid: number;
  lines: { sku: string; count: number }[];
  notes: string[];
}

function orders(count: number): Map<number, Order> {
  const all = new Map<number, Order>();
  for (let id = 0; id < count; id++) {
    all.set(id, { id, status: 'open', paid: 0, lines: [{ sku: `s${id}`, count: id }], notes: [] });
  }
  for (const order of all.values()) {
    if (order.id % 3 === 1) {
      order.status = 'paid';
      order.paid += order.id * 2;
    } else if (order.id % 3 === 2) order.status = 'gone';
    order.notes.push(order.status);
  }
  return all;
}

function report(count: number) {
  const all = orders(count);
  const counts: Record<Status, number> = { open: 0, paid: 0, gone: 0 };
  for (const order of all.values()) counts[order.status]++;
  return [counts, all.get(1), all.size];
}

function pages() {
  return [
    { total: 3, items: [{ sku: 'a', price: 1 }] },
    { total: 1, items: [] },
  ];
}

const run = (name: string, make: () => unknown) => console.log(name, make(), JSON.stringify(make()));

class Point {
  constructor(
    readonly x: number,
    readonly y: number,
  ) {}
  get length() {
    return Math.hypot(this.x, this.y);
  }
}

type Shape = { kind: 'circle'; radius: number } | { kind: 'square'; side: number; color?: string };
const area = (it: Shape) => (it.kind === 'circle' ? it.radius * 3 : it.side ** 2);

export function main() {
  run('report', () => report(7));
  run('pages', pages);
  run('sums', () => [1, 2]);

  // Used as lists after all.
  const mixed = [new Map([['a', 1]]), new Point(3, 4), { name: 'x', size: 2 }];
  console.log(mixed.length, mixed.map((it) => typeof it).join());
  mixed.push({ name: 'y', size: 3 });
  for (const it of mixed) {
    if (it instanceof Point) console.log(it.length);
    else if (it instanceof Map) console.log(it.get('a'));
    else console.log(it.name, it.size);
  }

  // What the array holds is the same object.
  const counts: Record<string, number> = { a: 1 };
  const user = { name: 'Ann', visits: 1 };
  const both: unknown[] = [counts, user];
  counts['b'] = 2;
  user.visits++;
  console.log(both, both[0] === counts, both[1] === user);
  (both[1] as { visits: number }).visits = 9;
  console.log(user.visits);

  // Variants of a union stay in one list.
  const shapes: Shape[] = [
    { kind: 'circle', radius: 2 },
    { kind: 'square', side: 3, color: 'red' },
  ];
  shapes.push({ kind: 'square', side: 1 });
  console.log(shapes.map(area), shapes);

  const [first, second] = [{ left: 1, right: 2 }, { text: 'a', tags: ['b'] }];
  console.log(first.left + first.right, second.text, second.tags);
}

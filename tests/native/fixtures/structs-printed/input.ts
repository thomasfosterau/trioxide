// `console` prints structs like objects.

interface Order {
  id: number;
  name: string;
  tags: string[];
  paid: boolean;
  note?: string;
  parent: Order | null;
}

function order(id: number, name: string, parent: Order | null): Order {
  return { id, name, tags: [`t${id}`, 'x'], paid: id > 1, note: undefined, parent };
}

interface Node {
  value: number;
  next: Node | null;
  others: Node[];
}

function chain(length: number): Node {
  let first: Node = { value: 0, next: null, others: [] };
  for (let i = 1; i < length; i++) first = { value: i, next: first, others: [] };
  return first;
}

function change(it: { x: number }): number {
  it.x = 10;
  return it.x;
}

export function main(): void {
  const orders: Order[] = [order(1, 'one', null)];
  orders.push(order(2, "it's", orders[0]));
  let sum = 0;
  for (const it of orders) sum += it.id + it.tags.length;
  console.log(orders, sum);
  console.log('order:', orders[1], orders[7], orders[1].parent === orders[0]);
  console.error(orders[0].tags);
  console.info(orders.map((it) => it.id), orders.map((it) => it.paid));

  // The same object twice, and inside of itself.
  const a: Node = { value: 1, next: null, others: [] };
  const b: Node = { value: 2, next: a, others: [a, a] };
  console.log(b, a);
  a.next = b;
  a.others.push(a);
  console.log(b);
  console.log([a, b].length, a.others);

  // Far in: nearer places of an object count.
  const long = chain(20000);
  console.log(long);
  let far = long;
  for (let i = 0; i < 6; i++) far = far.next!;
  console.log([long, far]);
  console.log('%o and %O, %s %d %i', chain(9), chain(9), chain(2), 5, chain(1));
  console.log('%j', chain(12));
  console.log(chain(2).value, '%j', chain(9));
  console.log(`${sum}%`, chain(1), '%s');

  // What is changed by a later argument.
  const point = { x: 1 };
  console.log(point, change(point), point.x);

  // Empty ones, holes and special numbers.
  const list: number[] = [];
  console.log(list, [] as string[], {});
  list[3] = 5;
  console.log(list);
  list.push(NaN, -0);
  console.log(list, new Array<number>(4));
  const flags = [true, false];
  flags[3] = true;
  console.log(flags, [0, 1, 2, 3, 4, 5, 6, 7].map((it) => ({ it, half: it / 2 })));
  const many: number[] = [];
  for (let i = 0; i < 120; i++) many.push(i * i);
  console.log(many);
  const words: string[] = [];
  for (let i = 0; i < 30; i++) words.push('w'.repeat(i));
  console.log(words);

  // A property that isn't there isn't `undefined`.
  const some: { a: number; b?: number }[] = [{ a: 1 }, { a: 2, b: 3 }, { a: 4, b: undefined }];
  console.log(some, some[0].b);
  const { a: first, ...rest } = { a: 1, b: 2, c: 3 };
  console.log(first, rest, { ...rest, a: 5 });
}

// `JSON.parse` whose text doesn't have the declared type. Node goes on with the wrong value;
// compiled programs rely on types, so they throw where the value comes in.

interface Order {
  id: number;
  customer: { name: string; email?: string };
  lines: { sku: string; amounts: number[] }[];
  paid: boolean;
}

function total(text: string): string {
  try {
    const order = JSON.parse(text) as Order;
    const count = order.lines.reduce((all, line) => all + line.amounts.length, 0);
    return `${order.id} ${order.customer.name} ${order.customer.email ?? 'none'} ${count} ${order.paid}`;
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

const order = {
  id: 1,
  customer: { name: 'a' },
  lines: [{ sku: 'x', amounts: [1, 2] }],
  paid: true,
};
const texts: unknown[] = [
  order,
  { ...order, id: '1' },
  { ...order, paid: null },
  { ...order, customer: 'a' },
  { ...order, customer: { name: 'a', email: 5 } },
  { ...order, customer: {} },
  { ...order, lines: {} },
  { ...order, lines: [order.lines[0], { sku: 'é€', amounts: [1, 'two'] }] },
  [],
  null,
];

/** The same for unions, in a type that contains itself. */
interface Node {
  label: string | { text: string };
  size: number | boolean | number[];
  children: (Node | string)[];
  hidden?: false | { since: number };
}

function labels(text: string): string {
  try {
    const { label, size, children, hidden } = JSON.parse(text) as Node;
    const own = typeof label === 'string' ? label : label.text;
    let last = '';
    for (const child of children) last += typeof child === 'string' ? child : child.children.length;
    return `${own} ${typeof size === 'object' ? size.length : size} ${last} ${hidden ? hidden.since : 'shown'}`;
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

const node = { label: 'a', size: 1, children: [] };
const nodes: unknown[] = [
  node,
  { ...node, label: 5 },
  { ...node, label: { text: 5 } },
  { ...node, label: ['a'] },
  { ...node, size: 'big' },
  { ...node, size: null },
  { ...node, hidden: { since: 2 } },
  { ...node, hidden: true },
  { ...node, size: [1, false] },
  { ...node, children: [{ ...node, children: ['b', { ...node, children: [true] }] }] },
];

export function main(): void {
  for (const text of texts) console.log(total(JSON.stringify(text)));
  for (const text of nodes) console.log(labels(JSON.stringify(text)));
}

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

export function main(): void {
  for (const text of texts) console.log(total(JSON.stringify(text)));
}

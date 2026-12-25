import { own } from './own.js';

// `JSON.parse` whose result is declared to be of a type, which makes structs.

interface Customer {
  name: string;
  vip: boolean;
}

interface Order {
  id: number;
  customer: Customer;
  items: { sku: string; qty: number; price: number }[];
  note?: string;
  parent: { id: number } | null;
  extra: unknown;
}

const text = `[
  { "id": 1, "customer": { "name": "Zoë \\u00e9 \\n \\"x\\"", "vip": true }, "items": [], "parent": null, "extra": [1, { "a": "]" }] },
  { "parent": { "id": 1, "other": 2 }, "items": [ { "price": 1.5e2, "qty": -2, "sku": "a" } , {"sku":"","qty":0.1,"price":12345678901234567890}],
    "unknown": { "deep": [[], {}, "\\\\\\"}"] }, "customer": {"vip":false,"name":"🙂"}, "id": 2, "id": 3, "note": "last", "extra": null }
]`;

function total(order: Order): number {
  let sum = 0;
  for (const item of order.items) {
    sum += item.qty * item.price;
  }
  return order.customer.vip ? sum * 0.9 : sum;
}

function report(orders: Order[]): void {
  for (const order of orders) {
    const { id, customer, note = 'none' } = order;
    console.log(id, customer.name, customer.vip, note, order.parent?.id, total(order));
    console.log(order.extra, order.items.map((item) => item.sku).join('|'));
  }
}

report(JSON.parse(text) as Order[]);
const annotated: Order[] = JSON.parse(text.replaceAll('🙂', 'x'));
annotated[0].customer.vip = false;
annotated.push({ ...annotated[1], id: 9 });
report(annotated);

function returned(source: string): Customer {
  return JSON.parse(source);
}
const arrow = (source: string): number[] => JSON.parse(source);
let assigned: { list: (string | null)[]; flag?: boolean };
assigned = JSON.parse('{"list":["a",null,"b"]}');
console.log(returned('{"name":"n","vip":true}').name, arrow(' [1, 2.5,3e1 ] ').reduce((a, b) => a + b, 0));
console.log(assigned.list.length, assigned.list[1], assigned.flag === undefined, assigned.flag);
console.log(arrow('[]').length, arrow('[-0]')[0], arrow('[0.1]')[5]);

// Errors in the text are those of `JSON.parse`.
for (const source of ['', '{', '{"name":}', '{"name":"a","vip":tru}', '{"name":"a","vip":true}}', '{name:"a"}', '{"name":"a","vip":true,}', '{"name":"a\nb","vip":true}']) {
  try {
    console.log(returned(source).name);
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
}
for (const source of ['[01]', '[1.]', '[+1]', '[1 2]', '[1,]', '[.5]', '[1', '[NaN]']) {
  try {
    console.log(arrow(source).length);
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
}

// A program that looks at what it got doesn't rely on the types.
interface Config {
  port: number;
  host: string;
  tags: string[];
}
function check(source: string): string {
  const config = JSON.parse(source) as Config;
  if (typeof config.port !== 'number') return 'no port';
  if (!config.host) return 'no host';
  return `${config.host}:${config.port} ${(config.tags ?? ['default']).length}`;
}
console.log(check('{}'), check('{"port":"1"}'), check('{"port":1}'));
console.log(check('{"port":1,"host":"h"}'), check('{"port":1,"host":"h","tags":["a","b"]}'));
const missing = JSON.parse('null') as Config;
console.log(missing === null);

// All that was in the text matters here.
const copied = JSON.parse('{"b":1,"a":{"y":1,"x":2},"more":true}') as { a: { x: number; y: number }; b: number };
console.log(JSON.stringify(copied), copied.a.x);
const kept = JSON.parse('{"b":1,"more":true}') as { b: number };
console.log(JSON.stringify({ ...kept, c: 1 }), Object.keys(kept).join());

// Types that contain themselves, unions, and names that need quotes.
interface Tree {
  value: number;
  children: Tree[];
}
const tree: Tree = JSON.parse('{"value":1,"children":[{"value":2,"children":[]}]}');
const sum = (node: Tree): number => node.children.reduce((all, child) => all + sum(child), node.value);
console.log(sum(tree));
type Shape = { kind: 'circle'; r: number } | { kind: 'square'; size: number };
const shapes = JSON.parse('[{"kind":"circle","r":1},{"kind":"square","size":2}]') as Shape[];
console.log(shapes.map((shape) => (shape.kind === 'circle' ? shape.r : shape.size * 2)).join());
const quoted = JSON.parse('{"content-type":"a","b":1}') as { 'content-type': string; b: number };
console.log(quoted['content-type'], quoted.b);
const mixed = JSON.parse('{"id":"x","when":null}') as { id: string | number; when: string | null };
console.log(mixed.id, mixed.when);
console.log((JSON.parse('5') as number) + 1, JSON.parse('{"a":1}').a);
// How much of the text a message quotes.
for (const length of [19, 20, 21, 30]) {
  for (const at of [0, 10, 11, 18]) {
    try {
      JSON.parse('x'.padStart(at + 1).padEnd(length));
    } catch (error) {
      console.log((error as Error).message);
    }
  }
}
console.log(own('{}'));

// All of it runs when the module is evaluated.
export function main(): void {}

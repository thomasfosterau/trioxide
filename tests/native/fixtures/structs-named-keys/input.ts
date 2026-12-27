// Functions that get the name of a property are copied for each name. What they do stays the same,
// also where the name is used for something else, or isn't always known.

import { pluck, total, widest as width } from './table.js';

const rows: any[] = [];
for (let index = 0; index < 12; index++) {
  rows.push({ id: index, city: `c${index % 3}`, amount: (index * 7) % 5, 'full name': `n${index}` });
}

const by = (key: string, direction: number) => (a: any, b: any) =>
  a[key] < b[key] ? -direction : a[key] > b[key] ? direction : 0;

function sortBy(list: any[], key: string) {
  return [...list].sort(by(key, 1));
}

function groupBy(list: any[], key: string) {
  return list.reduce((groups, row) => {
    const name = row[key];
    (groups[name] = groups[name] || []).push(row);
    return groups;
  }, {});
}

/** Uses the name in other ways too. */
function described(row: any, key: string): string {
  const own = { key, [key]: 1 };
  const kind = typeof key;
  return `${key}=${row[key]} ${kind} ${key.length} ${key in row} ${JSON.stringify(own)}`;
}

function put(row: any, key: string, value: any) {
  row[key] = value;
  return row;
}

/** The name can be another one than what was passed. */
function reassigned(row: any, key: string) {
  if (!(key in row)) key = 'id';
  return row[key];
}

function shadowed(row: any, key: string) {
  const read = (key: string) => row[key];
  return `${read('id')} ${row[key]}`;
}

function counted(row: any, key: string) {
  return `${arguments.length} ${row[key]}`;
}

function withDefault(row: any, key = 'city') {
  return row[key];
}

function second(pair: any, index: number) {
  return `${pair[index]} ${index.toFixed(1)}`;
}

/** Calls itself with the same name, and with another one. */
function deep(node: any, key: string, depth: number): string {
  if (!node) return '';
  const other = depth > 1 ? deep(node.next, 'b', depth - 1) : '';
  return node[key] + deep(node.next, key, depth) + other;
}

/** A dictionary, which has more names than functions get copies. */
const messages: any = { a: 'A', b: 'B', c: 'C', d: 'D', e: 'E', f: 'F', g: 'G', h: 'H', i: 'I', j: 'J' };
function message(all: any, key: string) {
  return all[key] ?? `?${key}`;
}

function nested() {
  function read(row: any, key: string) {
    const inner = (it: any, name: string) => it[name];
    return inner(row, key) + inner(row, 'id');
  }
  return `${read(rows[4], 'city')} ${read(rows[5], 'amount')}`;
}

export function main(): string {
  const lines: string[] = [];
  lines.push(sortBy(rows, 'amount').map((row) => row.id).join());
  lines.push(sortBy(rows, 'full name').map((row) => row.id).join());
  const groups = groupBy(rows, 'city');
  lines.push(Object.keys(groups).map((key) => `${key}:${groups[key].length}`).join());
  lines.push(Object.keys(groupBy(rows, 'amount')).join());
  lines.push(pluck(rows, 'city').join(), pluck(rows, 'missing').length.toString());
  lines.push(`${total(rows, 'amount')} ${total(rows, 'id')} ${width(rows, 'full name')} ${width(rows, 'id')}`);
  lines.push(described(rows[3], 'city'), described(rows[3], 'none'), described(rows[3], 'full name'));
  lines.push(JSON.stringify(put({ city: 1 }, 'city', 2)), JSON.stringify(put({}, '__proto__x', 3)));
  lines.push(`${reassigned(rows[2], 'city')} ${reassigned(rows[2], 'nothing')}`);
  lines.push(shadowed(rows[2], 'city'), counted(rows[2], 'city'));
  lines.push(`${withDefault(rows[2])} ${withDefault(rows[2], 'amount')}`);
  lines.push(`${second(['x', 'y'], 1)} ${second([1, 2], 0)}`);
  lines.push(deep({ a: 1, b: 2, next: { a: 3, b: 4, next: { a: 5, b: 6 } } }, 'a', 2));
  for (const key of ['a', 'z']) lines.push(message(messages, key));
  lines.push(message(messages, 'a') + message(messages, 'b') + message(messages, 'c'));
  lines.push(message(messages, 'd') + message(messages, 'e') + message(messages, 'f'));
  lines.push(message(messages, 'g') + message(messages, 'h') + message(messages, 'i') + message(messages, 'q'));
  lines.push(nested());
  const held = pluck;
  lines.push(held(rows, 'id').join(), `${pluck.name} ${pluck.length}`);
  try {
    pluck(null as any, 'id');
  } catch (error) {
    lines.push((error as Error).constructor.name);
  }
  return lines.join('\n');
}

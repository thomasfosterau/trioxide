// Dictionaries that `Object.fromEntries` makes.

function table(text: string): Record<string, string>[] {
  const [first, ...rest] = text.trim().split('\n');
  const names = first.split(',');
  return rest.map((line) => Object.fromEntries(line.split(',').map((cell, index) => [names[index], cell.trim()])));
}

function lengths(words: string[]): Record<string, number> {
  return Object.fromEntries(words.map((word) => [word, word.length] as const));
}

function doubled(prices: Record<string, number>): Record<string, number> {
  return Object.fromEntries(Object.entries(prices).map(([name, price]) => [name, price * 2]));
}

function without(prices: Record<string, number>, most: number): Record<string, number> {
  return Object.fromEntries(Object.entries(prices).filter(([, price]) => price <= most));
}

function counted(words: string[]): Record<string, number> {
  const counts = new Map<string, number>();
  for (const word of words) counts.set(word, (counts.get(word) ?? 0) + 1);
  return Object.fromEntries(counts);
}

interface Item {
  id: string;
  price: number;
}

function byId(items: Item[]): Record<string, Item> {
  return Object.fromEntries(items.map((item) => [item.id, item]));
}

type Level = 'low' | 'high';
const levels: Level[] = ['low', 'high'];

export function main() {
  const rows = table('id,name\n1, one\n2, two,extra\n3\n');
  console.log(rows, rows.map((row) => row.name).join());
  console.log(JSON.stringify(rows), Object.keys(rows[1]).join());

  const words = ['pear', 'fig', 'pear', '10', '9'];
  const sizes = lengths(words);
  console.log(sizes, sizes.pear, sizes['fig'], sizes.none, 'fig' in sizes, Object.keys(sizes).join());
  sizes.added = 1;
  delete sizes.fig;
  console.log(JSON.stringify(sizes));
  console.log(doubled({ a: 1, b: 2.5 }), without({ a: 1, b: 2, c: 3 }, 2), counted(words));

  const items = byId([{ id: 'x', price: 1 }, { id: 'y', price: 2 }, { id: 'x', price: 3 }]);
  items.x.price++;
  console.log(items, Object.values(items).reduce((sum, item) => sum + item.price, 0));

  const limits: Record<Level, number> = Object.fromEntries(levels.map((it) => [it, it.length])) as Record<Level, number>;
  for (const level of levels) console.log(level, limits[level]);
  console.log(Object.fromEntries([['one', 1], ['two', 2]]), Object.fromEntries([]));
  const copied = { ...Object.fromEntries(new Map([['k', 'v']])), more: 'yes' };
  console.log(copied);

  // Keys that aren't Strings, and what isn't a list of pairs.
  console.log(Object.fromEntries([5, 6].map((it) => [it, it * 2])), Object.fromEntries(new Set(['a', 'b']).entries()));
  console.log(Object.fromEntries(['a', 'b'].entries()), Object.fromEntries(new URLSearchParams('q=1&r=2')));
  try {
    console.log(Object.fromEntries(undefined as unknown as [string, number][]));
  } catch (error) {
    console.log(error instanceof TypeError);
  }
  const mixed: Record<string, unknown> = Object.fromEntries(words.map((it) => [it, it.length > 3 ? it : null]));
  console.log(mixed);
}

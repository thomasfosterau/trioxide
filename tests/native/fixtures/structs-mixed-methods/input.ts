// What programs do with an instance of a class, text or `null` in objects, lists, Maps and Sets.

class Box {
  value: number;

  constructor(value: number) {
    this.value = value;
  }
}

type Held = Box | string | null;

interface Cell {
  held: Held;
  other: Held | undefined;
}

function show(it: Held): string {
  if (it === null) return 'null';
  if (typeof it === 'string') return `'${it}'`;
  return `box ${it.value}`;
}

function cells(shared: Box): void {
  const all: Cell[] = [
    { held: shared, other: undefined },
    { held: 'a', other: shared },
    { held: null, other: '' },
  ];
  shared.value = 9;
  for (const { held, other } of all) {
    console.log(show(held), other === undefined ? 'none' : show(other), held === other);
    console.log(held == null, other == null, !other, !!held);
  }
  all[0].held = all[1].other!;
  all[1].held = null;
  all[2].held = 'z';
  console.log(all.map((cell) => show(cell.held)).join(), all[0].held === shared);
}

function collections(shared: Box): void {
  const map = new Map<string, Held>([['a', shared], ['b', 'x']]);
  map.set('c', null);
  map.set('a', 'over');
  map.set('d', shared);
  for (const [key, held] of map) console.log(key, show(held));
  const missing = map.get('missing');
  console.log(missing === undefined, show(map.get('d')!), map.get('d') === shared);

  const set = new Set<Box | string>([shared, 'a', shared, 'a', new Box(1)]);
  console.log(set.size, set.has(shared), set.has('a'), set.has('b'), set.delete(shared), set.size);

  const keys = new Map<Box | number, string>([[NaN, 'NaN'], [-0, 'zero'], [shared, 'box']]);
  keys.set(0, 'positive');
  console.log(keys.size, keys.get(NaN), keys.get(-0), keys.get(shared), keys.has(1));
  for (const key of keys.keys()) console.log(typeof key === 'number' ? Object.is(key, 0) : key.value);
}

function lists(shared: Box): void {
  const list: Held[] = [shared, 'b', null, shared];
  console.log(list.indexOf(shared), list.includes(null), list.includes('b'), list.length);
  const found = list.find((it) => it !== null && typeof it !== 'string');
  if (found instanceof Box) console.log(found.value, found === shared);
  list.sort((one, other) => (show(one) < show(other) ? -1 : show(one) > show(other) ? 1 : 0));
  console.log(list.map(show).join());
  list.reverse();
  list.splice(1, 1, 'q', shared);
  console.log(list.map(show).join(), show(list.pop()!), show(list.shift()!), list.length);

  const numbers: (Box | number)[] = [1, shared, NaN, -0];
  console.log(numbers.map((it) => (typeof it === 'number' ? it : it.value)).join());
  console.log(numbers.indexOf(NaN), numbers.includes(NaN), numbers.indexOf(0));
}

function chosen(it: Box | string | undefined): string | number {
  const some = it || 'default';
  return typeof some === 'string' ? some : some.value;
}

async function later(it: Held): Promise<Held> {
  await null;
  return it;
}

export async function main(): Promise<void> {
  const shared = new Box(1);
  cells(shared);
  collections(shared);
  lists(shared);
  console.log(chosen(undefined), chosen(''), chosen('text'), chosen(shared));
  const same = await later(shared);
  console.log(show(same), same === shared, show(await later('later')), show(await later(null)));
}

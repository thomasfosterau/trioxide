// Unions of primitive values and objects in variables that closures share.

interface Box {
  size: number;
  tag: string;
}

type Item = string | Box | null;

/** A parameter that closures only read. */
function reader(value: string | Box): (by: number) => number {
  return (by) => (typeof value === 'string' ? value.length + by : value.size * by);
}

/** A variable that one closure changes and another reads. */
function cell(first: Item): { get(): Item; set(next: Item): void; clear(): void } {
  let current = first;
  return {
    get: () => current,
    set: (next) => {
      current = next;
    },
    clear: () => {
      current = null;
    },
  };
}

function show(it: Item | undefined): string {
  if (it === undefined) return 'nothing';
  if (it === null) return 'null';
  return typeof it === 'string' ? `"${it}"` : `${it.tag}:${it.size}`;
}

/** The last one of a list, and how often it changed. */
function last(all: Item[]): string {
  let found: Item | undefined;
  let changes = 0;
  all.forEach((it) => {
    if (it !== null) {
      found = it;
      changes++;
    }
  });
  return `${show(found)} ${changes}`;
}

/** One for each iteration. */
function each(all: (string | Box)[]): string {
  const later: (() => string)[] = [];
  for (const it of all) later.push(() => show(it));
  for (let i = 0, own: string | Box = 'start'; i < 3; i++) {
    later.push(() => `${i}${show(own)}`);
    own = i === 0 ? { size: i, tag: 'own' } : `after ${i}`;
  }
  return later.map((run) => run()).join();
}

/** An object that the variable and others hold, and which changes. */
function shared(): string {
  const box: Box = { size: 1, tag: 'shared' };
  let value: string | Box = box;
  const grow = (): void => {
    if (typeof value !== 'string') value.size += 1;
  };
  const replace = (): void => {
    value = 'gone';
  };
  grow();
  box.tag += '!';
  const before = show(value);
  grow();
  replace();
  grow();
  return `${before} ${show(value)} ${box.size}`;
}

/** Objects that lead back to the closures that hold them. */
interface Node {
  name: string;
  next: Node | string;
  read: (() => string) | null;
}

function ring(name: string): string {
  let head: Node | string = 'none';
  const read = (): string => (typeof head === 'string' ? head : `${head.name}>${typeof head.next === 'string' ? head.next : head.next.name}`);
  const before = read();
  const node: Node = { name, next: 'end', read: null };
  node.read = read;
  head = node;
  node.next = node;
  return `${before} ${node.read()}`;
}

/** One whose functions are there before it. */
function late(): string {
  let value: string | Box | undefined;
  const before = `${store({ size: 2, tag: 'later' })} ${read()}`;
  return `${before} ${store('text')} ${read()}`;

  function read(): string {
    return show(value);
  }
  function store(it: string | Box): string {
    const old = show(value);
    value = it;
    return old;
  }
}

/** Top-level variables, which functions share too. */
let selected: Item = null;
function select(it: Item): string {
  const before = show(selected);
  selected = it;
  return before;
}

export function main(): void {
  const readers = [reader('abc'), reader({ size: 4, tag: 'r' })];
  console.log(readers.map((read) => read(2) + read(3)).join());

  const it = cell('first');
  const seen = [show(it.get())];
  const box = { size: 5, tag: 'cell' };
  it.set(box);
  box.size = 6;
  seen.push(show(it.get()));
  it.clear();
  seen.push(show(it.get()));
  console.log(seen.join());

  console.log(last(['a', { size: 1, tag: 'b' }, null]), last([null]), last([]));
  console.log(each(['x', { size: 7, tag: 'y' }]));
  console.log(shared());
  let rings = '';
  for (let i = 0; i < 3; i++) rings = ring(`n${i}`);
  console.log(rings, late());
  console.log(select('s'), select({ size: 8, tag: 't' }), select(null));
}

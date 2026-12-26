// Objects of which nothing changes some fields, read through references that have to outlive what
// the program does meanwhile.

interface Leaf {
  readonly name: string;
  readonly size: number;
}
interface Branch {
  readonly label: string | undefined;
  readonly left: Tree;
  readonly right: Tree;
}
interface Tree {
  readonly leaf?: Leaf;
  readonly branch?: Branch;
}

function leaf(name: string, size: number): Tree {
  return { leaf: { name, size } };
}

function build(depth: number, label: string): Tree {
  if (depth === 0) return leaf(label, label.length);
  return { branch: { label: depth % 2 ? label : undefined, left: build(depth - 1, `${label}l`), right: build(depth - 1, `${label}r`) } };
}

function size(tree: Tree): number {
  const { leaf, branch } = tree;
  if (leaf) return leaf.size;
  if (!branch) return 0;
  const left = branch.left;
  const right = branch.right;
  return size(left) + size(right) + (branch.label ?? '').length;
}

/** Reassigns the variable that a reference came from. */
function leftmost(tree: Tree): string {
  let at = tree;
  const names: string[] = [];
  while (at.branch) {
    const branch = at.branch;
    const label = branch.label;
    at = branch.left;
    names.push(label ?? '-');
  }
  names.push(at.leaf?.name ?? 'none');
  return names.join(',');
}

interface Pair {
  readonly first: string;
  readonly second: Leaf;
}

function join(a: string, b: string, c: Leaf): string {
  return `${a}/${b}/${c.name}:${c.size}`;
}

/** The arguments before an assignment keep what the variable held. */
function reassigned(): string {
  let pair: Pair = { first: 'one', second: { name: 'x', size: 1 } };
  const other: Pair = { first: 'two', second: { name: 'y', size: 2 } };
  const text = join(pair.first, (pair = other).first, pair.second);
  let last = pair.second;
  pair = { first: 'three', second: { name: 'z', size: 3 } };
  const all = [last.name, pair.second.name];
  last = pair.second;
  return `${text} ${all.join()} ${last.name}`;
}

/** A field that changes beside those that don't. */
interface Counter {
  readonly name: string;
  count: number;
  readonly next: Counter | null;
}

function counters(): string {
  let head: Counter | null = null;
  for (const name of ['a', 'b', 'c']) head = { name, count: 0, next: head };
  for (let at = head; at; at = at.next) at.count += at.name.charCodeAt(0);
  let text = '';
  for (let at = head; at; at = at.next) text += `${at.name}${at.count};`;
  return text;
}

/** A list of the kind that something adds to later, so its objects can be in cycles. */
interface Person {
  readonly name: string;
  readonly friends: Person[];
}

function people(): number {
  let total = 0;
  for (let round = 0; round < 50; round++) {
    const ann: Person = { name: 'Ann', friends: [] };
    const bob: Person = { name: 'Bob', friends: [ann] };
    ann.friends.push(bob);
    total += ann.friends[0].friends[0].name.length + bob.friends.length;
  }
  return total;
}

/** Lists that only ever have what they start with. */
interface Group {
  readonly title: string;
  readonly parts: readonly Group[];
}

function group(depth: number): Group {
  const parts = Array.from({ length: depth }, (_, index) => group(index));
  return { title: `g${depth}`, parts: parts.filter((part) => part.title !== 'g1') };
}

function titles(it: Group): string {
  return `${it.title}(${it.parts.map(titles).join()})`;
}

/** Freed from the outside in, which must not overflow the stack. */
interface Link {
  readonly value: number;
  readonly next: Link | undefined;
}

function chain(length: number): number {
  let head: Link | undefined;
  for (let index = 0; index < length; index++) head = { value: index, next: head };
  let sum = 0;
  for (let at = head; at !== undefined; at = at.next) sum += at.value;
  return sum;
}

interface Settings {
  readonly host: string;
  readonly port: number;
  readonly secure: boolean;
  readonly tags: readonly string[];
  readonly parent: Leaf | null;
}

const base: Settings = { host: 'localhost', port: 80, secure: false, tags: ['x', 'y'], parent: null };

/** Closures that hold on to fields. */
function later(settings: Settings): () => string {
  const host = settings.host;
  const parent = settings.parent;
  return () => `${host} ${parent?.name ?? 'nobody'} ${settings.port}`;
}

async function waiting(settings: Settings): Promise<string> {
  const host = settings.host;
  await null;
  const { tags, parent } = settings;
  await null;
  return `${host}${tags.length}${parent === null}`;
}

export async function main(): Promise<void> {
  const tree = build(4, 't');
  console.log(size(tree), leftmost(tree), leftmost(leaf('only', 1)));
  console.log(reassigned());
  console.log(counters());
  console.log(people());
  console.log(titles(group(4)));
  console.log(chain(300_000));
  const secure: Settings = { ...base, port: 443, secure: true, parent: { name: 'root', size: 9 } };
  console.log(JSON.stringify(secure), JSON.stringify(base));
  console.log(secure, base);
  console.log(later(secure)(), later(base)());
  console.log(await waiting(secure), await waiting(base));
  const same = [secure.parent === secure.parent, secure.tags === base.tags, secure.parent === base.parent];
  console.log(same.join());
  switch (secure.host) {
    case 'elsewhere':
      console.log('no');
      break;
    case base.host:
      console.log('same host');
  }
}

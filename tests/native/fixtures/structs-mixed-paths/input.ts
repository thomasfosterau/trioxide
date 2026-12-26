// Tests of properties, and of variables that something assigns.

interface Pair {
  left: Pair | number;
  right: Pair | number;
}

function sum(it: Pair): number {
  const left = typeof it.left === 'number' ? it.left : sum(it.left);
  if (typeof it.right === 'number') return left + it.right;
  return left + sum(it.right);
}

function depth(it: Pair): number {
  let at: Pair | number = it;
  let count = 0;
  while (typeof at !== 'number') {
    at = count % 2 === 0 ? at.left : at.right;
    count++;
  }
  return count * 100 + at;
}

function pairs(depth: number): Pair {
  if (depth === 0) return { left: 1, right: 2 };
  return { left: pairs(depth - 1), right: depth % 3 === 0 ? pairs(0) : depth };
}

class Item {
  size: number;
  next: Item | string | null;

  constructor(size: number, next: Item | string | null) {
    this.size = size;
    this.next = next;
  }

  // The call between the test and the use changes the property.
  settled(): string {
    if (typeof this.next === 'string') {
      const before = this.next;
      this.settle();
      const after = this.next as Item | string | null;
      return `${before.length} ${after === null ? 'null' : typeof after === 'string' ? after : after.size}`;
    }
    if (this.next !== null) {
      const size = this.next.size;
      this.next = 'replaced';
      return `${size} ${this.next.length}`;
    }
    this.settle();
    return this.next === null ? 'nothing' : 'something';
  }

  settle(): void {
    this.next = typeof this.next === 'string' ? new Item(this.next.length * 10, null) : 'settled';
  }
}

function last(from: Item): string {
  let at: Item | string | null = from;
  let sizes = 0;
  for (;;) {
    if (at === null) return `null after ${sizes}`;
    if (typeof at === 'string') break;
    sizes += at.size;
    at = at.next;
  }
  return `${at.toUpperCase()} after ${sizes}`;
}

// Each part of the loop can run after what the others assign.
function turns(first: Item | string, count: number): string {
  let it: Item | string = first;
  let out = '';
  for (let i = 0; i < count; i++) {
    if (typeof it === 'string') {
      out += `${it};`;
      it = new Item(i, null);
      out += `${it.size},`;
    } else {
      out += `${it.size};`;
      it = `text ${i}`;
      out += `${it.length},`;
    }
    if (i === 3) it = 'three';
    if (i === 5 && typeof it !== 'string' && (it = 'five') !== '') out += it.length;
  }
  return out;
}

// What the catch and the code after it know.
function guarded(it: Item | string | null, isBad: boolean): string {
  let value = it;
  if (typeof value !== 'string') return 'no text';
  try {
    value = null;
    if (isBad) throw new Error('bad');
    value = new Item(3, null);
  } catch {
    return value === null ? 'null' : 'other';
  }
  return value === null ? 'null' : typeof value === 'string' ? value : `item ${value.size}`;
}

interface Slot {
  held: Item | string | undefined;
  deep: { held: Item | string };
}

function slots(): void {
  const slot: Slot = { held: 'one', deep: { held: new Item(4, null) } };
  const other = slot;
  if (typeof slot.held === 'string' && typeof slot.deep.held !== 'string') {
    console.log(slot.held.length, slot.deep.held.size);
    other.held = new Item(8, null);
    const held = slot.held as Item | string | undefined;
    console.log(typeof held === 'object' ? held.size : held);
  }
  switch (typeof slot.held) {
    case 'string':
      console.log('text', slot.held.length);
      break;
    case 'object':
      console.log('item', slot.held.size);
      break;
    default:
      console.log('nothing');
  }
  slot.held = undefined;
  if (slot.held === undefined) console.log('undefined');
  if (slot.deep.held instanceof Item) slot.deep.held.size++;
  console.log(slot.deep.held instanceof Item ? slot.deep.held.size : slot.deep.held);
  slot.deep.held = `deep ${slot.deep.held instanceof Item}`;
  console.log(slot.deep.held instanceof Item ? slot.deep.held.size : slot.deep.held);
}

export function main(): void {
  const tree = pairs(9);
  console.log(sum(tree), depth(tree), depth(pairs(4)));
  const items = [new Item(1, 'end'), new Item(2, null), new Item(3, new Item(4, 'nested'))];
  console.log(items.map(last).join());
  console.log(items.map((it) => it.settled()).join());
  console.log(items.map(last).join());
  console.log(turns('first', 9), turns(new Item(7, null), 4));
  console.log(guarded('a', true), guarded('b', false), guarded(null, false));
  slots();
}

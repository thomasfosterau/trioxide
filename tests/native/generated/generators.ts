// Generators that only loops go through call the body of the loop.
class Item { constructor(readonly id: number, readonly next: Item | null) {} }
class Items {
  first: Item | null = null;
  *[Symbol.iterator](): Generator<Item> { let at = this.first; while (at) { yield at; at = at.next; } }
}
class Tree {
  constructor(readonly name: string, readonly left?: Tree, readonly right?: Tree) {}
  *names(): Generator<string> { if (this.left) yield* this.left.names(); yield this.name; if (this.right) yield* this.right.names(); }
}
function* range(from: number, to: number): Generator<number> { try { for (let i = from; i < to; i++) yield i; } finally { console.log("done"); } }
export function sum(items: Items) { let sum = 0; for (const it of items) sum += it.id; return sum; }
export function find(tree: Tree, name: string) { let at = 0; for (const it of tree.names()) { if (it === name) return at; at += 1; } return -1; }
export async function waits() { let sum = 0; for (const it of range(0, 3)) { await null; sum += it; } return sum; }
const items = new Items(); items.first = new Item(1, new Item(2, null));
console.log(sum(items), find(new Tree("b", new Tree("a"), new Tree("c")), "c"), await waits());

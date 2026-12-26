import { log } from "./log.js";
import { early, Visitor } from "./visitor.js";

// `visitor.ts` runs first, and calls this one's functions before this module runs.
log.push(`tree, after ${early}`);
let made = 0;
export var name: string | undefined = "tree";

export function nameNow(): string {
  return `name is ${name}`;
}

export function half(n: number): number {
  return Math.floor(n / 2);
}

export class Branch {
  left: Branch | null = null;
  right: Branch | null = null;
  id = ++made;
  constructor(public value: number) {}

  accept(visitor: Visitor, depth: number): void {
    visitor.enter(this, depth);
    this.left?.accept(visitor, depth + 1);
    this.right?.accept(visitor, depth + 1);
  }

  describe(): string {
    return `${this.id}: ${this.value}`;
  }
}

export class Tree {
  constructor(readonly root: Branch) {}
  accept(visitor: Visitor): void {
    this.root.accept(visitor, 1);
  }
  size(): number {
    const visitor = new Visitor();
    this.accept(visitor);
    return visitor.count;
  }
}

export function treeOf(depth: number): Tree {
  const make = (levels: number, value: number): Branch | null => {
    if (levels === 0) return null;
    const branch = new Branch(value);
    branch.left = make(levels - 1, half(value));
    branch.right = make(levels - 1, value + 1);
    return branch;
  };
  return new Tree(make(depth, 10)!);
}

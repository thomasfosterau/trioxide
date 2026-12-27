// Classes that are Rust structs, because every use of their instances is known.

class Leaf {
  weight = 1;
  constructor(readonly name: string) {}
}

class Tree {
  left: Tree | null = null;
  right: Tree | null = null;
  leaf: Leaf | undefined;
  constructor(readonly key: number) {}
  insert(key: number): Tree {
    if (key < this.key) return this.left ? this.left.insert(key) : (this.left = new Tree(key));
    this.right ??= new Tree(key);
    return key === this.key ? this : this.right.insert(key);
  }
  label(): string {
    return this.leaf?.name ?? 'none';
  }
}

function find(tree: Tree | null, key: number): Tree | null {
  let node = tree;
  while (node && node.key !== key) node = key < node.key ? node.left : node.right;
  return node;
}

// Not a struct: it is in an array that is a value.
class Listed {
  constructor(readonly x: number) {}
}

// In a top-level variable that a function uses, and in a closure that a field of it can hold.
class Counter {
  count = 0;
  changed: ((count: number) => void) | null = null;
  later(): () => number {
    return () => ++this.count;
  }
}
const counter = new Counter();
function increment(): number {
  const own = new Counter();
  own.changed = () => own.count++;
  own.changed(0);
  return ++counter.count;
}
console.log(increment(), counter.later());

const root = new Tree(5);
root.insert(3).leaf = new Leaf('three');
const three = find(root, 3);
console.log(three === root.left, three?.label(), find(root, 4) === null, [new Listed(1)]);

// Arrays of instances that are only read, extended and gone through.
class Branch {
  branches: Branch[] = [];
  constructor(readonly name: string) {}
  grow(name: string): void {
    this.branches.push(new Branch(name));
  }
}
function names(branch: Branch): string {
  let all = branch.name;
  for (const next of branch.branches) all += names(next);
  return all;
}
const trunk = new Branch('trunk');
trunk.grow('left');
trunk.branches[1] = new Branch('right');
console.log(names(trunk), trunk.branches.length, trunk.branches[0].name);

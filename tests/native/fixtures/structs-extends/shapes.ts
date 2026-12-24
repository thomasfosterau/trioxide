export abstract class Shape {
  static made?: never;
  constructor(public name: string) {}
}

/** Classes that another module extends and uses. */
export abstract class Node {
  next: Node | null = null;
  constructor(readonly id: number) {}
  abstract weight(): number;
  describe(): string {
    return `${this.id}:${this.weight()}`;
  }
}

export class Leaf extends Node {
  weight(): number {
    return 1;
  }
}

export class Pair extends Node {
  constructor(
    id: number,
    public left: Node,
    public right: Node,
  ) {
    super(id);
  }
  weight(): number {
    return this.left.weight() + this.right.weight();
  }
  describe(): string {
    return `(${super.describe()} ${this.left.describe()} ${this.right.describe()})`;
  }
}

export function heaviest(nodes: Node[]): Node | null {
  let found: Node | null = null;
  for (const node of nodes) {
    if (found === null || node.weight() > found.weight()) found = node;
  }
  return found;
}

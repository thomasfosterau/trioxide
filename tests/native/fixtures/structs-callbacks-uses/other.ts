export class Item {
  children: Item[] = [];

  constructor(public id: number, public name: string) {}

  count(): number {
    return this.children.reduce((sum, child) => sum + child.count(), 1);
  }

  depth(): number {
    return 1 + this.children.map((child) => child.depth()).reduce((a, b) => (a > b ? a : b), 0);
  }

  find(id: number): Item | undefined {
    if (this.id === id) return this;
    let found: Item | undefined;
    this.children.some((child) => {
      found = child.find(id);
      return found;
    });
    return found;
  }
}

export function heavy(value: number): boolean {
  return value > 2;
}

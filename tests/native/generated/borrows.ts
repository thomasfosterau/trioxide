// Elements and fields that nothing changes while the program uses them.

class Item {
  constructor(
    public name: string,
    public weight: number,
  ) {}
}

class Bag {
  items: Item[] = [];
  heaviest: Item | null = null;

  add(item: Item): void {
    this.items.push(item);
    if (!this.heaviest || heavier(item, this.heaviest)) this.heaviest = item;
  }

  /** Uses each item in the list. */
  total(): number {
    return this.items.reduce((sum, item) => sum + item.weight, 0);
  }

  /** The argument stays the same during the call. */
  isSorted(): boolean {
    for (let index = 1; index < this.items.length; index++) {
      if (heavier(this.items[index - 1]!, this.items[index]!)) return false;
    }
    return true;
  }

  /** The constant needs a reference of its own, as the field changes. */
  forget(): Item | null {
    const heaviest = this.heaviest;
    this.heaviest = null;
    return heaviest;
  }

  /** So do the elements, as `add` changes the list. */
  double(): void {
    this.items.forEach((item) => {
      if (this.items.length < 100) this.add(item);
    });
  }
}

function heavier(a: Item, b: Item): boolean {
  return a.weight > b.weight;
}

export function weigh(count: number): string {
  const bag = new Bag();
  for (let index = 0; index < count; index++) bag.add(new Item(`item ${index}`, (index * 7) % 5));
  bag.double();
  const last = bag.items[count - 1];
  return `${bag.total()} ${bag.isSorted()} ${last?.name} ${bag.forget()?.name}`;
}

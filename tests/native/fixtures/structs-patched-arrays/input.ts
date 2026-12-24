// A program that changes what arrays inherit keeps its arrays of instances.

class Item {
  value: number;
  constructor(value: number) { this.value = value; }
}

const prototype = Array.prototype as unknown as Record<string | symbol, unknown>;

export function main(): void {
  const items: Item[] = [];
  items.push(new Item(1));
  prototype[5] = new Item(50);
  console.log(items[5].value);
  const push = Array.prototype.push;
  prototype.push = function (this: Item[], item: Item) {
    this[this.length] = new Item(item.value * 2);
    return -1;
  };
  console.log(items.push(new Item(7)));
  const iterator = Array.prototype[Symbol.iterator];
  prototype[Symbol.iterator] = function* (this: Item[]) { yield this[1]; };
  let shown = "";
  for (const item of items) shown += item.value;
  prototype.push = push;
  prototype[Symbol.iterator] = iterator;
  delete prototype[5];
  console.log(shown, items.length);
}

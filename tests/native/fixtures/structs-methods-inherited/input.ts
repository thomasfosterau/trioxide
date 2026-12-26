// Methods of object literals that use `this`, called on objects that aren't copies of those.

interface Shape {
  size: number;
  grow(by: number): number;
}

function shape(size: number): Shape {
  return {
    size,
    grow(by) {
      this.size += by;
      return this.size;
    },
  };
}

interface Bag {
  items: number;
  put(): number;
}

function bag(): Bag {
  return {
    items: 0,
    put() {
      return ++this.items;
    },
  };
}

function untyped(value: any): any {
  return Object(value);
}

export function main(): void {
  const first = shape(1);
  first.grow(1);
  const child = Object.create(untyped(first));
  console.log(child.grow(2), first.size, Object.keys(child), child.grow(1), first.size);
  const proxy = new Proxy(untyped(first), {});
  console.log(proxy.grow(1), first.size);

  // `Object.assign` can give any object the method.
  const other = Object.assign({ extra: true }, untyped(first));
  console.log(other.grow(1), Object.keys(other), first.size);

  // The method alone, on objects that have little else.
  const mine = bag();
  mine.put();
  const { put } = untyped(mine);
  console.log({ items: 5, put }.put(), put.call({ items: 7 }), mine.items);
}

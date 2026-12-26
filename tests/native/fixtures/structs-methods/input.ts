// Object literals whose methods don't use `this` are structs that hold functions.

interface Counter {
  add(by: number): number;
  get(): number;
}

function counter(start: number): Counter {
  let count = start;
  return {
    add(by) {
      count += by;
      return count;
    },
    get() {
      return count;
    },
  };
}

interface Cell<T> {
  version: number;
  value: T;
  read(): T;
  write(next: T): boolean;
}

function cell<T>(value: T): Cell<T> {
  const it: Cell<T> = {
    version: 0,
    value,
    read() {
      return it.value;
    },
    write(next) {
      if (Object.is(next, it.value)) return false;
      it.value = next;
      it.version++;
      return true;
    },
  };
  return it;
}

interface Shape {
  name: string;
  area(): number;
  scale(by: number): Shape;
}

function square(size: number): Shape {
  return {
    name: "square",
    area() {
      return size * size;
    },
    scale(by) {
      return square(size * by);
    },
  };
}

function circle(radius: number): Shape {
  return {
    name: "circle",
    area() {
      return 3 * radius * radius;
    },
    scale(by) {
      return circle(radius * by);
    },
  };
}

export function main(): string {
  const one = counter(1);
  const two = counter(10);
  one.add(4);
  two.add(one.get());
  const text = cell("a");
  const number = cell(Number.NaN);
  const written = [text.write("b"), text.write("b"), number.write(Number.NaN), number.write(0)];
  let total = 0;
  for (let i = 0; i < 1000; i++) {
    number.write(i % 7);
    total += number.read() + one.add(1);
  }
  let area = 0;
  for (const shape of [square(2), circle(1), square(3)]) {
    area += shape.scale(2).area() + shape.name.length;
  }
  return [
    one.get(),
    two.get(),
    total,
    written.join(),
    text.read(),
    text.version,
    number.version,
    area,
  ].join(" ");
}

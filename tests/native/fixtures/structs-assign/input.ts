// `Object.assign` of options and other objects to the fields of instances and objects.

type Options = { width?: number; name?: string; on?: boolean; inner?: Inner };

class Inner {
  constructor(public size: number) {}
}

class Box {
  width = 1;
  name = "box";
  on = false;
  inner: Inner | undefined = undefined;
  constructor(options?: Options) {
    Object.assign(this, options);
  }
  describe(): string {
    return `${this.name} ${this.width} ${this.on} ${this.inner?.size}`;
  }
}

// What isn't given stays.
type Loose = { left?: number; right?: number };

class Pair {
  left: number | undefined = 1;
  right: number | undefined = 2;
  update(options: Loose): this {
    Object.assign(this, options);
    return this;
  }
}

class Always {
  a = 0;
  b = "";
  set(from: { a: number; b: string }): void {
    Object.assign(this, from);
  }
}

class Base {
  id = 0;
  constructor(values: { id: number }) {
    Object.assign(this, values);
  }
}

class Derived extends Base {
  label = "none";
}

function merge(target: { x: number; y: number }, source: { x: number; y: number }): number {
  Object.assign(target, source);
  return target.x * 100 + target.y;
}

function swap(): string {
  // Names that the compiled code could use too.
  const source = { a: 7, b: "seven" };
  const target = new Always();
  Object.assign(target, source);
  Object.assign(target, target);
  return target.b + target.a;
}

let order = "";
function first(it: Always): Always {
  order += "first ";
  return it;
}
function second(): { a: number; b: string } {
  order += "second";
  return { a: 1.5, b: "x" };
}

export function main(): void {
  console.log(new Box().describe());
  console.log(new Box({ width: 5 }).describe());
  console.log(new Box({ name: "big", on: true, inner: new Inner(3) }).describe());

  const pair = new Pair();
  pair.update({ left: 3 });
  console.log(pair.left, pair.right);
  pair.update({});
  pair.update({ left: 4, right: 5 });
  console.log(pair.left, pair.right);

  const always = new Always();
  always.set({ a: 4, b: "four" });
  console.log(always.a + 1, always.b.length);
  Object.assign(first(always), second());
  console.log(always.a, always.b, order);
  console.log(swap());

  const one = new Derived({ id: 4 });
  console.log(one.id, one.label);

  const point = { x: 1, y: 2 };
  console.log(merge(point, { x: 3, y: 4 }), point.x, point.y);
}

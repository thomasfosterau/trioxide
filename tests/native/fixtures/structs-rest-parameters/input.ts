// Rest parameters that get instances. Each call makes a typed list of them.

class Tree {
  children: Tree[] = [];
  constructor(
    public size: number,
    ...children: Tree[]
  ) {
    this.children = children;
  }
  add(...children: Tree[]) {
    this.children.push(...children);
    return this;
  }
  total(): number {
    let total = this.size;
    for (const child of this.children) total += child.total();
    return total;
  }
  largest(first: Tree, ...others: Tree[]): Tree {
    let found = first;
    for (const other of others) if (other.size > found.size) found = other;
    others.push(found);
    return others[others.length - 1];
  }
  *each(...from: Tree[]): Generator<Tree> {
    for (const tree of from) yield tree;
  }
  async later(...from: Tree[]) {
    await null;
    return from.map((it) => it.size).join();
  }
  sized(...from: Tree[]) {
    return () => from.reduce((sum, it) => sum + it.size, this.size);
  }
}

class Vector {
  constructor(
    public x: number,
    public y: number,
  ) {}
  static sum(...all: Vector[]) {
    const sum = new Vector(0, 0);
    for (let i = 0; i < all.length; i++) {
      sum.x += all[i].x;
      sum.y += all[i].y;
    }
    return sum;
  }
}

class Shape {
  constructor(public name: string) {}
  with(...shapes: Shape[]) {
    return this.name + shapes.length;
  }
}

class Group extends Shape {
  held: Shape[];
  constructor(name: string, ...held: Shape[]) {
    super(name);
    this.held = held;
  }
  with(first?: Shape, ...shapes: Shape[]) {
    return [this.name, first?.name, ...shapes.map((it) => it.name)].join("+");
  }
}

class Pair extends Group {
  constructor(one: Shape, other: Shape) {
    super("pair", one, other);
  }
}

class Log {
  lines: string[] = [];
  write(...parts: string[]) {
    this.lines.push(parts.join(" "));
    return parts.length;
  }
}

// Code that doesn't know this class calls its method.
class Shown {
  items: Vector[] = [];
  add(...items: Vector[]) {
    for (const item of items) this.items.push(item);
    return this.items.length;
  }
}

// What goes to its method isn't known everywhere.
class Loose {
  constructor(public x: number) {}
  count(...items: Loose[]) {
    let sum = 0;
    for (const item of items) sum += item.x;
    return sum;
  }
}

function trees() {
  const root = new Tree(1, new Tree(2), new Tree(3)).add();
  root.add(new Tree(4).add(new Tree(5)), new Tree(6));
  console.log(root.total(), root.children.length);
  const more = [new Tree(7), new Tree(8)];
  root.add(...more, new Tree(9));
  root.add(...more, more.pop()!, ...more);
  console.log(root.total(), more.length, root.children.length);
  console.log(root.largest(more[0]).size, root.largest(more[0], ...root.children).size);
  for (const tree of root.each(...more, root)) console.log(tree.size);
  console.log(root.sized(...more, new Tree(0.5))(), root.sized()());
  return root.later(...root.children);
}

function vectors() {
  const list: Vector[] = [];
  for (let i = 0; i < 4; i++) list.push(new Vector(i, i * 2));
  const sum = Vector.sum(...list, Vector.sum(), new Vector(0.5, 1));
  console.log(sum.x, sum.y, Vector.sum(sum, sum).x);
}

function loose() {
  const list = [new Loose(1), new Loose(2)];
  console.log(list[0].count(...list), list[0].count(...new Set(list)));
  const none: Loose[] | undefined = undefined;
  try {
    list[0].count(...(none as unknown as Loose[]));
  } catch (error) {
    console.log((error as Error).constructor.name);
  }
}

function shapes() {
  const all = [new Shape("a"), new Group("b", new Shape("c")), new Pair(new Shape("d"), new Shape("e"))];
  for (const shape of all) console.log(shape.with(all[0], ...all), shape.with(), shape.with(all[1]));
  console.log((all[2] as Pair).held.map((it) => it.name).join());
}

function others() {
  const log = new Log();
  console.log(log.write("a", "b"), log.write(), log.write(...log.lines));
  console.log(log.lines);
  const shown = new Shown();
  console.log(shown.add(new Vector(1, 2)));
  const unknown: any = shown;
  console.log(unknown.add(new Vector(3, 4), new Vector(5, 6)), unknown);
}

export async function main() {
  console.log(await trees());
  vectors();
  loose();
  shapes();
  others();
}

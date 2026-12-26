// Instances, objects and arrays that generators yield. Each is a struct where every call of its
// generator shows what goes through it.

class Tree {
  children: Tree[] = [];
  constructor(
    public name: string,
    public size: number,
  ) {}
  add(child: Tree) {
    this.children.push(child);
    return this;
  }
  *walk(): Generator<Tree> {
    yield this;
    for (const child of this.children) yield* child.walk();
  }
  *small(limit: number): Generator<Tree> {
    try {
      for (const tree of this.walk()) if (tree.size < limit) yield tree;
    } finally {
      console.log("end of small");
    }
  }
  *[Symbol.iterator](): Generator<Tree> {
    yield* this.walk();
  }
}

class Vector {
  constructor(
    public x: number,
    public y: number,
  ) {}
}

type Row = { id: number; text: string };

function* maybe(tree: Tree, count: number): Generator<Tree | undefined> {
  for (let i = 0; i < count; i++) yield i % 2 ? tree : undefined;
}

function* rows(count: number): Generator<Row> {
  for (let i = 0; i < count; i++) yield { id: i, text: "t" + i };
}

function* enumerated(vectors: Vector[]): Generator<[number, Vector]> {
  let i = 0;
  for (const vector of vectors) yield [i++, vector];
}

function* named(): Generator<{ from: Vector; to: Vector }> {
  yield { from: new Vector(1, 2), to: new Vector(5, 6) };
}

function* lists(): Generator<number[]> {
  yield [1, 2];
  yield [3];
}

function* nothing(): Generator<Vector> {}

function* halves(count: number): Generator<number> {
  for (let i = 0; i < count; i++) yield i / 2;
}

function* failing(): Generator<Vector> {
  try {
    yield new Vector(7, 8);
    throw new Error("in the generator");
  } finally {
    console.log("cleaned up");
  }
}

// What goes through these isn't known, so they yield JavaScript objects.
function* shown(): Generator<{ id: number }> {
  yield { id: 7 };
}

function loops() {
  const root = new Tree("root", 10)
    .add(new Tree("a", 3).add(new Tree("aa", 1)))
    .add(new Tree("b", 20));
  for (const tree of root.walk()) console.log(tree.name, tree.size);
  for (const tree of root.small(5)) {
    console.log(tree.name);
    break;
  }
  for (const tree of root) tree.size++;
  let total = 0;
  for (const tree of root) total += tree.size;
  console.log(total);
  for (const tree of maybe(root, 3)) console.log(tree?.name);

  const all = Array.from(root);
  console.log(all.length, all[1].name, all.map((it) => it.size).join());
  const some = [root, ...root.walk()];
  some.push(...root.small(5));
  console.log(some.length, some[4].name);
}

function patterns() {
  for (const row of rows(3)) {
    row.id += 1;
    console.log(row.id, row.text);
  }
  for (const { id, text } of rows(2)) console.log(id, text);
  const vectors = [new Vector(1, 2), new Vector(3, 4)];
  for (const [i, vector] of enumerated(vectors)) {
    vector.x += 10;
    console.log(i * 2, vector.x + vector.y);
  }
  for (const [, vector] of enumerated(vectors)) {
    if (vector.x === 13) break;
    console.log(vector.y);
  }
  const later: (() => number)[] = [];
  for (const [i, vector] of enumerated(vectors)) later.push(() => i + vector.x);
  console.log(later.map((it) => it()).join());
  const { from, to } = [...named()][0];
  console.log(from.x, to.y);
  for (const {
    from: { x },
    to,
  } of named())
    console.log(x, to.y);
}

function others() {
  for (const list of lists()) {
    list.push(9);
    console.log(list.length, list.join());
  }
  console.log([...nothing()].length);
  const numbers = [...halves(4)];
  let sum = 0;
  for (let i = 0; i < numbers.length; i++) sum += numbers[i];
  console.log(sum);
  try {
    const list = [...failing()];
    console.log(list.length);
  } catch (error) {
    console.log((error as Error).message);
  }
  let last: { id: number } | undefined;
  for (last of shown()) console.log(last.id);
  console.log([...shown()], shown().next().value, last);
}

export function main() {
  loops();
  patterns();
  others();
}

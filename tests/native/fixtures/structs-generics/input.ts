// Classes and functions that are used with several types.
import { Line, Pair, type Result, fail, groupBy, last, ok, template } from "./index.js";
import { Queue } from "./queue.js";

class Job {
  constructor(
    readonly id: number,
    readonly kind: string,
  ) {}
}

class Point {
  constructor(
    public x: number,
    public y: number,
  ) {}
}

/** Extends one of the copies. */
class JobQueue extends Queue<Job> {
  next(): string {
    return this.shift()?.kind ?? "none";
  }
}

abstract class Store<T> {
  protected items = new Map<string, T>();
  abstract key(item: T): string;
  add(item: T): void {
    this.items.set(this.key(item), item);
  }
  get(key: string): T | undefined {
    return this.items.get(key);
  }
}

class Jobs extends Store<Job> {
  key(item: Job): string {
    return `job ${item.id}`;
  }
}

class Points extends Store<Point> {
  key(item: Point): string {
    return `${item.x},${item.y}`;
  }
}

/** Instances with different types meet in a list. */
class Cell<T> {
  constructor(public value: T) {}
  show(): string {
    return `<${this.value}>`;
  }
}

/** Compares its private fields with those of others. */
class Box<T> {
  #value: T;
  constructor(value: T) {
    this.#value = value;
  }
  has(other: Box<unknown>): boolean {
    return #value in other && other.#value === this.#value;
  }
}

/** Is a value too. */
class Token<T> {
  constructor(readonly of: T) {}
}

/** Two that need each other. */
class Tree<T> {
  readonly root: Branch<T>;
  constructor(value: T) {
    this.root = new Branch(value, this);
  }
}
class Branch<T> {
  readonly below: Tree<T>[] = [];
  constructor(
    readonly value: T,
    readonly tree: Tree<T>,
  ) {}
  grow(value: T): Tree<T> {
    const tree = new Tree(value);
    this.below.push(tree);
    return tree;
  }
}

function parse(text: string): Result<Job> {
  const id = Number(text);
  return Number.isNaN(id) ? fail(`no job: ${text}`) : ok(new Job(id, "parsed"));
}

function measure(text: string): Result<number> {
  return text ? ok(text.length) : fail("empty");
}

export function main(): string {
  const lines: string[] = [];
  const log = (...values: unknown[]) => lines.push(values.join(" "));

  const jobs = new Queue<Job>().push(new Job(1, "read")).push(new Job(2, "write"));
  const points = Queue.of(new Point(1, 2), new Point(3, 4), new Point(5, 6));
  const names = new Line<string>().push("a").push("bc");
  const numbers = Queue.of(1.5, 2);
  let sum = 0;
  for (const point of points.where((it) => it.x > 1)) sum += point.x * point.y;
  for (const value of numbers) sum += value;
  log(jobs.shift()?.kind, jobs.shift()?.id, jobs.shift()?.id, sum);
  log(names.shift(), names.size, [...names].join(), Queue.made);

  const own = new JobQueue();
  own.push(new Job(3, "own"));
  log(own.next(), own.next(), own.size, own instanceof JobQueue, own.constructor.name);

  const pair = new Pair(new Job(4, "first"), "text").swap();
  const swapped = new Pair(1, new Point(7, 8)).swap();
  log(pair.first.length, pair.second.kind, swapped.first.y, swapped.second);

  const stored = new Jobs();
  stored.add(new Job(5, "stored"));
  const places = new Points();
  places.add(new Point(9, 10));
  log(stored.get("job 5")?.kind, places.get("9,10")?.y, places.get("job 5"));

  const cells = [new Cell(1), new Cell("two"), new Cell(null)];
  log(cells.map((it) => it.show()).join());
  log(new Cell(new Job(6, "held")).value.kind, new Cell(new Point(1, 1)).value.x);

  const box = new Box("same");
  log(box.has(new Box("same")), box.has(new Box(1)));

  const tokens: unknown[] = [new Token("text"), new Token(new Point(0, 1)), new Job(7, "")];
  log(tokens.filter((it) => it instanceof Token).length);

  const tree = new Tree(new Point(1, 1));
  tree.root.grow(new Point(2, 2)).root.grow(new Point(3, 3));
  const words = new Tree("root");
  words.root.grow("leaf");
  log(tree.root.below[0].root.below[0].root.value.x, words.root.below[0].root.value);
  log(tree.root.tree === tree, words.root.below[0].root.tree === words);

  for (const text of ["8", "x"]) {
    const job = parse(text);
    log(job.ok ? job.value.id : job.error);
  }
  for (const text of ["word", ""]) {
    const length = measure(text);
    log(length.ok ? length.value + 1 : length.error);
  }

  const kinds = groupBy([new Job(1, "a"), new Job(2, "b"), new Job(3, "a")], (it) => it.kind);
  for (const [kind, group] of kinds) log(kind, group.map((it) => it.id).join("+"));
  const lengths = groupBy(["one", "three", "two"], (it) => String(it.length));
  for (const [length, group] of lengths) log(length, group.join("+"));
  log(last([new Point(1, 2), new Point(3, 4)])?.y, last(["x", "y"]), last<number>([]));
  log(template(1).same, template("a").same, template(new Point(1, 2)).value.y);
  return lines.join("\n");
}

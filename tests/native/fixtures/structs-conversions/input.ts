// Instances that are used as text or numbers, which calls their `toString()` or `valueOf()`.

class Point {
  constructor(
    public x: number,
    public y: number,
  ) {}
  toString(): string {
    return `(${this.x}, ${this.y})`;
  }
}

class Money {
  static made = 0;
  constructor(public cents: number) {}
  valueOf(): number {
    return this.cents;
  }
  toString(): string {
    return "$" + this.cents / 100;
  }
}

abstract class Node_ {
  abstract toString(): string;
}
class Leaf extends Node_ {
  constructor(private value: number) {
    super();
  }
  toString() {
    return String(this.value);
  }
}
class Add extends Node_ {
  constructor(
    private left: Node_,
    private right: Node_,
  ) {
    super();
  }
  toString() {
    return `(${this.left} + ${this.right})`;
  }
}

class Version {
  constructor(private parts: number) {}
  valueOf() {
    return this.parts;
  }
}

class Failing {
  constructor(private why: string) {}
  toString(): string {
    throw new Error(this.why);
  }
}

class Counter {
  count = 0;
  toString() {
    return `#${this.count}`;
  }
  next() {
    this.count++;
    return this;
  }
}

function moved(point: Point): string {
  point.x += 10;
  return " moved";
}

function shown(point: Point | undefined): string {
  return `${point} and ` + point;
}

export function main(): void {
  const point = new Point(1, 2);
  console.log(`${point}`, "at " + point, point + "!", String(point), point.toString());
  // The object is converted after both sides are evaluated.
  console.log(point + moved(point), `${point}${moved(point)}`);
  console.log(shown(point), shown(undefined));

  const one = new Money(150);
  const two = new Money(275);
  console.log(`${one}`, one + "", (one as any as number) + 1, String(two));
  console.log(+one, -two, Number(one));
  console.log(one < two, one >= two, (two as any) - (one as any), (one as any) * 2);
  console.log(new Version(3) > new Version(2), `${new Version(3) > new Version(4)}`);

  const tree = new Add(new Leaf(1), new Add(new Leaf(2), new Leaf(3)));
  console.log(`${tree}`);
  const nodes: Node_[] = [tree, new Leaf(7)];
  for (const node of nodes) console.log("node " + node);

  const counter = new Counter();
  console.log(counter + `${counter.next()}` + counter + counter.next().count);
  let text = "";
  for (let i = 0; i < 3; i++) text += `${counter.next()},`;
  console.log(text);
  try {
    console.log(`${new Failing("no text")}`);
  } catch (error) {
    console.log((error as Error).message);
  }
}

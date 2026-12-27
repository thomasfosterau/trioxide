// Private names used on values that the compiler knows nothing of.

class Node {
  #title = false;
  #parts: any[] = [];
  text: string;
  static made = 0;

  constructor(text: string) {
    this.text = text;
    Node.made++;
  }

  push(part: any): this {
    this.#parts.push(part);
    return this;
  }

  child(text: string, isTitle: boolean): Node {
    const child = new Node(text);
    child.#title = isTitle;
    this.push(child);
    return child;
  }

  #describe(depth: number): string {
    return `${'-'.repeat(depth)}${this.text}${this.#title ? '!' : ''}`;
  }

  get #size(): number {
    return this.#parts.length;
  }

  collect(depth = 0): string[] {
    const all = [this.#describe(depth)];
    for (const part of this.#parts) {
      if (typeof part === 'string') all.push(part);
      else if (part.#title) all.push(`title ${part.#describe(0)} ${part.#size}`);
      else all.push(...part.collect(depth + 1));
    }
    return all;
  }

  mark(at: number): number {
    this.#parts[at].#title = !this.#parts[at].#title;
    this.#parts[at].text += '?';
    return this.#parts[at].#parts.length;
  }

  static titleOf(it: any): boolean {
    return it.#title;
  }

  static setTitle(it: any): void {
    it.#title = true;
  }

  static describe(it: any): string {
    return it.#describe(1);
  }

  static maybe(it: any): unknown {
    return it?.#title;
  }
}

// Classes that share what their instances have in common.
class Shape {
  name: string;
  constructor(name: string) {
    this.name = name;
  }
  area(): number {
    return 0;
  }
}

class Square extends Shape {
  #side: number;
  constructor(side: number) {
    super('square');
    this.#side = side;
  }
  area(): number {
    return this.#side ** 2;
  }
  isLike(other: any): boolean {
    return other.#side === this.#side;
  }
}

class Big extends Square {
  area(): number {
    return super.area() * 10;
  }
}

class Circle extends Shape {
  area(): number {
    return 3;
  }
}

function failure(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

// Assigns to objects of its own whose names are those of methods and fields of the classes.
function settings(name: string): Record<string, unknown> {
  const made: any = { name };
  made.push = name.length;
  made.text = 1;
  made.child = new Circle(name);
  made.mark = { at: name.length };
  const other: any = [];
  other.area = 'none';
  return { ...made, area: other.area, near: made.child.area() + made.mark.at };
}

export function main() {
  const root = new Node('root');
  root.child('one', false).push('text').child('deep', true).push('x');
  const two = root.child('two', true);
  two.push(1).push(2);
  console.log(root.collect().join());
  console.log(root.mark(0), root.collect().join());

  const values: any[] = [root, two, {}, 1, null, undefined, 'text', [], new Circle('c')];
  for (const value of values) {
    console.log(failure(() => Node.titleOf(value)));
    console.log(failure(() => Node.setTitle(value)));
    console.log(failure(() => Node.describe(value)));
    console.log(failure(() => Node.maybe(value)));
  }

  const shapes: any[] = [new Square(2), new Big(2), new Circle('circle'), new Shape("none"), { name: "other", area: () => 7 }, "text"];
  const square = new Square(2);
  for (const shape of shapes) {
    console.log(shape.name, shape.area?.(), failure(() => square.isLike(shape)));
  }
  console.log(JSON.stringify(settings('it')), Node.made);
}

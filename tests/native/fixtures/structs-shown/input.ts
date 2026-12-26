class Point {
  constructor(
    public x: number,
    public y: number,
  ) {}
  get length(): number {
    return Math.hypot(this.x, this.y);
  }
  toString(): string {
    return `<${this.x}, ${this.y}>`;
  }
}

class Tag {
  #secret = 7;
  label = 'tag';
  note?: string;
  parts: string[] = ['a', 'b'];
  reveal(): number {
    return this.#secret;
  }
}

abstract class Shape {
  color = 'red';
  abstract area(): number;
}

class Square extends Shape {
  constructor(public side: number) {
    super();
  }
  area(): number {
    return this.side ** 2;
  }
}

class Circle extends Shape {
  center = new Point(0, 0);
  constructor(public radius: number) {
    super();
    this.color = 'blue';
  }
  area(): number {
    return Math.round(Math.PI * this.radius ** 2);
  }
}

/** It says itself what JSON writes. */
class Money {
  constructor(private cents: number) {}
  toJSON(): string {
    return `$${this.cents / 100}`;
  }
}

class Tree {
  children: Tree[] = [];
  constructor(public name: string) {}
}

/** Its second field isn't always there. */
class Late {
  first = 1;
  second!: number;
  fill(): void {
    this.second = 2;
  }
}

/** A format calls its method. */
class Label {
  constructor(private text: string) {}
  toString(): string {
    return `[${this.text}]`;
  }
}

class Settings {
  verbose = false;
  name = 'default';
  depth = 3;
}

export function main(): void {
  const point = new Point(3, 4);
  console.log(point, point.length);
  console.log(JSON.stringify(point), JSON.stringify([point, null]), JSON.stringify(point, null, 2));
  console.log(`${point}`);

  const tag = new Tag();
  console.log(tag, tag.reveal());
  console.log(JSON.stringify(tag), JSON.stringify({ tag, count: 1 }));

  const shapes: Shape[] = [new Square(2), new Circle(1)];
  console.log(shapes, shapes.map((shape) => shape.area()).join());
  for (const shape of shapes) console.log(JSON.stringify(shape), shape);
  console.log('a shape:', shapes[0]);

  console.log(JSON.stringify(new Money(250)));

  const tree = new Tree('root');
  tree.children.push(new Tree('leaf'), new Tree('leaf 2'));
  tree.children[0]!.children.push(new Tree('deep'));
  tree.children[0]!.children[0]!.children.push(new Tree('deeper'));
  console.log(tree);

  const late = new Late();
  console.log(JSON.stringify(late), late.first);
  late.fill();
  console.log(JSON.stringify(late));

  const settings = new Settings();
  const verbose = { ...settings, verbose: true };
  console.log(verbose.verbose, verbose.name, verbose.depth, settings.verbose);
  console.log(JSON.stringify(verbose), verbose);
  console.log('%s is a label', new Label('one'));
}

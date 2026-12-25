// Classes that extend nothing in common, but are used as one interface.
interface Shape {
  readonly name: string;
  area(): number;
  grow?(by: number): void;
}

class Circle implements Shape {
  readonly name = 'circle';
  constructor(public radius: number) {}
  area(): number {
    return 3 * this.radius ** 2;
  }
  grow(by: number): void {
    this.radius += by;
  }
}

class Rect implements Shape {
  readonly name = 'rect';
  #scale = 2;
  constructor(
    public width: number,
    public height: number,
  ) {}
  area(): number {
    return this.width * this.height * this.#scale;
  }
}

class Group implements Shape {
  #scale = 'none';
  readonly shapes: Shape[] = [];
  get name(): string {
    return `group ${this.#scale} of ${this.shapes.map((it) => it.name).join('+')}`;
  }
  add(shape: Shape): this {
    this.shapes.push(shape);
    this.#scale = `${this.shapes.length}`;
    return this;
  }
  area(): number {
    return this.shapes.reduce((sum, it) => sum + it.area(), 0);
  }
}

function largest(shapes: readonly Shape[]): Shape | undefined {
  let best: Shape | undefined;
  for (const shape of shapes) if (!best || shape.area() > best.area()) best = shape;
  return best;
}

function described(shape: Shape): string {
  if (shape instanceof Circle) return `circle of ${shape.radius}`;
  if (shape instanceof Rect) return `${shape.width} by ${shape.height}`;
  return shape instanceof Group ? `${shape.shapes.length} shapes` : 'nothing known';
}

function shapes(): void {
  const all: Shape[] = [new Circle(2), new Rect(3, 4), new Group().add(new Circle(1)).add(new Rect(1, 1))];
  for (const shape of all) {
    shape.grow?.(1);
    console.log(shape.name, shape.area(), described(shape));
  }
  console.log(largest(all)?.name, largest([]) === undefined, largest(all) === all[0]);
}

// Hierarchies that meet each other, and a field that is of another type in each.
abstract class Node {
  abstract value: unknown;
  constructor(protected readonly depth: number) {}
  show(): string {
    return `${this.depth}: ${String(this.value)}`;
  }
}

class Text extends Node {
  value: string;
  constructor(depth: number, text: string) {
    super(depth);
    this.value = text;
  }
}

class Count extends Node {
  value = 0;
  next(): this {
    this.value++;
    return this;
  }
}

class Comment {
  value: string[] = [];
  constructor(words: string) {
    for (const word of words.split(' ')) this.value.push(word);
  }
  show(): string {
    return `<!-- ${this.value.join(' ')} -->`;
  }
}

class Loud extends Comment {
  override show(): string {
    return super.show().toUpperCase();
  }
}

type Item = Text | Count | Comment;

function items(): void {
  const items = new Map<string, Item>([
    ['text', new Text(1, 'one')],
    ['count', new Count(2).next().next()],
    ['comment', new Comment('a b')],
    ['loud', new Loud('c')],
  ]);
  for (const [key, item] of items) {
    console.log(key, item.show(), item instanceof Node, item instanceof Comment, item instanceof Loud);
    if (item instanceof Count) console.log(item.value + 1);
    else if (item instanceof Text) console.log(item.value.length);
    else console.log(item.value.length, 'words');
  }
}

// Two that meet only in a variable, a result and a field.
class On {
  constructor(readonly since: number) {}
  press(): State {
    return new Off(this, this.since + 1);
  }
}
class Off {
  constructor(
    readonly before: State | null,
    readonly times: number,
  ) {}
  press(): State {
    return new On(this.times);
  }
}
type State = On | Off;

function states(): void {
  let state: State = new Off(null, 1);
  let changes = 0;
  while (changes < 5) {
    state = state.press();
    changes++;
  }
  console.log(state instanceof On ? state.since : state.times, state instanceof Off && state.before instanceof On);
}

// Neither meets the other, although both have the same methods.
class Left {
  value = 1;
  read = (): number => this.value;
}
class Right {
  value = 'r';
  read(): string {
    return this.value;
  }
}

// Told apart by a property that only some have.
class Cat {
  readonly kind = 'cat';
  lives = 9;
}
class Dog {
  readonly kind = 'dog';
  tricks = ['sit'];
}
function told(animal: Cat | Dog): string {
  const by = 'lives' in animal ? animal.lives : animal.tricks[0];
  return `${animal.kind} ${animal.kind === 'cat' ? animal.lives : animal.tricks.length} ${by}`;
}

export function main(): void {
  shapes();
  items();
  states();
  console.log(new Left().read(), new Right().read());
  console.log(told(new Cat()), told(new Dog()));
}

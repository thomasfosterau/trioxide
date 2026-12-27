// Instances in a `Map` whose keys are their classes, as in game engines and event buses.
abstract class Component {
  isActive = true;
}
class Position extends Component {
  constructor(
    public x = 0,
    public y = 0,
  ) {
    super();
  }
}
class Velocity extends Component {
  constructor(
    public dx = 1,
    public dy = 2,
  ) {
    super();
  }
}
class Label extends Component {
  text = "none";
  shout(): string {
    return this.text.toUpperCase();
  }
}

type Class<T> = new (...given: never[]) => T;

class Entity {
  private readonly parts = new Map<Function, Component>();

  add(part: Component): this {
    this.parts.set(part.constructor, part);
    return this;
  }

  get<T extends Component>(kind: Class<T>): T | undefined {
    return this.parts.get(kind) as T | undefined;
  }

  has(kind: Class<Component>): boolean {
    return this.parts.has(kind);
  }

  remove(kind: Class<Component>): boolean {
    return this.parts.delete(kind);
  }

  names(): string[] {
    return [...this.parts.keys()].map((it) => it.name);
  }

  *active(): Generator<Component> {
    for (const part of this.parts.values()) if (part.isActive) yield part;
  }
}

function entities(): void {
  const all: Entity[] = [];
  for (let index = 0; index < 6; index += 1) {
    const entity = new Entity().add(new Position(index, -index));
    if (index % 2 === 1) entity.add(new Velocity(index));
    if (index % 3 === 0) entity.add(new Label());
    all.push(entity);
  }
  for (let step = 0; step < 3; step += 1) {
    for (const entity of all) {
      const position = entity.get(Position);
      const velocity = entity.get(Velocity);
      if (position && velocity) {
        position.x += velocity.dx;
        position.y += velocity.dy;
      }
    }
  }
  for (const entity of all) {
    const { x, y } = entity.get(Position)!;
    console.log(x, y, entity.has(Velocity), entity.get(Label)?.shout(), entity.names().join());
  }
  const [first] = all as [Entity];
  first.get(Position)!.isActive = false;
  console.log([...first.active()].length, first.remove(Position), first.remove(Position));
  console.log(first.get(Position), first.get(Label));
  // The last one of a class wins.
  first.add(new Position(7)).add(new Position(8));
  console.log(first.get(Position)!.x, first.names());
}

abstract class Message {
  readonly at = 1;
}
class Placed extends Message {
  constructor(readonly total: number) {
    super();
  }
}
class Shipped extends Message {
  constructor(readonly days: number) {
    super();
  }
}

class Bus {
  private readonly handlers = new Map<Function, ((it: Message) => void)[]>();

  on<M extends Message>(kind: Class<M>, handler: (it: M) => void): void {
    const all = this.handlers.get(kind) ?? [];
    all.push(handler as (it: Message) => void);
    this.handlers.set(kind, all);
  }

  send(it: Message): number {
    const all = this.handlers.get(it.constructor) ?? [];
    for (const handler of all) handler(it);
    return all.length;
  }
}

function messages(): void {
  const bus = new Bus();
  let sum = 0;
  bus.on(Placed, (it) => {
    sum += it.total;
  });
  bus.on(Placed, (it) => {
    sum += it.at;
  });
  let sent = 0;
  for (let index = 0; index < 10; index += 1) {
    sent += bus.send(index % 3 ? new Placed(index) : new Shipped(index));
  }
  console.log(sum, sent);
}

/** Keys that are the classes of any values, which are asked for again. */
function kinds(): void {
  const counts = new Map<unknown, number>();
  for (const it of [[1], {}, new Position(), "text", [2], new Map(), 1, new Position()]) {
    counts.set(it.constructor, (counts.get(it.constructor) ?? 0) + 1);
  }
  console.log(counts.get(Array), counts.get(Object), counts.get(Position), counts.get(String));
  const seen = new Set<unknown>();
  for (const it of [new Label(), new Velocity(), new Label()]) seen.add(it.constructor);
  console.log(seen.size, seen.has(Label), seen.has(Position), seen.has(new Label().constructor));
  // One of the keys makes another instance.
  for (const kind of seen) console.log(new (kind as Class<Component>)());
}

export function main(): void {
  entities();
  messages();
  kinds();
}

main();

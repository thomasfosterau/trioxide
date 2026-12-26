// Classes used as values, by code that doesn't know which of them it has.
import { Big, Circle, Plain, Square } from './shapes.js';

interface Shape {
  area(): number;
}
type Kind = new (it: never) => Shape;

const kinds = new Map<string, Kind>([
  ['circle', Circle],
  ['square', Square],
  ['big', Big],
  ['plain', Plain],
]);

function make(name: string, it: unknown): Shape {
  const Found = kinds.get(name)!;
  return new Found(it as never);
}

function register<T>(kind: new () => T): new () => T {
  return kind;
}

function attempt(run: () => unknown): unknown {
  try {
    return run();
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

const late = (): (new () => { x: number })[] => [Late];
const early = attempt(() => late().length);

class Late {
  x = 1;
}

// Bundlers write classes like this. It is `undefined` before, and nothing throws for that alone.
const makeAssigned = (): number => new Assigned().x;
const unset = [attempt(() => typeof Assigned), attempt(makeAssigned)];
var Assigned = class {
  x = 2;
};

/** Is extended by a class in a function. */
class Outer {
  #secret = 42;

  inner(): new () => Outer & { show(): number } {
    const outer = this;
    return class extends Outer {
      show(): number {
        return outer.#secret;
      }
    };
  }
}

/** Has instances that only code that knows the class makes. */
class Service {
  calls = 0;

  constructor(readonly name: string) {}

  call(): string {
    this.calls++;
    return `${this.name} ${this.calls}`;
  }
}

class Container {
  #made = new Map<unknown, unknown>();

  get<T>(kind: new (name: string) => T): T {
    let it = this.#made.get(kind);
    if (!it) {
      it = new kind(kind.name);
      this.#made.set(kind, it);
    }
    return it as T;
  }
}

export function main(): void {
  for (const [name, kind] of kinds) {
    const it = make(name, name === 'circle' ? 3 : 'label');
    console.log(name, it.area(), it instanceof Square, it instanceof Circle, it instanceof kind, it);
  }
  const circle = make('circle', 2);
  if (circle instanceof Circle) {
    circle.r = 5;
    console.log(circle.area(), new Circle(1).area(), (circle as object).constructor === Circle);
  }
  console.log(Circle, Circle.name, Circle.length, Square.length, typeof Circle);
  console.log(Object.getPrototypeOf(Big) === Square, [Circle, Square].map((it) => it.name));
  console.log(new (register(Square))().label, (make('square', undefined) as Square).label);
  console.log(attempt(() => (Circle as unknown as () => void)()));
  console.log(JSON.stringify(Reflect.construct(Circle, [4])));
  console.log(early, late().map((It) => new It().x), new Late().x);
  console.log(unset, makeAssigned(), Assigned.name);
  const Inner = new Outer().inner();
  console.log(new Inner().show(), new Inner() instanceof Outer);
  const container = new Container();
  container.get(Service).call();
  console.log(container.get(Service).call(), container.get(Service) === container.get(Service));
  console.log(new Service('own').call());
  console.log(Circle.prototype.area.call(new Circle(2)));
}

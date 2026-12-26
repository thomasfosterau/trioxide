// Classes that functions extend or change without knowing them.
type Constructor<T = object> = new (...args: any[]) => T;

class Point {
  x = 1;

  read(): number {
    return this.x;
  }
}

const Doubled = <T extends Constructor<Point>>(Base: T) =>
  class extends Base {
    override read(): number {
      return super.read() * 2;
    }
  };

class Walker {
  steps = 0;

  move(): string {
    return `walked ${this.steps}`;
  }
}

class Swimmer {
  move(): string {
    return 'swam';
  }
}

function mix(target: Constructor, source: Constructor): void {
  for (const name of Object.getOwnPropertyNames(source.prototype)) {
    if (name !== 'constructor') {
      const property = Object.getOwnPropertyDescriptor(source.prototype, name)!;
      Object.defineProperty(target.prototype, name, property);
    }
  }
}

function total(points: Point[]): number {
  return points.reduce((sum, it) => sum + it.read(), 0);
}

export function main(): void {
  const Double = Doubled(Point);
  console.log(total([new Point(), new Double()]), new Double() instanceof Point);
  const walker = new Walker();
  console.log(walker.move());
  mix(Walker, Swimmer);
  console.log(walker.move(), new Walker().move());
}

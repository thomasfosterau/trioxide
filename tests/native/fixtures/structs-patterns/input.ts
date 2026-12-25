// Object patterns in loops and parameters, of instances and of other objects.

interface Point {
  x: number;
  y: number;
  label?: string;
}

const points: Point[] = [
  { x: 1, y: 2 },
  { x: 3, y: 4, label: 'far' },
  { x: 5, y: -6 },
];

function length({ x, y }: Point): number {
  return Math.sqrt(x * x + y * y);
}

function named({ label = 'none', x: across }: Point, before: string, { y }: Point): string {
  return `${before}${label} ${across} ${y}`;
}

// These see how their parameters are declared.
function counts({ x }: Point): number {
  return arguments.length + x;
}
function redeclares({ x }: Point): number {
  var x = x + 1;
  return x;
}
function* yields({ x }: Point): Generator<number> {
  yield x;
}
function depends({ x, y = x }: { x: number; y?: number }, z = y): number {
  return x + y + z;
}

class Box {
  width: number;
  height: number;
  constructor({ x, y }: Point) {
    this.width = x;
    this.height = y;
  }
  grow({ x, y }: Point): Box {
    return new Box({ x: this.width + x, y: this.height + y });
  }
}
class Named extends Box {
  name: string;
  constructor({ x, y }: Point, name: string) {
    super({ x, y });
    this.name = name;
  }
}

function attempt(action: () => unknown): string {
  try {
    return String(action());
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

export function main() {
  const lines: string[] = [];
  const log = (...values: unknown[]) => {
    lines.push(values.map(String).join(' '));
  };

  let sum = 0;
  for (const { x, y, label } of points) {
    if (x === 3) continue;
    sum += x * y;
    const text = label ?? 'no label';
    log(x, y, text);
  }
  outer: for (let { x } of points) {
    x += 1;
    for (const { y } of points) {
      if (y === 4) continue outer;
      if (x > 5) break outer;
      log(x, y);
    }
  }
  for (const { x } of points) {
    const y = x;
    {
      const x = y + 1;
      log(x, y);
    }
  }
  const later: (() => number)[] = [];
  for (const { x } of points) later.push(() => x);
  log(sum, later.map((it) => it()).join());

  log(points.map(({ x, y }) => x + y).join(), points.filter(({ y }) => y > 0).length);
  log(points.reduce((all, { x }) => all + x, 0), points.some(({ label }) => label === 'far'));
  points.forEach(({ x }, index) => log(index, x));
  log(length(points[1]), named(points[1], '-', points[2]), named(points[0], '+', points[1]));
  log(counts(points[2]), redeclares(points[0]), [...yields(points[1])].join());
  log(depends({ x: 1 }), depends({ x: 1, y: 2 }), depends({ x: 1, y: 2 }, 3));
  log(length.length, named.length, depends.length, (({ x }: Point) => x).length);

  const box = new Box({ x: 1, y: 2 }).grow({ x: 3, y: 4 });
  const child = new Named(points[0], 'child');
  log(box.width, box.height, child.name, child.width);

  const missing = [undefined, null] as unknown as Point[];
  log(attempt(() => { for (const { x } of [missing[0]]) log(x); }));
  log(attempt(() => { for (const { x } of [missing[1]]) log(x); }));
  log(attempt(() => (({ x }: Point) => x)(missing[0])));
  log(attempt(() => (({ x }: Point, y: number) => x + y)(missing[1], 1)));
  log(attempt(() => length(missing[0])));
  log(attempt(() => { for (const { length } of ['a', 'bc']) log(length); }));
  return lines.join('\n');
}

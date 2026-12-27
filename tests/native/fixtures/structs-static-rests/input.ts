// Static methods with any number of arguments.

interface Point {
  x: number;
  y: number;
}

class Rect {
  constructor(
    readonly min: Point,
    readonly max: Point,
  ) {}
  static of(...points: Point[]): Rect {
    const xs = points.map((it) => it.x);
    const ys = points.map((it) => it.y);
    return new Rect(
      { x: Math.min(...xs), y: Math.min(...ys) },
      { x: Math.max(...xs), y: Math.max(...ys) },
    );
  }
  static union(first: Rect, ...others: Rect[]): Rect {
    return others.reduce((all, it) => Rect.of(all.min, all.max, it.min, it.max), first);
  }
  get size(): number {
    return (this.max.x - this.min.x) * (this.max.y - this.min.y);
  }
}

export function main() {
  const one = Rect.of({ x: 1, y: 1 }, { x: 4, y: 3 });
  const list = [
    { x: 0, y: 0 },
    { x: 2, y: 9 },
  ];
  console.log(one.size, Rect.of(...list).size, Rect.of().size, Rect.of(list[0]!).size);
  console.log(Rect.union(one).size, Rect.union(one, Rect.of(...list), Rect.of(list[1]!)));
}

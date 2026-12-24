// The methods that lists have. The passes that make loops of `map` and others don't run here.
class Point {
  constructor(
    public x: number,
    public y: number,
  ) {}
}

function heights(points: Point[]): number[] {
  const all: number[] = [];
  for (const point of points) if (point.x > 0) all.push(point.y);
  return all.slice(1);
}

function counts(values: number[], size: number): number[] {
  const all = new Array(size).fill(0);
  for (const value of values) all[value % size]++;
  return all;
}

function cube(size: number): number[] {
  const all = new Array<number>(size);
  for (let i = 0; i < size; i++) all[i] = i ** 3;
  return all;
}

const points = [new Point(1, 2), new Point(-3, 4), new Point(5, 6)];
const found = heights(points);
console.log(found.join(" "), found.indexOf(6), found.includes(4), 1 in found, found.at(-1));
console.log(counts(cube(9), 4).reverse().join());

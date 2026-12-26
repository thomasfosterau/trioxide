export class Point {
  constructor(
    public x: number,
    public y: number,
  ) {}
}

export function total(...points: Point[]): number {
  let sum = 0;
  for (const point of points) sum += point.x + point.y;
  return sum;
}

export const longest = (least: number, ...names: string[]): string => {
  let best = '';
  for (const name of names) if (name.length > best.length) best = name;
  return best.length >= least ? best : 'none';
};

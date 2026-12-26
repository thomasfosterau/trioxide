import { Point, longest, total } from './points.js';

function moved(by: number, ...points: Point[]): Point[] {
  return points.map((it) => new Point(it.x + by, it.y));
}

/** Its last argument may be missing, and the one before too. */
function counted(first?: string, second = 'default', ...others: number[]): string {
  return `${first} ${second} ${others.length} ${others.join('+')}`;
}

/** This sees how many arguments there were. */
function sees(...all: number[]): string {
  // eslint-disable-next-line prefer-rest-params
  return `${all.length} ${arguments.length}`;
}

/** The program does more than call this. */
function measured(first: number, ...others: number[]): number {
  return first + others.length;
}

function* each(...values: number[]): Generator<number> {
  for (const value of values) yield value * 2;
}

async function later(...values: number[]): Promise<number> {
  await null;
  return values.reduce((sum, value) => sum + value, 0);
}

function depth(...path: string[]): number {
  return path.length >= 3 ? path.length : depth(...path, 'more');
}

function ordered(...values: number[]): number {
  return values.length;
}

export async function main(): Promise<void> {
  const points = [new Point(1, 2), new Point(3, 4)];
  console.log(total(), total(points[0]!), total(...points), total(new Point(5, 6), ...points));
  console.log(moved(10).length, moved(10, ...points)[1]!.x);
  console.log(longest(3, 'a', 'bcd', 'ef'), longest(4, 'a'));
  console.log(counted());
  console.log(counted('one'));
  console.log(counted('one', undefined, 3, 4));
  console.log(counted('one', 'two', ...[5, 6], 7));
  console.log(sees(1, 2, 3));
  console.log(measured(1, 2, 3), measured.length, [5, 6].map(measured).join());
  console.log([...each(1, 2, 3)].join(), await later(1, 2, 3), depth(), depth('a', 'b', 'c', 'd'));

  const order: string[] = [];
  const note = (name: string, value: number) => {
    order.push(name);
    return value;
  };
  console.log(ordered(note('a', 1), ...[note('b', 2), note('c', 3)], note('d', 4)), order.join());

  // Each call has a list of its own.
  const kept: number[][] = [];
  const keep = (...values: number[]) => {
    values.push(0);
    kept.push(values);
  };
  const given = [1, 2];
  keep(...given);
  keep(...given);
  console.log(JSON.stringify(kept), given.length);
}

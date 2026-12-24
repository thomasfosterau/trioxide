// The methods of arrays that lists have, `in`, and `new Array(length)`.

const log = (...values: unknown[]) => console.log(...values);

function attempt(run: () => void) {
  try {
    run();
  } catch (error) {
    log((error as Error).name, (error as Error).message);
  }
}

class Point {
  constructor(
    public x: number,
    public y: number,
  ) {}
}

function show(numbers: number[]): string {
  return `${numbers.length}: ${numbers.join(" ")}`;
}

function numbers() {
  const all = [5, 3, NaN, 8, 3];
  log(all.indexOf(3), all.indexOf(NaN), all.indexOf(9), all.includes(NaN), all.includes(4));
  log(all.at(0), all.at(-1), all.at(-6), all.at(5), all.at(1.9), all.at(NaN));
  log(show(all.slice()), show(all.slice(1)), show(all.slice(-2)), show(all.slice(1, -1)));
  log(show(all.slice(3, 1)), show(all.slice(-99, 99)), show(all.slice(0, all[9])));
  const copy = all.slice();
  copy[0] = 100;
  log(all[0], copy[0], copy.reverse() === copy, show(copy), copy.join(), copy.join(""));
  log(show(copy.fill(7)), show([1, 2, 3].reverse()));
}

function lengths() {
  const zeros = new Array(4).fill(0);
  zeros[1]++;
  log(show(zeros), 0 in zeros, 4 in zeros, -1 in zeros);
  const size = zeros.length * 2;
  const holes = new Array<number>(size);
  log(holes.length, 0 in holes, holes[0], holes.includes(undefined!), holes.indexOf(undefined!));
  for (let i = 0; i < size; i += 3) holes[i] = i * i;
  log(show(holes), 3 in holes, 4 in holes);
  log(holes.shift(), 2 in holes, 1 in holes, holes.pop(), 5 in holes, 6 in holes, show(holes));
  log(show(holes.reverse()), 0 in holes, 3 in holes, 5 in holes);
  const part = holes.slice(2, 5);
  log(show(part), 0 in part, 1 in part, 2 in part);
  part[7] = 1;
  log(5 in part, 7 in part, part.length, part.indexOf(1));
  part[5] = undefined!;
  log(5 in part, 6 in part, part.indexOf(undefined!));
  for (const length of [-1, 1.5, NaN]) attempt(() => log(new Array<number>(length).length));
  let evaluated = 0;
  attempt(() => log(new Array(-size).fill(evaluated++).length));
  log(evaluated);
  const none = new Array<number>(0);
  none.push(1);
  log(show(none));
}

// More holes than fit in one word.
function many() {
  const numbers = new Array<number>(200);
  for (let i = 0; i < 200; i += 7) numbers[i] = i;
  for (let i = 0; i < 3; i++) numbers.shift();
  let present = "";
  for (let i = 0; i < numbers.length; i++) if (i in numbers) present += `${i}:${numbers[i]} `;
  log(present, numbers.length);
  while (numbers.length > 100) numbers.pop();
  numbers.push(5);
  log(100 in numbers, 99 in numbers, 95 in numbers, show(numbers.slice(60).reverse()));
  for (let i = 100; i >= 0; i--) numbers[i] = i;
  log(numbers.length, 50 in numbers, numbers.indexOf(64), 101 in numbers);
}

function far() {
  const large = new Array<number>(40_000_000);
  large[5] = 1;
  large[39_999_999] = 2;
  log(large.length, 5 in large, 6 in large, large.indexOf(2), show(large.slice(-3)));
  large.pop();
  log(large.length, 39_999_999 in large);
}

function points() {
  const a = new Point(1, 2);
  const b = new Point(3, 4);
  const all = [a, b];
  log(all.indexOf(b), all.includes(a), all.indexOf(new Point(1, 2)), all.at(-1)!.x);
  const slice = all.slice(1);
  slice[0].x = 9;
  slice.push(a);
  log(b.x, slice.length, all.length, slice.reverse()[0] === a);
  const grid = new Array<Point>(3).fill(a);
  grid[1] = b;
  log(grid[0] === grid[2], grid[1].y, grid.length);
  const later = new Array<Point>(2);
  later[1] = a;
  log(later[0] === undefined, 0 in later, 1 in later, later[1].y);
  attempt(() => log(later[0].x));
}

function rows() {
  const board: number[][] = [];
  for (let y = 0; y < 3; y++) board.push(new Array(3).fill(y));
  board[1][1] = 5;
  const table = new Array<number[]>(2);
  table[0] = board[1].slice();
  table[1] = board[1];
  table[1][0] = 8;
  log(show(board[0]), show(board[1]), show(table[0]), show(table[1]), board.indexOf(table[1]));
}

function mapped() {
  const points = [new Point(1, 2), new Point(3, 4), new Point(5, 6)];
  const xs = points.map((point) => point.x);
  const doubled = xs.map((x) => x * 2);
  const moved = points.map((point) => new Point(point.x + 1, point.y));
  const high = moved.filter((point) => point.x > 2);
  let total = 0;
  high.forEach((point) => {
    total += point.x;
  });
  const sum = doubled.reduce((sum, x) => sum + x, 0);
  const found = points.find((point) => point.y === 4);
  log(show(xs), show(doubled), total, sum, found!.x, high.length);
  const sparse = new Array<number>(4);
  sparse[2] = 3;
  const kept = sparse.map((x) => x + 1);
  let calls = 0;
  sparse.forEach(() => {
    calls++;
  });
  log(show(kept), 0 in kept, 2 in kept, calls);
}

function missing(give: boolean) {
  const numbers = give ? [1] : undefined;
  attempt(() => log(numbers!.slice(1).length));
  attempt(() => log(0 in numbers!));
  attempt(() => log(numbers!.join()));
  log(numbers?.indexOf(1), numbers?.at(0));
}

// These stay arrays.
function others() {
  const mixed = new Array(2);
  mixed[0] = "a";
  log(mixed.join("-"), mixed);
  const texts = ["b", "a"];
  log(texts.slice(1), texts.reverse(), texts.indexOf("a"));
  const flat = new Array(1, 2);
  log(flat.length);
  const length: unknown = "3";
  log(new Array(length as number).length);
  const separated = [1, 2];
  const separator = { toString: () => "+" };
  log(separated.join(separator as unknown as string));
}

export function main(): void {
  numbers();
  lengths();
  many();
  far();
  points();
  rows();
  mapped();
  missing(true);
  missing(false);
  others();
}

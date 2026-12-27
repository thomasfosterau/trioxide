// Loops over lists of plain values that run no code but their own, whose elements are found once.

const lines: string[] = [];
const print = (name: string, ...values: (string | number | boolean | bigint)[]): void => {
  lines.push(`${name}: ${values.join(" ")}`);
};

function count(length: number, by = 1): number[] {
  const list: number[] = [];
  for (let i = 0; i < length; i++) list.push(i * by);
  return list;
}

function axpy(a: number[], b: readonly number[], k: number): void {
  for (let i = 0; i < a.length; i++) a[i] = a[i]! * k + b[i]!;
}

function shift(from: number[], to: number[], length: number): void {
  for (let i = 0; i < length; i++) to[i + 1] = from[i]!;
}

/** Each assignment makes the list longer, so the loop goes on until `most`. */
function grow(list: number[], most: number): void {
  for (let i = 0; i < list.length && i < most; i++) list[i + 1] = list[i]! + 1;
}

function growOther(list: number[], same: number[], most: number): number {
  let rounds = 0;
  for (let i = 0; i < list.length; i++) {
    if (i < most) same[list.length] = i;
    rounds++;
  }
  return rounds;
}

/** Leaves holes, or elements far away, in the middle of the loop. */
function scatter(list: number[], step: number, length: number): number {
  let sum = 0;
  for (let i = 0; i < length; i++) {
    list[i * step] = i;
    sum += list[i] ?? 100;
  }
  return sum;
}

function sumTo(list: readonly number[], limit: number): number {
  let sum = 0;
  for (let i = 0; i < limit; i++) sum += list[i]!;
  return sum;
}

function sumThrough(list: readonly number[], limit: number): number {
  let sum = 0;
  for (let i = -1; i <= limit; i++) sum += list[i] ?? 0.5;
  return sum;
}

function missing(list: readonly (number | undefined)[], from: number, to: number): number {
  let found = 0;
  for (let i = from; i < to; i++) if (list[i] === undefined) found++;
  return found;
}

function halves(list: number[], length: number): number {
  let sum = 0;
  for (let i = 0; i < length; i += 0.5) {
    const it = list[i];
    if (it !== undefined) sum += it;
  }
  return sum;
}

function sort(list: number[]): void {
  for (let i = 1; i < list.length; i++) {
    const it = list[i]!;
    let j = i - 1;
    while (j >= 0 && list[j]! > it) {
      list[j + 1] = list[j]!;
      j--;
    }
    list[j + 1] = it;
  }
}

function reverse(list: number[]): void {
  for (let i = 0, j = list.length - 1; i < j; i++, j--) {
    const it = list[i]!;
    list[i] = list[j]!;
    list[j] = it;
  }
}

function multiply(a: number[][], b: number[][], to: number[][], n: number): void {
  for (let i = 0; i < n; i++) {
    for (let j = 0; j < n; j++) to[i]![j] = 0;
    for (let k = 0; k < n; k++) {
      const by = a[i]![k]!;
      for (let j = 0; j < n; j++) to[i]![j]! += by * b[k]![j]!;
    }
  }
}

/** Rows that aren't there are only noticed when an element of them is used. */
function rowSum(rows: number[][], y: number, length: number): string {
  let sum = 0;
  try {
    for (let x = 0; x < length; x++) sum += rows[y]![x]!;
  } catch (error) {
    return `${(error as Error).name} after ${sum}`;
  }
  return String(sum);
}

/** Rows that the loop replaces. */
function replaceRows(rows: number[][], other: number[]): number {
  let sum = 0;
  for (let x = 0; x < 4; x++) {
    sum += rows[1]![x]!;
    if (x === 1) rows[1] = other;
  }
  return sum;
}

function pairs(rows: number[][], length: number): number {
  let sum = 0;
  outer: for (let y = 0; y < length; y++) {
    for (let x = 0; x < length; x++) {
      if (rows[y]![x] === 3) continue outer;
      if (rows[y]![x] === 8) break outer;
      sum += rows[y]![x]! * (x + 1);
    }
  }
  return sum;
}

function sieve(flags: boolean[], n: number): number {
  let found = 0;
  for (let i = 0; i < n; i++) flags[i] = true;
  for (let i = 2; i < n; i++) {
    if (!flags[i]) continue;
    found++;
    for (let j = i * i; j < n; j += i) flags[j] = false;
  }
  return found;
}

function bits(list: number[], words: number[]): number {
  let all = 0;
  for (let i = 0; i < words.length; i++) {
    words[i] = (words[i]! << 1) ^ (list[i]! | 0);
    all |= words[i]!;
  }
  return all >>> 0;
}

function bigs(list: bigint[], by: bigint): bigint {
  let sum = 0n;
  for (let i = 0; i < list.length; i++) {
    list[i] = BigInt.asIntN(64, list[i]! * by);
    sum = BigInt.asIntN(64, sum + list[i]!);
  }
  return sum;
}

type Color = "red" | "green";

function turn(colors: Color[]): number {
  let reds = 0;
  for (let i = 0; i < colors.length; i++) {
    if (colors[i] === "red") reds++;
    colors[i] = colors[i] === "red" ? "green" : "red";
  }
  return reds;
}

class Filter {
  readonly weights: number[];
  #state: number[] = [];
  bias = 0.5;

  constructor(readonly size: number) {
    this.weights = count(size, 0.25);
    for (let i = 0; i < size; i++) this.#state.push(0);
  }

  run(input: readonly number[]): number {
    for (let i = 0; i < this.size; i++) this.#state[i] = this.#state[i]! + input[i]! * this.weights[i]! + this.bias;
    let most = -Infinity;
    for (let i = 0; i < this.#state.length; i++) if (this.#state[i]! > most) most = this.#state[i]!;
    return most;
  }

  /** The loop replaces a list that it uses. */
  replace(other: number[]): number {
    let sum = 0;
    let weights = this.weights;
    for (let i = 0; i < 4; i++) {
      sum += weights[i]!;
      if (i === 1) weights = other;
    }
    return sum;
  }
}

function countDown(list: number[], values: readonly number[], capacity: number): void {
  for (let i = 0; i < values.length; i++) {
    for (let j = capacity; j >= values[i]!; j--) list[j] = Math.max(list[j]!, list[j - values[i]!]! + values[i]!);
  }
}

function doWhile(list: number[]): number {
  let i = 0;
  do {
    list[i] = (list[i] ?? 7) + 1;
    i++;
  } while (i < list.length);
  return i;
}

function texts(rows: readonly number[][]): string {
  return rows.map((it) => it.join()).join(" ");
}

/** An index that starts again at 0, as in games on a torus. */
function wrap(i: number, n: number): number {
  let k = i % n;
  while (k < 0) k += n;
  return k;
}

function neighbours(cells: readonly number[], width: number): number[] {
  const counts: number[] = [];
  for (let y = 0; y < width; y++) {
    for (let x = 0; x < width; x++) {
      let count = 0;
      for (let dy = -1; dy <= 1; dy++) {
        for (let dx = -1; dx <= 1; dx++) count += cells[wrap(y + dy, width) * width + wrap(x + dx, width)]!;
      }
      counts.push(count);
    }
  }
  return counts;
}

function remainders(from: number, to: number, by: number): string {
  let all = "";
  for (let i = from; i <= to; i++) {
    const [some, other] = [i % by, i % 3];
    all += `${Object.is(some, -0) ? "-0" : some}/${1 / other} `;
  }
  return all;
}

// Loops that call functions, some of which change what the loop uses.

let width = 3;

function halve(x: number): number {
  return x > 4 ? x / 2 : x + 1;
}

function halveAll(from: readonly number[], to: number[]): void {
  for (let i = 0; i < from.length; i++) to[i] = halve(from[i]!) + halve(i);
}

function append(list: number[], value: number): number {
  if (list.length < 9) list.push(value);
  return value;
}

function drop(list: number[]): number {
  return list.length > 2 ? (list.pop() ?? 0) : 0;
}

function appended(list: number[]): number {
  let sum = 0;
  for (let i = 0; i < list.length; i++) sum += list[i]! + append(list, i);
  return sum;
}

function dropped(list: number[]): number {
  let sum = 0;
  for (let i = 0; i < 8; i++) sum += (list[i] ?? 0.5) + drop(list);
  return sum;
}

function widen(): number {
  width++;
  return width;
}

function untilWidth(list: readonly number[]): number {
  let sum = 0;
  for (let i = 0; i < width; i++) {
    sum += list[i] ?? 100;
    if (i < 2) sum += widen();
  }
  return sum;
}

function swapRow(rows: number[][], other: number[]): number {
  rows[1] = other;
  return 1;
}

function rowsSwapped(rows: number[][], other: number[]): number {
  let sum = 0;
  for (let x = 0; x < 3; x++) sum += rows[1]![x]! + (x === 1 ? swapRow(rows, other) : 0);
  return sum;
}

class Board {
  cells: number[] = count(9);
  #turns = 0;

  at(x: number, y: number): number {
    return this.cells[wrap(y, 3) * 3 + wrap(x, 3)]!;
  }

  around(): number {
    let sum = 0;
    for (let i = 0; i < this.cells.length; i++) sum += this.cells[i]! * this.at(i, i + 1);
    return sum;
  }

  turn(): number {
    this.#turns++;
    if (this.#turns === 2) this.cells = [10, 20, 30, 40];
    return this.#turns;
  }

  turning(): number {
    let sum = 0;
    for (let i = 0; i < 4; i++) sum += this.cells[i]! + this.turn();
    return sum;
  }
}

export function main(): string {
  const a = count(20, 0.5);
  axpy(a, count(20, 3), 2);
  print("axpy", a.join());
  axpy(a, count(5), 1);
  print("too few to add", a.join());
  axpy(a, a, 0);
  print("with itself", a.join());

  const same = count(6);
  shift(same, same, 6);
  print("shifted into itself", same.join(), same.length);
  const short = [9];
  shift(count(4), short, 4);
  print("longer", short.join(), short.length);
  shift(count(3), short, 6);
  print("from too few", short.join(), short.length);

  const grown = [1];
  grow(grown, 12);
  print("grown", grown.join(), grown.length);
  const both = [1, 2];
  print("grown elsewhere", growOther(both, both, 5), both.join());

  const scattered: number[] = [];
  print("scattered", scatter(scattered, 2, 5), scattered.join(), scattered.length);
  const far = count(3);
  print("far", scatter(far, 100000000, 4), far[0]!, far[100000000]!, far.length, far[1]!, far[200000000]!);
  const negative = count(3);
  print("before the start", scatter(negative, -1, 3), negative.length, negative[-1]!, negative[-2]!);

  const list = count(10);
  for (const limit of [0, 3, 3.5, 10, 12, -1, NaN]) print(`up to ${limit}`, sumTo(list, limit), sumThrough(list, limit));
  print("undefined", missing(list, -2, 12), missing([], 0, 3));
  const holes: (number | undefined)[] = new Array(5);
  holes[2] = NaN;
  print("holes", missing(holes, 0, 5), missing([undefined, 1, NaN], 0, 3));
  print("halves", halves(list, 10), halves([], 2));

  const unsorted = [5, 3, 9, 1, -0, 0, 7, 3];
  sort(unsorted);
  print("sorted", unsorted.join(), Object.is(unsorted[0], -0));
  reverse(unsorted);
  print("reversed", unsorted.join());
  const gaps = [3];
  gaps[2] = 1;
  gaps[3] = 2;
  sort(gaps);
  print("sorted with a hole", gaps.join(), gaps.length);

  const n = 5;
  const square = (by: number): number[][] => [0, 1, 2, 3, 4].map((it) => count(n, by + it));
  const product: number[][] = square(0);
  multiply(square(1), square(2), product, n);
  print("product", texts(product));
  const itself = square(1);
  multiply(itself, itself, itself, n);
  print("into itself", texts(itself));
  const shared = count(3);
  const rows = [shared, shared, shared];
  multiply(rows, rows, rows, 3);
  print("one row", texts(rows));

  print("rows", rowSum(square(1), 2, 5), rowSum(square(1), 2, 7), rowSum(square(1), 9, 0), rowSum(square(1), 9, 1), rowSum(square(1), -1, 1));
  print("replaced", replaceRows([count(4), count(4)], count(4, 10)), pairs(square(1), 5));

  const flags: boolean[] = [];
  print("sieve", sieve(flags, 60), flags.length, sieve(flags, 100), flags.length);
  const words = [1, 2 ** 31, 7, 4.5];
  print("bits", bits([1.5, -1, 2 ** 33 + 5], words), words.join());
  const large = [1n, 2n ** 62n, -3n];
  print("bigints", bigs(large, 5n), large.join());
  const colors: Color[] = ["red", "green", "red"];
  print("tags", turn(colors), turn(colors), colors.join());

  const filter = new Filter(6);
  print("fields", filter.run(count(6)), filter.run(count(4)), filter.run(count(6)), filter.replace([10, 20, 30, 40]));

  const best = count(12, 0);
  countDown(best, [3, 5, 4], 11);
  print("down", best.join());
  const once: number[] = [];
  print("do", doWhile(once), once.join(), doWhile(count(3)));
  print("around", neighbours([1, 0, 0, 1, 0, 1, 0, 0, 1], 3).join(), neighbours([1, 0, 1, 1], 2).join());
  print("remainders", remainders(-4, 4, 2), remainders(-1, 1, 0), remainders(-3, 3, -2), remainders(-3, 3, 1.5));

  const halved = count(4);
  halveAll(count(8), halved);
  print("through a function", halved.join());
  halveAll(halved, halved);
  print("into itself", halved.join());
  print("appended", appended([1, 2]), "dropped", dropped(count(7)), dropped([]));
  print("until", untilWidth(count(4)), width, "rows", rowsSwapped([count(3), count(3)], count(3, 10)));
  const board = new Board();
  print("board", board.around(), board.turning(), board.cells.join());
  return lines.join("\n");
}

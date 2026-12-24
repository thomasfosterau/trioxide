// Arrays that only hold Numbers are lists of `f64`.

const log = (...values: unknown[]) => console.log(...values);

function sum(numbers: number[]): number {
  let total = 0;
  for (let i = 0; i < numbers.length; i++) total += numbers[i];
  return total;
}

function basics() {
  const numbers = [1, 2.5, -3];
  numbers.push(4);
  numbers.push(numbers.length, numbers[0] + numbers[1]);
  log(sum(numbers), numbers.length);
  numbers[2] = 10;
  numbers[1] += 5;
  numbers[0]++;
  --numbers[3];
  log(numbers[0], numbers[1], numbers[2], numbers[3], numbers[1]++, numbers[1]);
  numbers[1] <<= 2;
  numbers[1] **= 2;
  log(numbers[1], -numbers[1], ~numbers[1], +numbers[1], !numbers[1], typeof numbers[1]);
  log(numbers.pop(), numbers.shift(), numbers.length);
  for (const number of numbers) log(number, number * 2);
}

function holes() {
  const numbers = [1, 2];
  numbers[4] = 5;
  log(numbers.length, numbers[3], numbers[9], numbers[-1], numbers[0.5]);
  for (const number of numbers) log(number, number === undefined, number + 1);
  let total = 0;
  for (const number of numbers) total += number ?? 0;
  log(total);
  const missing = numbers[2];
  log(missing, typeof missing, missing === undefined, missing == null, missing === null, `${missing}`);
  log(missing + 1, missing < 1, missing >= 1, missing | 0, missing || 7, missing ?? 8, missing && 9);
  numbers[2]++;
  numbers[3] ||= 3;
  numbers[7] ??= 4;
  numbers[0] &&= 6;
  log(numbers[2], numbers[3], numbers[7], numbers[0], numbers.length);
  const empty: number[] = [];
  empty.push(1);
  log(empty.pop(), empty.pop(), empty.shift(), empty.length, empty[0]);
}

function keys() {
  const numbers = [10, 20, 30];
  const none = numbers[8];
  numbers[none] = 1;
  numbers[NaN] = 2;
  numbers[-0] = 3;
  numbers[-1] = 4;
  numbers[1.5] = 5;
  log(numbers[none], numbers[NaN], numbers[0], numbers[-1], numbers[1.5], numbers.length);
  const indices = [2, 0, 1];
  log(numbers[indices[0]], numbers[indices[1]], numbers[indices[2]], numbers[indices[3]]);
}

function nan() {
  const numbers = [NaN, 0, -0];
  const read = numbers[5];
  numbers.push(read + 1, 0 / 0, read * 2);
  for (const number of numbers) log(number, number === undefined, number === number, Object.is(number, -0));
  log(numbers[0] === numbers[0], numbers[5] === numbers[9], numbers[8] === numbers[9], numbers[1] === numbers[2]);
  log(numbers[8] !== numbers[0], numbers[8] == numbers[9], numbers[8] == undefined, numbers[0] === undefined);
}

class Vector {
  values: number[] = [];
  last = 0;
  constructor(size: number) {
    for (let i = 0; i < size; i++) this.values.push(i * i);
  }
  dot(other: Vector): number {
    let total = 0;
    for (let i = 0; i < this.values.length; i++) total += this.values[i] * other.values[i];
    return total;
  }
  scale(by: number) {
    for (let i = 0; i < this.values.length; i++) this.values[i] *= by;
  }
  take(): number | undefined {
    const value = this.values.pop();
    if (value !== undefined) this.last = value;
    return value;
  }
}

function fields() {
  const a = new Vector(5);
  const b = new Vector(5);
  a.scale(0.5);
  log(a.dot(b));
  while (a.take() !== undefined) log(a.last);
  log(a.take(), a.values.length, b.values[4]);
}

function sieve(limit: number): number {
  const composite: number[] = [];
  for (let i = 0; i <= limit; i++) composite.push(0);
  let count = 0;
  for (let i = 2; i <= limit; i++) {
    if (composite[i]) continue;
    count++;
    for (let j = i * i; j <= limit; j += i) composite[j] = 1;
  }
  return count;
}

function sort(numbers: number[], low: number, high: number) {
  if (low >= high) return;
  const pivot = numbers[(low + high) >> 1];
  let i = low;
  let j = high;
  while (i <= j) {
    while (numbers[i] < pivot) i++;
    while (numbers[j] > pivot) j--;
    if (i <= j) {
      const swapped = numbers[i];
      numbers[i] = numbers[j];
      numbers[j] = swapped;
      i++;
      j--;
    }
  }
  sort(numbers, low, j);
  sort(numbers, i, high);
}

function sorted() {
  const numbers: number[] = [];
  let seed = 7;
  for (let i = 0; i < 20; i++) {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    numbers.push(seed % 100);
  }
  sort(numbers, 0, numbers.length - 1);
  let text = "";
  for (const number of numbers) text += `${number} `;
  log(text);
}

const memo: number[] = [];
function fibonacci(n: number): number {
  if (n < 2) return n;
  const known = memo[n];
  if (known !== undefined) return known;
  const result = fibonacci(n - 1) + fibonacci(n - 2);
  memo[n] = result;
  return result;
}

function find(numbers: number[], wanted: number): number | undefined {
  for (const number of numbers) if (number > wanted) return number;
  return undefined;
}

function results() {
  const numbers = [3, 6, 9];
  const found = find(numbers, 4);
  const missing = find(numbers, 40);
  log(found, missing, (found ?? 0) + (missing ?? 100));
  const chosen = numbers.length > 2 ? numbers[2] : 0;
  const maximum = Math.max(numbers[0], numbers[1]);
  log(chosen, maximum, Math.sqrt(numbers[2]), String(numbers[7]));
  let first: number | null = null;
  for (const number of numbers) first = first === null ? number : Math.min(first, number);
  log(first);
  const later = () => numbers[1];
  numbers[1] = 7;
  log(later());
}

// These hold something else too, or are used in other ways, and stay arrays.
function others() {
  const mixed: (number | string)[] = [1, "2"];
  mixed.push(3);
  log(mixed[0] + (mixed[1] as string), mixed.length);
  const large = [1n, 2n];
  large[0]++;
  log(large[0] + large[1]);
  const printed = [1, 2];
  printed[3] = 4;
  log(printed);
  const names: string[] = [];
  for (const key in { a: 1, b: 2 }) names.push(key);
  log(names[0] + names[1]);
  const text = [1, 2];
  let index: number | string = 0;
  index = "length";
  log(text[index as number]);
  const unknown: number[] = [];
  unknown.push(JSON.parse('"5"'));
  log(unknown[0] + 1);
  const objects: number[] = [];
  objects.push({ valueOf: () => 3 } as unknown as number);
  objects[0]++;
  log(objects[0]);
}

export function main(): void {
  basics();
  holes();
  keys();
  nan();
  fields();
  log(sieve(1000));
  sorted();
  log(fibonacci(80), memo.length, memo[0]);
  results();
  others();
}

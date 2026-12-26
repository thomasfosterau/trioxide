// Lists of Numbers that only hold integers of 32 bits, where `undefined` is one more value.

export function main(): void {
  graph(12);
  sets(20);
  heap([5, 3, 9, 1, 7, 7, 0]);
  missing(3);
  bounds();
  wide(3);
  compared(2);
  callbacks(6);
  changed(4);
  narrowed([4, 0, 2], 1);
  found(9);
  flags(50);
}

function graph(size: number): void {
  const start: number[] = [];
  const edges: number[] = [];
  for (let node = 0; node < size; node++) {
    start.push(edges.length);
    for (let by = 1; by <= 3; by++) edges.push((node * by + 5) % size);
  }
  start.push(edges.length);
  const distance: number[] = new Array(size).fill(-1);
  const queue: number[] = [0];
  distance[0] = 0;
  for (let at = 0; at < queue.length; at++) {
    const node = queue[at]!;
    for (let edge = start[node]!; edge < start[node + 1]!; edge++) {
      const next = edges[edge]!;
      if (distance[next] === -1) {
        distance[next] = distance[node]! + 1;
        queue.push(next);
      }
    }
  }
  console.log(distance, queue.join(" "), edges.length);
}

function sets(size: number): void {
  const parent: number[] = [];
  for (let i = 0; i < size; i++) parent.push(i);
  const find = (x: number): number => {
    while (parent[x] !== x) {
      parent[x] = parent[parent[x]!]!;
      x = parent[x]!;
    }
    return x;
  };
  for (let i = 0; i < size; i++) {
    const [a, b] = [find(i), find((i * 7) % size)];
    if (a !== b) parent[a] = b;
  }
  console.log(parent, find(3) === find(1));
}

function heap(values: number[]): void {
  const heap: number[] = [];
  for (const value of values) {
    let at = heap.length;
    heap.push(value);
    while (at > 0) {
      const above = (at - 1) >> 1;
      if (heap[above]! <= value) break;
      heap[at] = heap[above]!;
      at = above;
    }
    heap[at] = value;
  }
  const out: number[] = [];
  while (heap.length > 0) {
    out.push(heap[0]!);
    const last = heap.pop()!;
    if (heap.length === 0) break;
    let at = 0;
    for (;;) {
      let child = 2 * at + 1;
      if (child >= heap.length) break;
      if (child + 1 < heap.length && heap[child + 1]! < heap[child]!) child++;
      if (heap[child]! >= last) break;
      heap[at] = heap[child]!;
      at = child;
    }
    heap[at] = last;
  }
  console.log(out);
}

// What reading outside a list gives.
function missing(size: number): void {
  const list: number[] = [];
  for (let i = 0; i < size; i++) list.push(i * 2);
  const past = list[size];
  let last: number | undefined = list[size - 1];
  console.log(past, last, list[size]! + 1, list[size]! | 0, ~list[size]!, list[past!], `${past}`);
  console.log(past ?? "none", last ?? "none", past || 7, last && past, past ? "yes" : "no");
  console.log(past === undefined, last === undefined, past === last, past === list[size + 1]);
  last = undefined;
  console.log(last, last === past, typeof past, typeof list[0], [past, list[1]]);
  list[size + 2] = 1;
  list.push(past!);
  console.log(list, list.length, JSON.stringify(list), list.join(), list.indexOf(past!));
  console.log(list.includes(past!), list.pop(), list.shift(), list.at(-1), list.at(9), list);
  console.log(Math.max(...list), Math.max(...[1, size, 2]), String(list.find((it) => it > 90)));
}

function bounds(): void {
  const largest: number[] = [0];
  const least: number[] = [0];
  const signed: number[] = [0];
  for (let i = 0; i < 2; i++) {
    largest.push(2_147_483_647 - i);
    least.push(-2_147_483_647 + i);
    signed.push(-2_147_483_648 + i);
  }
  console.log(largest, least, signed, largest[1]! + 1, least[1]! - 1, signed[1] === undefined);
  console.log(largest[1]! * 2, least[1]! < signed[1]!, signed[1]! < 0, least[1]! < 0);
  const zeros: number[] = [];
  for (const it of [1, 0]) zeros.push(it * -1);
  console.log(zeros, Object.is(zeros[1], -0));
}

// These don't fit.
function wide(size: number): void {
  const table: number[] = [];
  const words: number[] = [];
  const halves: number[] = [];
  for (let i = 0; i < size; i++) {
    table.push((i * 0x9e3779b1) >>> 0);
    words.push(Math.imul(i, 0x9e3779b1));
    halves.push(i / 2);
  }
  let mixed = 0;
  for (let i = 0; i < size * 2; i++) mixed = (mixed >>> 1) ^ table[(mixed ^ i) % size]!;
  console.log(table, words, halves, mixed);
}

function compared(size: number): void {
  const list: number[] = [];
  for (let i = 0; i < size; i++) list.push(i - 1);
  for (const at of [0, 1, 2]) {
    const other = list[1]!;
    const it = list[at]!;
    console.log(it < 0, it > 0, it <= 0, it >= 0, it == 0, it != 0, it < 0.5, it > -0.5);
    console.log(it < other, it > other, it <= other, it >= other, it === other, it !== other);
    console.log(other < it, 0 < it, 0 >= it, size < it, it < -3e9, it > -3e9, !(it < 5));
  }
}

function callbacks(size: number): void {
  const list = Array.from({ length: size }, (_, i) => (i * 5) % 7);
  console.log(list.map((it) => it & 1).join(), list.map((it) => it / 2).join());
  console.log(list.filter((it, at) => it > at).join(), list.some((it) => it === 6));
  console.log(list.reduce((sum, it) => sum + it, 0), list.reduce((a, b) => (a > b ? a : b)));
  let codes = 0;
  list.forEach((it, at) => {
    codes = (codes * 31 + it * at) % 1009;
  });
  console.log(codes, list.slice(1, 3), [...list, 9], list.concat([1, 2]).length, list.every(Boolean));
  console.log(list.slice().sort((a, b) => b - a), list.sort(), list.reverse(), list.fill(3));
}

function changed(size: number): void {
  const list: number[] = [];
  for (let i = 0; i < size; i++) list.push(i);
  [list[0], list[2]] = [list[2]!, list[0]!];
  list.unshift(8);
  list.splice(1, 1, 6, 5);
  console.log(list);
  const counts: number[] = new Array(size).fill(0);
  counts[1]!++;
  counts[size + 1]! += 1;
  console.log(counts);
  const flags: number[] = [1, 2, size];
  flags[1]! &= 6;
  flags[5]! |= 1;
  console.log(flags);
}

function narrowed(order: number[], at: number): void {
  const list = order.slice();
  const next = list[at + 9];
  const value = next !== undefined ? next + 1 : list[at];
  let total = 0;
  for (const it of list) if (it) total += list[it - 2] ?? 100;
  console.log(value, total, next);
}

function element(list: number[], at: number): number | undefined {
  if (at > 5) return undefined;
  return list[at];
}

function found(size: number): void {
  const list: number[] = [];
  for (let i = 0; i < size; i++) list.push(size - i);
  console.log(element(list, 2), element(list, 7), element([], 1), (element(list, 1) ?? 0) * 2);
  const held = { first: list[0], other: list[99] };
  const by = new Map<number, number>();
  for (const it of list) by.set(it, list[it]!);
  console.log(held, by.get(3), by.get(9), new Set(list).size, new Set([list[1], 2]).has(list[1]));
}

// Lists that are only given literals.
function flags(size: number): void {
  const isPrime: number[] = new Array(size).fill(1);
  for (let i = 2; i * i < size; i++) {
    if (isPrime[i] === 1) for (let j = i * i; j < size; j += i) isPrime[j] = 0;
  }
  const primes = isPrime.map((flag, i) => (flag ? i : 0)).filter((it) => it > 1);
  console.log(primes, isPrime[size], isPrime[1.5], isPrime.at(-1), isPrime[0]! * 0.5);

  const marks: number[] = [];
  marks[3] = 2;
  marks.push(-1);
  console.log(marks, 1 in marks, marks[0] ?? "none", marks.indexOf(-1), JSON.stringify(marks));

  const zeros: number[] = [];
  zeros.push(-0);
  zeros.push(0);
  const halves: number[] = [];
  halves.push(0.5);
  halves.push(3000000000);
  const sizes: number[] = [];
  sizes.push(-2147483648);
  sizes.push(2147483647);
  console.log(zeros, Object.is(zeros[0], -0), halves, sizes, sizes[0]! - 1, sizes[5]);
}

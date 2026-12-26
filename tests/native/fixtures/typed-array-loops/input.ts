// Loops over typed arrays that run no code but their own, whose elements are found once.

function checksum(bytes: Uint8Array): number {
  let low = 1;
  let high = 0;
  for (let i = 0; i < bytes.length; i++) {
    low = (low + bytes[i]!) % 65521;
    high = (high + low) % 65521;
  }
  return ((high << 16) | low) >>> 0;
}

function dot(a: Float32Array, b: Float64Array): number {
  let sum = 0;
  for (let i = 0; i < a.length; i++) sum += a[i]! * b[i]!;
  return sum;
}

/** `to` can be `from`, or another array over the same buffer. */
function copy(from: Int16Array, to: Int8Array): string {
  for (let i = 0; i < to.length; i++) to[i] = from[i]!;
  return from.join() + " " + to.join();
}

function clamp(pixels: Uint8ClampedArray, by: number): string {
  let i = 0;
  while (i < pixels.length) {
    pixels[i] = pixels[i]! * by;
    i++;
  }
  return pixels.join();
}

class Grid {
  readonly cells: Int32Array;
  #seen: Uint8Array;

  constructor(readonly size: number) {
    this.cells = new Int32Array(size * size);
    this.#seen = new Uint8Array(size * size);
  }

  fill(): void {
    for (let y = 0; y < this.size; y++) {
      for (let x = 0; x < this.size; x++) {
        this.cells[y * this.size + x] = y * 10 - x;
        this.#seen[y * this.size + x]! ^= x & 1;
      }
    }
  }

  /** The first place of a value, or -1. */
  find(value: number): number {
    rows: for (let y = 0; y < this.size; y++) {
      for (let x = 0; x < this.size; x++) {
        if (this.cells[y * this.size + x] === value) return y * this.size + x;
        if (this.cells[y * this.size + x]! > value) continue rows;
      }
    }
    return -1;
  }

  seen(): number {
    let count = 0;
    for (let i = this.#seen.length - 1; i >= 0; i--) if (this.#seen[i]) count++;
    return count;
  }
}

/** Indexes that aren't inside, or aren't integers. */
function outside(a: Uint8Array): unknown[] {
  const found: unknown[] = [];
  let sum = 0;
  let missing = 0;
  for (let i = -2; i < a.length + 2; i++) {
    if (a[i] === undefined) missing++;
    else sum += a[i]!;
    a[i + 0.5] = 9;
    a[i - 4] = 7;
  }
  found.push(sum, missing);
  for (let i = -1; i < a.length; i++) sum += a[i]!;
  found.push(sum);
  let i = 0;
  let last = 0;
  while (i < a.length) last = a[i++]!;
  found.push(last, a.join(), Object.keys(a).length);
  return found;
}

function describe(value: number, at: number): string {
  return `${value} at ${at}`;
}

function firstLarge(a: Uint16Array, limit: number): string {
  for (let i = 0; i < a.length; i++) {
    if (a[i]! > limit) return describe(a[i]!, i);
  }
  return "none";
}

/** The array changes, so that no loop can look at it once. */
function changing(a: Uint8Array, b: Uint8Array): string {
  let sum = 0;
  let from = a;
  for (let i = 0; i < from.length; i++) {
    sum = sum * 3 + from[i]!;
    if (i === 1) from = b;
  }
  const shrinking = new Uint8Array(new ArrayBuffer(4, { maxByteLength: 8 }));
  const shrink = (length: number) => (shrinking.buffer as ArrayBuffer).resize(length);
  for (let i = 0; i < shrinking.length; i++) {
    sum += shrinking[i]!;
    if (i === 1) shrink(3);
    if (i === 2) shrink(6);
  }
  return `${sum} ${shrinking.length}`;
}

class Short extends Uint8Array {
  override get length(): number {
    return 2;
  }
}

class Counting extends Uint8Array {
  static reads = 0;
  override get length(): number {
    Counting.reads++;
    return super.length;
  }
}

function total(a: Uint8Array, b: Uint8Array): number {
  let sum = 0;
  for (let i = 0; i < a.length; i++) sum += a[i]! * 2 + (b[i] ?? 100);
  return sum;
}

function totals(): void {
  const plain = () => new Uint8Array([1, 2, 3]);
  const own = Object.defineProperty(plain(), "length", { value: 1 });
  const shared = new Uint8Array(new SharedArrayBuffer(3));
  shared.set([4, 5, 6]);
  const detached = plain();
  detached.buffer.transfer();
  const buffer = new ArrayBuffer(2, { maxByteLength: 8 });
  const tracking = new Uint8Array(buffer);
  const fixed = new Uint8Array(buffer, 1, 1);
  const arrays = { plain: plain(), short: new Short([7, 8, 9]), own, shared, detached, tracking, fixed };
  const show = (when: string) => {
    for (const [name, a] of Object.entries(arrays)) {
      const sums = Object.values(arrays).map((b) => total(a, b));
      console.log(when, name, sums.join(), checksum(a));
    }
  };
  show("before");
  buffer.resize(4);
  tracking.fill(3);
  show("longer");
  buffer.resize(1);
  show("shorter");
  console.log(total(new Counting(4), plain()), Counting.reads);
}

/** `fill` converts its argument once. */
function filled(): void {
  const kinds = [Int8Array, Uint8ClampedArray, Uint16Array, Int32Array, Float32Array, Float64Array];
  for (const kind of kinds) {
    console.log(new kind(5).fill(-1.5).join(), new kind(5).fill(300.7, 1, -1).join(), new kind(3).fill(NaN, 2, 1).join());
  }
  console.log(new BigInt64Array(3).fill(-5n, 1).join());
  const shared = new Uint16Array(new SharedArrayBuffer(8), 2);
  console.log(shared.fill(513).join(), new Uint8Array(shared.buffer).join());
}

export function main(): void {
  console.log(checksum(new Uint8Array([250, 251, 252, 255, 0, 1])), checksum(new Uint8Array(0)));
  console.log(dot(new Float32Array([0.1, 2, 3]), new Float64Array([1, 0.5])));
  const words = new Int16Array([1, 258, -3, 32767]);
  console.log(copy(words, new Int8Array(6)));
  console.log(copy(words, new Int8Array(words.buffer, 1)));
  console.log(clamp(new Uint8ClampedArray([1, 100, 200, 3]), 1.5));
  const grid = new Grid(4);
  grid.fill();
  console.log(grid.cells.join(), grid.find(18), grid.find(30), grid.find(5), grid.seen());
  console.log(outside(new Uint8Array([1, 2, 3])));
  console.log(firstLarge(new Uint16Array([5, 60000, 7]), 6), firstLarge(new Uint16Array(3), 6));
  console.log(changing(new Uint8Array([1, 2, 3]), new Uint8Array([4, 5, 6, 7])));
  totals();
  filled();
}

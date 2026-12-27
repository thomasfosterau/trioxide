// Typed arrays in fields: their elements are read and written where the field holds the array,
// also as integers of 32 bits.
class Bits {
  readonly words: Uint32Array;
  #signed = new Int32Array(8);
  size = 0;
  constructor(n: number) {
    this.words = new Uint32Array(n);
  }
  add(i: number): boolean {
    const w = i >>> 5,
      m = 1 << (i & 31);
    if ((this.words[w]! & m) !== 0) return false;
    this.words[w] = this.words[w]! | m;
    this.size++;
    return true;
  }
  toggle(i: number): void {
    this.words[i >>> 5]! ^= 1 << (i & 31);
  }
  mix(i: number): number {
    this.#signed[i & 7] = (this.#signed[(i + 1) & 7]! << 3) ^ ~i;
    this.#signed[i & 7]! += 5;
    return this.#signed[i & 7]! >>> 4;
  }
  far(i: number): number {
    return (this.words[i]! | 0) + (this.words[i]! >>> 0) + (this.#signed[-1]! & 3);
  }
}
function sum(xs: Uint32Array, ys: Int32Array): number {
  let t = 0;
  for (let i = 0; i < xs.length + 2; i++) t = (t ^ xs[i]!) + (ys[i]! | 0);
  return t;
}
class Swap {
  data = new Uint8Array([1, 2, 3]);
  other = new Uint8Array([9, 9, 9]);
  next(): number {
    this.data = this.other;
    return 7;
  }
  run(): void {
    this.data[1] = this.next();
    this.data[0]! += this.next();
  }
}
export function main(): void {
  const b = new Bits(4);
  const out: unknown[] = [];
  for (const i of [0, 31, 31, 32, 127, 128, 500, -1]) out.push(b.add(i));
  console.log(...out, b.size, b.words);
  for (let i = 0; i < 130; i += 13) b.toggle(i);
  console.log(b.words, b.far(0), b.far(3), b.far(99));
  let t = 0;
  for (let i = 0; i < 50; i++) t = (t + b.mix(i)) | 0;
  console.log(t);
  console.log(
    sum(new Uint32Array([4294967295, 2147483648, 7]), new Int32Array([-1, -2147483648, 5, 6])),
  );
  const s = new Swap();
  const first = s.data;
  s.run();
  console.log(first, s.data, s.other);
}

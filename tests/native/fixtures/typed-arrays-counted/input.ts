// Elements of typed arrays that count, by indexes that are elements themselves.
const bytes = Uint8Array.from({ length: 50 }, (_, i) => (i * 37) % 11);

function histogram(data: Uint8Array): Uint32Array {
  const counts = new Uint32Array(12);
  for (let i = 0; i < data.length; i++) counts[data[i]!]!++;
  return counts;
}

function sorted(data: Uint8Array): Uint8Array {
  const starts = histogram(data);
  let start = 0;
  for (let i = 0; i < starts.length; i++) {
    const count = starts[i]!;
    starts[i] = start;
    start += count;
  }
  const out = new Uint8Array(data.length);
  for (const byte of data) out[starts[byte]!++] = byte;
  return out;
}

function chained(next: Int32Array, from: number): number[] {
  const path: number[] = [];
  for (let at: number = from; at >= 0; at = next[at]!) path.push(at);
  return path;
}

class Fenwick {
  private sums: Float64Array;
  private changes = new Uint16Array(4);

  constructor(size: number) {
    this.sums = new Float64Array(size + 1);
  }

  add(index: number, by: number) {
    this.changes[index & 3]!++;
    for (index++; index < this.sums.length; index += index & -index) this.sums[index]! += by;
  }

  sum(index: number): number {
    let sum = 0;
    for (index++; index > 0; index -= index & -index) sum += this.sums[index]!;
    return sum;
  }

  /** The right side makes another array, but the old one gets the sum. */
  replace(): [number, number] {
    const old = this.sums;
    this.sums[1]! += this.grow();
    return [old[1]!, this.sums[1]!];
  }

  private grow(): number {
    this.sums = new Float64Array(this.sums.length * 2);
    return 100;
  }

  counted() {
    return this.changes;
  }
}

const table = new Float32Array([3, 1.5, 0, 2]);
const big = new BigInt64Array(3);

export function main() {
  console.log(histogram(bytes), sorted(bytes));
  console.log(chained(new Int32Array([2, -1, 1]), 0));

  const tree = new Fenwick(16);
  for (const byte of bytes) tree.add(byte, 0.5);
  console.log(tree.sum(3), tree.sum(15), tree.counted(), tree.replace());

  // Through another table, with indexes that aren't integers or are too large.
  const found = [0, 1, 2, 3].map((i) => table[table[i]!]);
  console.log(found, table[table[0]!]! + 1, table[table[9]!]);
  table[table[0]!]! -= 1;
  table[table[1]!]! *= 5;
  table[table[0]!]! ||= 7;
  table[table[2]!] = table[table[3]!]!;
  console.log(table, Object.keys(table));

  const small = Uint8Array.of(0, 2, 2, 1);
  for (const at of small) big[small[at]!]! += 5n;
  console.log(big);
  let evaluated = "";
  const note = <T>(name: string, value: T): T => ((evaluated += name), value);
  note("a", table)[note("b", small)[note("c", 1)]!]! += note("d", 2);
  const before = note("e", table)[small[note("f", 3)]!]!++;
  console.log(evaluated, before, table);
}

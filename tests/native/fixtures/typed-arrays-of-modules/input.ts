// Typed arrays and other values that variables of a module hold.
import { all, changed, counts, first, limit, second, shared, third, total } from "./tables.js";

const table = Uint32Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c;
});
const data = new TextEncoder().encode("the quick brown fox jumps over the lazy dog");
let grown = new Float64Array(2);
let optional: Int16Array | undefined;
const view = new DataView(new ArrayBuffer(16));
let label: string = JSON.parse('"first"');
export const exported = new Uint8Array([1, 2, 3]);
const renamed = new Int8Array([-1, -2]);
export { renamed as other };

function crc(): string {
  let c = 0xffffffff;
  for (let i = 0; i < data.length; i++) c = table[(c ^ data[i]!) & 0xff]! ^ (c >>> 8);
  return ((c ^ 0xffffffff) >>> 0).toString(16);
}

function grow(count: number): number {
  for (let i = 0; i < count; i++) {
    if (i >= grown.length) {
      const next = new Float64Array(grown.length * 2);
      next.set(grown);
      grown = next;
    }
    grown[i] = i / 2;
  }
  let sum = 0;
  for (const it of grown) sum += it;
  return sum;
}

function sumOf(array: Uint8Array): number {
  let sum = 0;
  for (let i = 0; i <= array.length; i++) sum += array[i] ?? 100;
  return sum;
}

export function main(): void {
  console.log(crc(), grow(9), grown.length, sumOf(exported), sumOf(data));
  console.log(optional?.length, optional?.[0]);
  optional = new Int16Array([70000, 3.9, -1]);
  console.log(optional.length, optional[0], optional[1], optional[5]);
  view.setFloat32(4, 1.5);
  console.log(view.getUint8(4), view.getFloat32(4), view.byteLength);
  label += `-${label.length}`;
  console.log(label, renamed[1], exported[2]);
  for (let i = 0; i < shared.length; i++) counts[shared[i]! % 4]!++;
  console.log(counts, limit, total());
  console.log(changed([0, 1, 1, 4, 7, 4], "1"), changed([2], "x"));
  console.log(all, first + third, second.length);
  console.log(Object.keys(counts).join(), data instanceof Uint8Array, typeof table);
}

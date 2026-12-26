// Parts and lengths of typed arrays, and what can make them something else.

const show = (run: () => any): string => {
  try {
    const value = run();
    if (!ArrayBuffer.isView(value)) return String(value);
    const array = value as Uint8Array;
    return `${array.constructor.name} ${array.byteOffset} ${array.length} ${array.byteLength} [${array}]`;
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
};
const part = (array: any, ...range: any[]): any => array.subarray(...range);
const length = (value: any): any => value.length;

export function main(): void {
  const bytes = new Uint8Array([0, 1, 2, 3, 4, 5, 6, 7]);
  for (const range of [[], [2], [2, 5], [-3], [-3, -1], [5, 2], [99], [1.9, "3"], [NaN, Infinity], [undefined, 3]]) {
    console.log(show(() => part(bytes, ...range)), length(part(bytes, ...range)));
  }
  const inner = part(part(new Uint16Array([1, 2, 3, 4, 5]), 1), 1, 3);
  inner[0] = 9;
  console.log(show(() => inner), show(() => part(new BigInt64Array([1n, 2n]), 1)));
  console.log(show(() => part(new Float64Array([0.5, 1.5]), 1)), String(part(Buffer.from("text"), 1, 3)));
  console.log(part(bytes, 1).buffer === bytes.buffer, Object.keys(part(bytes, 6)).join());

  // Buffers that change their size.
  const buffer = new ArrayBuffer(4, { maxByteLength: 8 });
  const tracking = new Uint8Array(buffer);
  const fixed = new Uint8Array(buffer, 1, 3);
  const tracked = part(tracking, 1);
  buffer.resize(6);
  console.log(length(tracking), length(tracked), length(part(tracking, 1, 3)), length(fixed));
  const shrink = { valueOf: () => (buffer.resize(2), 1) };
  console.log(show(() => part(fixed, shrink)), length(fixed), length(tracking));
  buffer.resize(8);
  const moved = new Uint8Array([1, 2, 3]);
  const move = { valueOf: () => (structuredClone(moved.buffer, { transfer: [moved.buffer] }), 1) };
  console.log(show(() => part(moved, move)), length(moved), show(() => part(moved, 0)));

  // Constructors and prototypes that the program changes.
  class Named extends Uint8Array {}
  class Other extends Uint8Array {
    static get [Symbol.species](): any {
      return Uint16Array;
    }
    get length(): number {
      return 42;
    }
  }
  console.log(show(() => part(new Named([1, 2, 3]), 1)), show(() => part(new Other([1, 2, 3, 4]), 2)));
  console.log(length(new Other(2)), length(new Named(2)));
  const own: any = new Uint8Array([1, 2, 3, 4]);
  own.constructor = Int8Array;
  console.log(show(() => part(own, 1)));
  Object.defineProperty(own, "length", { value: 7 });
  console.log(length(own), length(bytes));
  for (const other of [Object.create(bytes), Uint8Array.prototype]) console.log(show(() => length(other)).split(":")[0]);
  Object.defineProperty(Uint8Array, Symbol.species, { configurable: true, value: Named });
  console.log(show(() => part(bytes, 6)));
  delete (Uint8Array as any)[Symbol.species];
  console.log(show(() => part(bytes, 6)));
  const base = Object.getPrototypeOf(Uint8Array);
  Object.defineProperty(base, Symbol.species, { configurable: true, value: undefined });
  console.log(show(() => part(bytes, 7)));
  const usual = Object.getOwnPropertyDescriptor(base.prototype, "length")!;
  Object.defineProperty(base.prototype, "length", { configurable: true, get: () => "changed" });
  console.log(length(bytes));
  Object.defineProperty(base.prototype, "length", usual);
  console.log(length(bytes));
  Object.defineProperty(Uint8Array.prototype, "length", { configurable: true, value: "nearer" });
  console.log(length(bytes), length(new Int8Array(2)));
  delete (Uint8Array.prototype as any).length;
  console.log(length(bytes));
}

// `length` and `byteLength` of typed arrays, read in one place each, while what they mean changes.

const sizes = (value: any): string => `${value.length}/${value.byteLength}`;

class Named extends Float64Array {
  name = "named";
}

function shorten(list: unknown[], length: number): string {
  try {
    list.length = length;
    return `${JSON.stringify(list)} ${list.length}`;
  } catch (error) {
    return `${(error as Error).name} ${list.length}`;
  }
}

function assignLengths(): void {
  const sparse: unknown[] = [];
  sparse[5000] = 1;
  const kept = [1, 2, 3];
  Object.defineProperty(kept, 1, { configurable: false });
  const lists = [[1, 2, 3], ["a"], [], sparse, kept, Object.freeze([1, 2]) as number[]];
  for (const length of [2, 2, -0, 4, 1.5, -1, NaN, 2 ** 32]) {
    console.log(lists.map((list) => shorten(list, length)).join(" | "));
  }
  sparse.length = 2 ** 32 - 1;
  console.log(sparse.length, Object.keys(["a", , "c"]), Object.keys(new Array(120).fill(0)).at(-1));
}

export function main(): void {
  assignLengths();
  const values: any[] = [
    new Uint8Array(5),
    new Uint16Array(5),
    new Float64Array(0),
    new BigInt64Array(3),
    Buffer.from("text"),
    new Named(2),
    new Uint8Array(8).subarray(2, 7),
    new Uint8Array(new ArrayBuffer(4, { maxByteLength: 16 })),
    new DataView(new ArrayBuffer(6)),
    new ArrayBuffer(7),
    [1, 2],
    "text",
    { length: "own", byteLength: "own" },
    Object.create(Uint8Array.prototype, { length: { value: "hidden" }, byteLength: { value: 1 } }),
  ];
  const show = (): void => console.log(values.map(sizes).join(" "));
  show();
  show();
  values[7].buffer.resize(12);
  structuredClone(values[0].buffer, { transfer: [values[0].buffer] });
  show();
  Object.defineProperty(values[1], "length", { value: "defined" });
  Object.defineProperty(values[2], "byteLength", { get: () => "computed" });
  show();
  Object.setPrototypeOf(values[3], { length: "other", byteLength: "prototype" });
  show();
  Object.defineProperty(Named.prototype, "length", { get: () => "of the class" });
  show();
  const all = Object.getPrototypeOf(Uint8Array.prototype);
  const old = Object.getOwnPropertyDescriptor(all, "byteLength")!;
  Object.defineProperty(all, "byteLength", { configurable: true, get: () => "patched" });
  show();
  Object.defineProperty(all, "byteLength", old);
  show();
}

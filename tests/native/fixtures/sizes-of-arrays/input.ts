// `length` and `byteLength` of typed arrays, read in one place each, while what they mean changes.

const sizes = (value: any): string => `${value.length}/${value.byteLength}`;

class Named extends Float64Array {
  name = "named";
}

export function main(): void {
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

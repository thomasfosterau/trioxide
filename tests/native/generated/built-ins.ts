/** What a serialiser asks about any value, which are calls of Rust functions. */
export function described(value: unknown): string {
  const type = Object.prototype.toString.call(value).slice(8, -1);
  if (Array.isArray(value)) return `${type}[${value.length}]`;
  const isPlain = Object.getPrototypeOf(value) === Object.prototype;
  const names = [];
  for (const name of Object.keys(value as object)) {
    if (/^\w+$/.test(name)) names.push(name.replace(/_(\w)/g, "$1"));
  }
  return `${type} ${isPlain} ${names.join()}`;
}

/** The sum of the words in some bytes, which are read as integers. */
export function sum(bytes: Uint8Array): number {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let total = 0;
  for (let index = 0; index + 4 <= bytes.byteLength; index += 4) {
    total = (total + view.getInt32(index, true)) | 0;
  }
  return total;
}

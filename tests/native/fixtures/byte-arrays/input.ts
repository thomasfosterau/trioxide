// Searching and filling arrays of bytes and other integers, which happens in bulk.

export function main(): void {
  const encoder = new TextEncoder();
  const target = new Uint8Array(12).fill(1);
  for (const text of ["", "plain", "exactly 12 b", "longer than the target", "é", "plain é", "aaaaaaaaaaaé", "€uro", "\u{1f4a1}\u{1f4a1}\u{1f4a1}\u{1f4a1}", "\ud800x", "ascii then \u{1f4a1}"]) {
    console.log(text, encoder.encodeInto(text, target), target.join());
  }
  console.log(encoder.encodeInto("inside", target.subarray(3, 6)), target.join());
  console.log(encoder.encodeInto("buffer", Buffer.from("123456789")));
  for (const wrong of [new Uint16Array(4), [], undefined] as any[]) {
    try {
      encoder.encodeInto("text", wrong);
    } catch (error) {
      console.log((error as Error).name);
    }
  }

  const bytes = new Uint8Array([5, 0, 255, 7, 255, 0]);
  const words = new Int16Array(new Int16Array([1, -1, 256, 255, -1, 0]).buffer, 2);
  const floats = new Float32Array([0.5, NaN, -0]);
  const bigs = new BigInt64Array([1n, -1n]);
  for (const array of [bytes, words, new Int8Array([-1, 5]), new Uint32Array([4294967295, 5]), floats, bigs] as any[]) {
    console.log(
      [5, 255, -1, 0, -0, 256, 0.5, NaN, 4294967295, "5", undefined, 1n, -1n].map((value) => [
        array.indexOf(value), array.includes(value), array.lastIndexOf(value), array.indexOf(value, 2), array.indexOf(value, -2), array.indexOf(value, 99),
      ].join()).join(" "),
    );
  }
  console.log(Array.prototype.indexOf.call(bytes, 255, 3), Array.prototype.includes.call(words, 256));
  console.log(bytes.some((byte) => byte > 6), bytes.findIndex((byte) => byte === 7), bytes.reduce((a, b) => a + b));
  const buffer = new ArrayBuffer(4, { maxByteLength: 8 });
  const tracking = new Uint8Array(buffer);
  const shrink = { valueOf: () => (buffer.resize(1), 0) } as unknown as number;
  console.log(tracking.indexOf(0, shrink), tracking.includes(undefined as never));
  buffer.resize(4);
  console.log(tracking.includes(undefined as never, shrink));

  // Working out where to start changes the length.
  for (const size of [2, 6]) {
    const tracked = new ArrayBuffer(4, { maxByteLength: 8 });
    const bytes = new Uint8Array(tracked);
    const resize = { valueOf: () => (tracked.resize(size), 0) } as unknown as number;
    console.log(size, bytes.indexOf(0, resize), bytes.length);
    bytes.fill(1, 0, 4);
    tracked.resize(4);
    console.log(size, bytes.indexOf(0, resize), bytes.includes(0, resize), bytes.length);
  }
}

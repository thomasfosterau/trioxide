// SharedArrayBuffer and Atomics, in a program with a single agent.

function attempt(action: () => unknown): void {
  try {
    console.log(action());
  } catch (error) {
    console.log(String(error));
  }
}

export async function main(): Promise<void> {
  const shared = new SharedArrayBuffer(4, { maxByteLength: 8 });
  const tracking = new Uint8Array(shared);
  console.log(shared, shared.byteLength, shared.maxByteLength, shared.growable, tracking.length);
  shared.grow(8);
  tracking[7] = 9;
  console.log(shared.byteLength, tracking, shared.slice(6), Object.prototype.toString.call(shared));
  console.log(shared instanceof SharedArrayBuffer, ArrayBuffer.isView(shared), tracking.buffer === shared);
  attempt(() => shared.grow(9));
  attempt(() => shared.grow(2));
  attempt(() => new SharedArrayBuffer(8).grow(8));
  attempt(() => new SharedArrayBuffer(8, { maxByteLength: 4 }));
  attempt(() => new SharedArrayBuffer(-1));
  attempt(() => ArrayBuffer.prototype.slice.call(shared, 0));
  attempt(() => SharedArrayBuffer.prototype.slice.call(new ArrayBuffer(1), 0));

  for (const make of [Int8Array, Uint8Array, Int16Array, Uint16Array, Int32Array, Uint32Array]) {
    const array = new make(2);
    const results = [
      Atomics.store(array, 0, 3.7),
      Atomics.add(array, 0, 2 ** 31 - 1),
      Atomics.sub(array, 0, 5),
      Atomics.and(array, 0, 0xf6),
      Atomics.or(array, 0, 0x101),
      Atomics.xor(array, 0, -1),
      Atomics.exchange(array, 0, -2),
      Atomics.compareExchange(array, 0, -2, 77),
      Atomics.compareExchange(array, 0, 1, 2),
      Atomics.load(array, 0),
    ];
    console.log(make.name, results.join(" "), array);
  }
  const big = new BigInt64Array(1);
  console.log(Atomics.add(big, 0, 2n ** 63n), Atomics.sub(big, 0, 1n), Atomics.load(big, 0));
  console.log(Object.is(Atomics.store(new Int8Array(1), 0, -0), 0));
  console.log([1, 2, 3, 4, 8].map((size) => Atomics.isLockFree(size)));

  const any = Atomics as any;
  attempt(() => any.add([], 0, 1));
  attempt(() => any.add(new Float64Array(1), 0, 1));
  attempt(() => any.add(new Uint8ClampedArray(1), 0, 1));
  attempt(() => any.load({}, 0));
  attempt(() => any.load(1, 0));
  attempt(() => any.add(new Int8Array(1), 1, 1));
  attempt(() => any.load(new Int8Array(1), -1));
  attempt(() => any.add(big, 0, 1));
  attempt(() => any.wait(new Int32Array(1), 0, 0, 0));
  attempt(() => any.wait(new Int16Array(1), 0, 0, 0));
  attempt(() => any.notify(new Int32Array(1), 0));

  const cells = new Int32Array(new SharedArrayBuffer(8));
  console.log(Atomics.wait(cells, 0, 1), Atomics.wait(cells, 0, 0, 5));
  console.log(any.waitAsync(cells, 0, 1), any.waitAsync(cells, 0, 0, 0));
  const waits = [any.waitAsync(cells, 0, 0), any.waitAsync(cells, 0, 0, 10_000), any.waitAsync(cells, 1, 0, 5)];
  console.log(waits[0]);
  console.log(Atomics.notify(cells, 0, 1), Atomics.notify(cells, 0), Atomics.notify(cells, 0));
  const timer = setTimeout(() => {}, 2000);
  console.log(await Promise.all(waits.map((wait) => wait.value)));
  clearTimeout(timer);

  const copy = structuredClone(cells);
  Atomics.store(cells, 0, 42);
  console.log(copy[0], copy.buffer instanceof SharedArrayBuffer);
}

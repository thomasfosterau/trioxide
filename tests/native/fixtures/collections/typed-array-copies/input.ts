export function main(): void {
  const t = (f: () => unknown) => { try { console.log(f()); } catch (e) { console.log(String(e)); } };
  const a = new Uint8Array([1, 2, 3, 4, 5]);
  t(() => { a.set(a.subarray(0, 3), 1); return a; });
  t(() => { a.set(a.subarray(2), 0); return a; });
  t(() => { a.set(new Uint8Array(3), 3); return a; });
  t(() => { a.set(new Uint8Array(0), 5); return a; });
  t(() => { a.set(new Uint8Array(1), Infinity); return a; });
  t(() => { a.set(new Uint8ClampedArray([9]), 1); return a; });
  const f = new Float64Array([1.5, NaN, -0, 4]);
  t(() => [f.slice(1), f.slice(-2, -1), f.slice(3, 1), new Float64Array(f), new Float32Array(f), f.subarray(1).slice(1)]);
  t(() => { f.set(f.subarray(1, 3), 2); return f; });
  const big = new BigInt64Array([1n, -2n]);
  t(() => [big.slice(1), new BigInt64Array(big), new BigUint64Array(big)]);
  t(() => big.set(new Uint8Array(1) as never));
  class Same extends Uint8Array {
    static target = new Uint8Array(a.buffer, 1);
    static get [Symbol.species]() { return function () { return Same.target; } as never; }
  }
  t(() => new Same(a.buffer, 0, 3).slice());
  t(() => a);
  const buffer = new ArrayBuffer(8, { maxByteLength: 16 });
  const tracking = new Uint16Array(buffer);
  tracking.set([1, 2, 3, 4]);
  t(() => { buffer.resize(16); return [tracking.slice(), new Uint16Array(tracking)]; });
  t(() => { buffer.resize(3); return [tracking.slice(), new Uint16Array(tracking)]; });
  const s = new Uint8Array(new SharedArrayBuffer(3));
  t(() => { s.set(new Uint8Array([7, 8]), 1); return [s, s.slice(1), new Uint8Array(s)]; });
}

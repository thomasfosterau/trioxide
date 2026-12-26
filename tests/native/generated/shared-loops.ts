// Threads can share the rounds of the outer loop, if the rows don't overlap.
export function brighten(from: Float32Array, to: Float32Array, width: number, height: number, by: number): void {
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const at = y * width + x;
      if (from[at] > 1) continue;
      to[at] = from[at] * by;
    }
  }
}

// Each round needs what the last one did, or could change what another one changes.
export function add(counts: Uint32Array, indexes: Uint8Array): number {
  let sum = 0;
  for (let i = 0; i < indexes.length; i++) counts[indexes[i]] = i;
  for (let i = 0; i < counts.length; i++) sum += counts[i];
  return sum;
}

const pixels = new Float32Array(12).fill(0.5);
brighten(pixels, pixels, 4, 3, 2);
console.log(add(new Uint32Array(4), new Uint8Array([1, 2, 1])), pixels.join());

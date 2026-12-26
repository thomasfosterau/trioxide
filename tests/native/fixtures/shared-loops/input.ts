// Loops over typed arrays whose rounds don't depend on each other, which threads can share, and
// others that look like them. The test runs it with every loop shared that can be, too.

const print = (name: string, values: ArrayLike<number>): void => {
  let hash = 0;
  for (let i = 0; i < values.length; i++) hash = (Math.imul(hash, 31) + Math.round(values[i]! * 1000)) | 0;
  console.log(name, values.length, hash, values[0], values[values.length - 1]);
};

function gradient(width: number, height: number): Uint8ClampedArray {
  const pixels = new Uint8ClampedArray(width * height * 4);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const at = (y * width + x) * 4;
      const ring = Math.sqrt((x - width / 2) ** 2 + (y - height / 2) ** 2) % 32;
      pixels[at] = (x * 255) / width;
      pixels[at + 1] = (y * 255) / height;
      pixels[at + 2] = ring * 8;
      pixels[at + 3] = 255;
    }
  }
  return pixels;
}

function gray(pixels: Uint8ClampedArray): void {
  for (let i = 0; i + 3 < pixels.length; i += 4) {
    const luma = 0.299 * pixels[i]! + 0.587 * pixels[i + 1]! + 0.114 * pixels[i + 2]!;
    pixels[i] = luma;
    pixels[i + 1] = luma;
    pixels[i + 2] = luma;
  }
}

/** Also called with one array as both. */
function blur(from: Uint8ClampedArray, to: Uint8ClampedArray, width: number, height: number): void {
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      for (let c = 0; c <= 3; c++) {
        let sum = 0;
        let count = 0;
        for (let dy = -1; dy <= 1; dy++) {
          for (let dx = -1; dx <= 1; dx++) {
            const nx = x + dx;
            const ny = y + dy;
            if (nx < 0 || nx >= width || ny < 0 || ny >= height) continue;
            sum += from[(ny * width + nx) * 4 + c]!;
            count++;
          }
        }
        to[(y * width + x) * 4 + c] = sum / count;
      }
    }
  }
}

function multiply(a: Float64Array, b: Float64Array, n: number): Float64Array {
  const result = new Float64Array(n * n);
  for (let i = 0; i < n; i++) {
    for (let j = 0; j < n; j++) {
      let sum = 0;
      for (let k = 0; k < n; k++) sum += a[i * n + k]! * b[k * n + j]!;
      result[i * n + j] = sum;
    }
  }
  return result;
}

/** The rows below depend on row `k`, but not on each other. */
function eliminate(a: Float64Array, n: number): void {
  for (let k = 0; k < n - 1; k++) {
    for (let i = k + 1; i < n; i++) {
      const factor = a[i * n + k]! / a[k * n + k]!;
      a[i * n + k] = factor;
      for (let j = k + 1; j < n; j++) a[i * n + j] = a[i * n + j]! - factor * a[k * n + j]!;
    }
  }
}

function mandelbrot(size: number, most: number): Uint16Array {
  const counts = new Uint16Array(size * size);
  for (let y = 0; y < size; y++) {
    next: for (let x = 0; x < size; x++) {
      const cx = (x / size) * 3 - 2;
      const cy = (y / size) * 2 - 1;
      let zx = 0;
      let zy = 0;
      let n = 0;
      while (n < most) {
        const next = zx * zx - zy * zy + cx;
        zy = 2 * zx * zy + cy;
        zx = next;
        n++;
        if (zx * zx + zy * zy > 4) break;
        if (n === 50 && x % 7 === 0) continue next;
      }
      counts[y * size + x] = n;
    }
  }
  return counts;
}

class Heat {
  #now: Float32Array;
  #next: Float32Array;
  constructor(readonly width: number, readonly height: number) {
    this.#now = new Float32Array(width * height);
    this.#next = new Float32Array(width * height);
    for (let i = 0; i < this.#now.length; i++) this.#now[i] = (i * 7919) % 101;
  }
  step(rate: number): void {
    for (let y = 1; y < this.height - 1; y++) {
      for (let x = 1; x < this.width - 1; x++) {
        const at = y * this.width + x;
        const around =
          this.#now[at - 1]! + this.#now[at + 1]! + this.#now[at - this.width]! + this.#now[at + this.width]!;
        this.#next[at] = this.#now[at]! + rate * (around - 4 * this.#now[at]!);
      }
    }
    const old = this.#now;
    this.#now = this.#next;
    this.#next = old;
  }
  get cells(): Float32Array {
    return this.#now;
  }
}

/** Each of these needs what an earlier round did, for some of its arguments at least. */
function running(a: Int32Array): void {
  for (let i = 1; i < a.length; i++) a[i] = (a[i]! + a[i - 1]!) | 0;
}
function shift(a: Int32Array, by: number): void {
  for (let i = 0; i < a.length - by; i++) a[i + by] = a[i]! + 1;
}
function count(a: Uint8Array): Uint32Array {
  const counts = new Uint32Array(8);
  for (let i = 0; i < a.length; i++) counts[a[i]! & 7] = counts[a[i]! & 7]! + 1;
  return counts;
}
function strided(a: Int32Array, stride: number, width: number, rows: number): void {
  for (let y = 0; y < rows; y++) for (let x = 0; x < width; x++) a[y * stride + x] = a[y * stride + x]! * 3 + y;
}
function add(from: Uint8Array, to: Uint8Array): void {
  for (let i = 0; i < to.length; i++) to[i] = to[i]! + from[i]!;
}
function firstAbove(a: Int32Array, limit: number): number {
  for (let i = 0; i < a.length; i++) {
    a[i] = a[i]! + 1;
    if (a[i]! > limit) return i;
  }
  return -1;
}
function total(a: Float64Array): number {
  let sum = 0;
  for (let i = 0; i < a.length; i++) {
    sum += a[i]!;
    a[i] = sum;
  }
  return sum;
}
/** Past both ends, and at places that aren't integers. */
function outside(a: Float64Array, by: number): void {
  for (let i = -5; i < 40; i++) a[i * by] = i;
}
function bounded(a: Int32Array, limit: number): void {
  for (let i = 0; i <= limit; i++) a[i] = a[i]! ^ i;
}

const integers = (length: number): Int32Array => {
  const a = new Int32Array(length);
  for (let i = 0; i < a.length; i++) a[i] = Math.imul(i + 1, 48271) % 1000;
  return a;
};

class Counting extends Uint8Array {
  static reads = 0;
  override get length(): number {
    Counting.reads++;
    return super.length;
  }
}

export function main(): void {
  for (const [width, height] of [[1, 1], [17, 9], [160, 120]] as const) {
    const image = gradient(width, height);
    print("gradient", image);
    const blurred = new Uint8ClampedArray(image.length);
    blur(image, blurred, width, height);
    print("blur", blurred);
    blur(blurred, blurred, width, height);
    print("blur in place", blurred);
    gray(blurred);
    print("gray", blurred);
  }
  // Twice as wide as it says, so that rows overlap, or with a height that isn't an integer.
  const odd = new Uint8ClampedArray(4000);
  blur(gradient(40, 25), odd, 40, 24.5);
  print("odd", odd);

  const n = 70;
  const a = Float64Array.from({ length: n * n }, (_, i) => ((i * 7919) % 97) + (i % (n + 1) === 0 ? 500 : 0));
  const product = multiply(a, a, n);
  print("multiply", product);
  eliminate(a, n);
  print("eliminate", a);
  print("mandelbrot", mandelbrot(90, 120));
  const heat = new Heat(64, 48);
  for (let i = 0; i < 5; i++) heat.step(0.1);
  print("heat", heat.cells);

  const numbers = integers(3000);
  running(numbers);
  print("running", numbers);
  for (const by of [0, 1, 7, 2999, -1]) shift(numbers, by);
  print("shift", numbers);
  for (const [stride, width] of [[30, 30], [30, 31], [0, 5], [-3, 3], [29, 30]] as const) strided(numbers, stride, width, 90);
  print("strided", numbers);
  print("count", count(Uint8Array.from(numbers)));
  console.log(firstAbove(numbers, 100000), firstAbove(numbers, 2 ** 31));
  const buffer = new ArrayBuffer(3000);
  new Uint8Array(buffer).fill(3);
  add(new Uint8Array(buffer, 0, 2000), new Uint8Array(buffer, 1, 2000));
  add(new Uint8Array(buffer, 2000), new Uint8Array(buffer, 0, 1000));
  print("overlapping", new Uint8Array(buffer));
  const shared = new Uint8Array(new SharedArrayBuffer(500)).fill(9);
  add(shared, shared);
  print("shared memory", shared);
  const counting = new Counting(50).fill(5);
  add(counting, counting);
  console.log(Counting.reads);
  const sums = Float64Array.from(numbers);
  console.log(total(sums));
  for (const by of [1, 2, 0.5, 0, -1, 1e300]) outside(sums, by);
  print("outside", sums);
  console.log(Object.keys(sums).length);
  for (const limit of [10.5, NaN, -1, 5000, -0]) bounded(numbers, limit);
  print("bounded", numbers);
}

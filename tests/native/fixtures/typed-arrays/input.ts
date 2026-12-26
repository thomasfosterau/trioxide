// Typed arrays whose element types the compiler knows, and the 32-bit floats of `Math.fround`.

const fround = Math.fround;
const { imul, abs: magnitude } = Math;

const table = new Uint32Array(16);

class Image {
  pixels: Uint8ClampedArray;
  constructor(size: number) {
    this.pixels = new Uint8ClampedArray(size);
  }
  shade(by: number): void {
    for (let i = 0; i < this.pixels.length; i++) this.pixels[i] = this.pixels[i]! * by + i;
  }
}

class Short extends Uint8Array {
  override get length(): number {
    return 2;
  }
}

export function main(): void {
  conversions();
  places(new Int16Array([10, 20, 30]), 1);
  kept();
  sums(new Uint8Array([250, 251, 252]), new Float64Array([0.1, 0.2, 0.3]));
  hash("typed arrays");
  const image = new Image(6);
  image.pixels.fill(90);
  image.shade(1.7);
  image.shade(1.7);
  console.log(image.pixels);
  floats();
  lengths();
  buffers();
  order();
  swapped(new Float32Array([1.1, 2.2, 3.3]));
}

/** What each element type makes of a Number. */
function conversions(): void {
  const numbers = [0, -0, 1.5, 2.5, -1.5, 127, 128, 255, 256, -129, 40000, 2 ** 31, 2 ** 32 + 7, 1e40, NaN, -Infinity];
  const i8 = new Int8Array(numbers.length);
  const u8 = new Uint8Array(numbers.length);
  const clamped = new Uint8ClampedArray(numbers.length);
  const i16 = new Int16Array(numbers.length);
  const u16 = new Uint16Array(numbers.length);
  const i32 = new Int32Array(numbers.length);
  const u32 = new Uint32Array(numbers.length);
  const f32 = new Float32Array(numbers.length);
  const f64 = new Float64Array(numbers.length);
  for (let i = 0; i < numbers.length; i++) {
    const number = numbers[i]!;
    // An assignment is worth the Number itself.
    const same = (i8[i] = u8[i] = clamped[i] = i16[i] = u16[i] = i32[i] = u32[i] = f32[i] = f64[i] = number);
    if (!Object.is(same, number)) console.log("changed", same, number);
  }
  console.log(i8, u8, clamped, i16, u16, i32, u32, f32, f64);
  let total = 0;
  for (let i = 0; i < numbers.length; i++) total += i8[i]! + u8[i]! + i16[i]! + u16[i]! + (u32[i]! >>> 1);
  console.log(total);
}

/** Indexes that aren't those of an element. */
function places(list: Int16Array, one: number): void {
  console.log(list[-1], list[3], list[0.5], list[-0], list[NaN], list[one], list[one + 2], list["1"]);
  list[-1] = 5;
  list[3] = 5;
  list[0.5] = 5;
  list[one] = 7;
  console.log(list, Object.keys(list), -1 in list, one in list);
  console.log(list[one + 5] === undefined, list[one + 5] ?? "none", list[one + 5]! + 1, list[one + 5]! | 0);
  list[one + 5]! += 1;
  list[one] ??= 1;
  list[0]! &&= 3;
  console.log(list[0]!++, --list[one]!, list[2]! ** 2, list);
}

function kept(): void {
  for (let i = 0; i < table.length; i++) table[i] = (i * 0x9e3779b9) >>> 3;
  let all = 0;
  for (let i = 0; i <= table.length; i++) all ^= table[i]!;
  table[0]! -= 1;
  table[1]! *= 16;
  table[2]! /= 3;
  console.log(all, table);
}

function sums(bytes: Uint8Array, parts: Float64Array): void {
  let a = 1;
  let b = 0;
  let c = 0;
  for (let i = 0; i < bytes.length; i++) {
    a = (a + bytes[i]!) % 65521;
    b = (b + a) % 65521;
    c += parts[i]!;
    bytes[i]! += 10;
  }
  console.log(a, b, c, bytes);
}

function hash(text: string): void {
  const state = new Uint32Array([0x811c9dc5]);
  for (let i = 0; i < text.length; i++) state[0] = imul(state[0]! ^ text.charCodeAt(i), 0x01000193);
  console.log(state[0], magnitude(-state[0]!));
}

function floats(): void {
  let x = fround(0.1);
  const step = fround(1.1);
  for (let i = 0; i < 20; i++) x = fround(fround(x * step) + fround(0.3));
  console.log(x, fround(x / 3), fround(1e40), fround(16777217), Object.is(fround(-1e-50), -0));
  const { sqrt } = Math;
  console.log(sqrt(2), [1.1, 2.2].map(fround));
  try {
    console.log(late(4));
  } catch (error) {
    console.log((error as Error).name);
  }
  const late = Math.sqrt;
  console.log(late(4));
}

function size(list: Uint8Array): number {
  let steps = 0;
  for (let i = 0; i < list.length; i++) steps += list[i]!;
  return steps * 100 + list.length;
}

function lengths(): void {
  const bytes = new Uint8Array([1, 2, 3, 4]);
  console.log(size(bytes), size(new Short([1, 2, 3, 4])), size(bytes));
  Object.defineProperty(bytes, "length", { value: 1 });
  console.log(size(bytes), size(new Uint8Array([5, 6])));
}

/** Arrays that get longer, shorter or lose their elements while they are used. */
function buffers(): void {
  const buffer = new ArrayBuffer(4, { maxByteLength: 16 });
  const following = new Uint8Array(buffer);
  const fixed = new Uint8Array(buffer, 1, 2);
  const words = new Uint16Array(buffer);
  for (let i = 0; i < following.length; i++) {
    if (i === 2) buffer.resize(8);
    following[i] = i + 1;
  }
  console.log(following, fixed, words[3], words.length);
  buffer.resize(2);
  console.log(following.length, fixed.length, fixed[0], words[0], words[1]);
  buffer.resize(16);
  fixed[1] = 300;
  console.log(following.length, fixed.length, fixed[0], fixed[1], following[2]);
  const moved = buffer.transfer();
  following[0] = 9;
  console.log(following.length, following[0], fixed[0], words[0], new Uint8Array(moved)[0]);

  const shared = new Int32Array(new SharedArrayBuffer(8));
  shared[1] = 2 ** 31;
  shared[1]! -= 1;
  console.log(shared[0], shared[1], shared.length);
}

/** What is evaluated and converted first. */
function order(): void {
  const list = new Uint8Array(3);
  const log: string[] = [];
  const at = (index: number): number => {
    log.push(`index ${index}`);
    return index;
  };
  const value = {
    valueOf(): number {
      log.push("value");
      return 513;
    },
  };
  list[at(1)] = value as unknown as number;
  list[at(7)] = value as unknown as number;
  list[at(2)]! += at(4);
  console.log(log.join(), list);
}

function swapped(list: Float32Array): void {
  const first = list[0]!;
  list[0] = list[2]!;
  list[2] = first;
  [list[0], list[1]] = [list[1]!, list[0]!];
  console.log(list, list[1] === fround(3.3), first === 1.1);
}

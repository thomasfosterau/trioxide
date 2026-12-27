export const shared = new Uint16Array([1, 2, 3, 5, 8, 13, 21]);
export const counts = new Uint32Array(4);
export let limit = 3;
const weights = new Float32Array([0.5, 0.25]);
export function total(): number {
  limit++;
  let sum = 0;
  for (let i = 0; i < weights.length; i++) sum += weights[i]! * limit;
  return sum;
}

const histogram = new Uint32Array(5);
const prefix = new Float64Array(6);
const small = new Uint8ClampedArray(3);
// Elements that are changed in place, some of which aren't there.
export function changed(values: number[], step: string): string {
  for (const it of values) histogram[it]!++;
  for (let i = 0; i < 6; i++) prefix[i]! += (prefix[i - 1] ?? 0) + (histogram[i] ?? 0.5);
  small[0]! -= 5;
  small[1]! += 300;
  small[2] = small[1]!-- + --small[0]!;
  const read = [histogram[1]!++, ++histogram[1]!, histogram[9]!++, (prefix[2]! *= 2), (prefix[9]! += 1)];
  (histogram as unknown as Record<number, unknown>)[3] += step;
  histogram[4]! <<= 3;
  histogram[4]! |= 1;
  return [histogram.join(), prefix.join(), small.join(), read.join()].join(" ");
}
const from = (text: string) => JSON.parse(text);
// Nothing between two declarations, and values that only the declarations say more about.
export const first: number = from("4");export const second: string = from('"two"'), third: number = from("3")
export const all = [first, second, third];
